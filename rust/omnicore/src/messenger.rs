//! Messenger as one of the engine's networks, with the user's messenger.com session (cookies
//! from the app's login page).
//!
//! Two halves, both ours (`msgr/`):
//! - Lightspeed (`msgr::Messenger`, gateway.messenger.com): the chat list, names, pictures,
//!   members, read marks, and the messages of non-encrypted chats;
//! - the encrypted chats (`msgr::e2ee::E2ee`, web-chat-e2ee.facebook.com): every one-to-one
//!   chat is end-to-end encrypted now; this phone is one more device of the account
//!   (registered with the page's CAT, removed again at logout).
//!
//! One room per Lightspeed thread (`portal_id` = thread key). An encrypted one-to-one chat is
//! reached by its other member's fbid (`<fbid>@msgr`): the thread's members give it. A message
//! from an encrypted chat Lightspeed hasn't listed yet gets a room of its own (`portal_id` =
//! `<fbid>@msgr`), merged into the thread's room once the thread shows up.
//!
//! Non-encrypted chats (mostly groups) go through Lightspeed tasks: text, replies, files
//! (uploaded as messenger.com does, `msgr::upload`), reactions, edits, unsending, polls,
//! renaming, group pictures, adding and removing people, leaving, message requests (accept;
//! declining deletes the chat), blocking and deleting the chat. Their received photos, videos,
//! voice messages, files, stickers and link cards come from Facebook's CDN on first view.
//!
//! Not done yet: older encrypted messages (Meta keeps them in a PIN-protected backup; the login
//! asks for the PIN, the restore itself is "coming soon": `msgr::backup`), new groups.
//!
//! Encrypted groups (thread type 16, `<thread key>@g.us` on the encrypted socket): messages,
//! reactions, edits and unsends are received into the thread's room (sender keys, `msgr::e2ee`);
//! sending is written and unit-tested offline but stays off (`e2ee_groups`) until tried in a
//! real group.
//!
//! Calls (`call.rs`): the signalling only (incoming rings, declining), behind the `msgr.calls`
//! setting; answering and placing calls wait for a media stack.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::engine::EngineError;
use crate::inbox::{Inbox, NewMessage};
use crate::msgr::e2ee::{self, E2ee, IncomingMessage};
use crate::msgr::e2ee_proto::{Consumer, MediaKind, MessageKey, Quoted};
use crate::msgr::backup::RestoreError;
use crate::msgr::{self, Messenger, labyrinth};

mod call;

pub const NET: &str = "messenger";
/// A desktop Chrome: messenger.com's phone pages push to the app.
pub const LOGIN_URL: &str = "https://www.messenger.com/";

type R<T> = Result<T, EngineError>;

/// Sending in encrypted groups. Off until tried in a real Messenger group (the stanzas are
/// only checked offline); `OMNI_MSGR_E2EE_GROUPS=1` turns it on for a test.
const E2EE_GROUPS: bool = false;

pub fn e2ee_groups() -> bool {
    E2EE_GROUPS || std::env::var_os("OMNI_MSGR_E2EE_GROUPS").is_some_and(|v| v == "1")
}

/// The encrypted socket's JID of an encrypted group thread (type 16): its thread key, `@g.us`.
fn group_jid(thread_key: i64) -> String {
    format!("{thread_key}@g.us")
}

/// A page read is used for new sockets (reconnections, network changes) for this long; an
/// older one is read again (the web client keeps its page for as long as the tab is open,
/// the form tokens of one-off calls are read fresh anyway).
const PAGE_MAX_AGE: Duration = Duration::from_secs(12 * 3600);
/// A connection that lasted this long was a good one: the next reconnection starts with the
/// shortest wait again. One that drops sooner counts as a failure and the waits grow.
pub(crate) const LASTED: Duration = Duration::from_secs(120);
/// The waits before reconnecting, in seconds, after the 1st, 2nd… failure in a row; then
/// every 10 minutes.
const RECONNECT_WAITS: [u64; 6] = [3, 10, 30, 60, 120, 300];

fn reconnect_wait(failures: u32) -> Duration {
    Duration::from_secs(RECONNECT_WAITS.get(failures.saturating_sub(1) as usize).copied().unwrap_or(600))
}

/// How long a plain chat whose older pages got no answer three times in a row is left alone.
const OLDER_REST: Duration = Duration::from_secs(600);
/// What a plain chat's "older" setting holds once Lightspeed said its start was reached. An
/// empty one, from earlier versions, could also mean three lost answers: asked once more.
const OLDER_END: &str = "end";
/// How long a chat Messenger deleted has to come back before it leaves the inbox here.
const DELETE_SETTLES: Duration = Duration::from_secs(10);

/// After an older page was asked for a plain chat: whether the start of the chat was
/// reached, and the empty answers in a row so far. `range` is what Lightspeed said of the
/// page (`insertNewMessageRange`'s "has more before", or None for "nothing new",
/// `updateExistingMessageRange`), None when it said nothing; `grew` whether messages came.
/// An answer that is slow or lost never marks the chat as complete: only the server saying so
/// does. After three in a row, the next try waits ([`OLDER_REST`]).
fn older_page_ends(range: Option<Option<bool>>, grew: bool, misses: u32) -> (bool, u32) {
    match range {
        Some(Some(has_more_before)) => (!has_more_before, 0),
        Some(None) => (!grew, 0),
        None if grew => (false, 0),
        None => (false, misses + 1),
    }
}

fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::msg(e.to_string())
}

#[derive(Default)]
struct Inner {
    ls: Option<Messenger>,
    e2ee: Option<E2ee>,
    error: String,
    /// Bumped by every connect and disconnect: the loops of an older connection stop.
    generation: u64,
    /// A page's session for the backup's calls, and when it was read.
    history_session: Option<(std::time::Instant, msgr::Session)>,
    /// The call signalling socket, while open (`call.rs`).
    sig: Option<msgr::rpsig::Signaling>,
    /// The calls the app knows, by call ID.
    calls: HashMap<String, call::Call>,
    /// Non-encrypted chats whose older page was asked, with the time it goes back from:
    /// messages before it are history (no notification), not new ones.
    older_anchor: HashMap<i64, i64>,
    /// What Lightspeed said of the older page asked for a chat (see [`older_page_ends`]).
    older_range: HashMap<i64, Option<bool>>,
    /// Older pages asked in a row for a chat that brought nothing and said nothing.
    older_misses: HashMap<i64, (u32, std::time::Instant)>,
    /// The last Lightspeed connection, kept after it dropped: the next one resumes from it.
    last_ls: Option<Messenger>,
    /// The backup's chats looked at in this run (at the first connection of the encrypted chats).
    backfilled: bool,
}

#[derive(Clone)]
pub struct Msgr {
    inbox: Arc<Inbox>,
    dir: PathBuf,
    /// The account's slot (several Messenger accounts: see accounts.rs).
    slot: u32,
    inner: Arc<Mutex<Inner>>,
    http: wreq::Client,
}

/// Where a chat goes: a Lightspeed thread, or an encrypted chat (`<fbid>@msgr`, `<id>@g.us`).
enum Target {
    Thread(i64),
    Encrypted(e2ee::ChatId),
}

impl Msgr {
    pub fn new(inbox: Arc<Inbox>, dir: PathBuf, slot: u32) -> Self {
        let http = crate::chrome_net::client(crate::client_id::peek_browser(&inbox, &crate::accounts::slot_key("msgr", slot, "browser"), crate::client_id::network_platform(NET))).timeout(Duration::from_secs(40)).build().expect("http client");
        Self { inbox, dir, slot, inner: Arc::new(Mutex::new(Inner::default())), http }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A setting of this account: "msgr.cookies" for the first one (as before several
    /// accounts), "msgr#2.cookies" for slot 2.
    pub(crate) fn key(&self, name: &str) -> String {
        crate::accounts::slot_key("msgr", self.slot, name)
    }

    /// The browser messenger.com is used in, kept with the account (client_id.rs): the login
    /// page, the requests, the sockets and the encrypted chats' ClientPayload name it.
    pub fn browser(&self) -> crate::client_id::Browser {
        crate::client_id::account_browser(&self.inbox, &self.key("browser"), crate::client_id::network_platform(NET))
    }

    pub(crate) fn ua(&self) -> String {
        self.browser().user_agent()
    }

    fn get(&self, name: &str) -> Option<String> {
        self.inbox.setting(&self.key(name)).filter(|s| !s.is_empty())
    }

    fn set(&self, name: &str, value: &str) {
        let k = self.key(name);
        if self.inbox.setting(&k).as_deref() != Some(value) {
            self.inbox.set_setting(&k, value);
        }
    }

    pub fn paired(&self) -> bool {
        self.get("cookies").is_some_and(|c| c.contains("c_user=") && c.contains("xs="))
    }

    /// The account's Facebook ID.
    pub fn me(&self) -> Option<String> {
        self.get("fbid")
    }

    pub fn my_name(&self) -> String {
        self.get("name").unwrap_or_else(|| "Messenger".into())
    }

    pub fn bridge_state(&self) -> &'static str {
        let i = self.lock();
        if i.ls.as_ref().is_some_and(Messenger::is_connected) {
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

    fn generation(&self) -> u64 {
        self.lock().generation
    }

    fn ls(&self) -> R<Messenger> {
        self.lock().ls.clone().ok_or_else(|| err("Messenger is not connected"))
    }

    /// A fresh page read for one-off GraphQL calls (fb_dtsg doesn't last as long as the socket).
    async fn fresh_session(&self) -> Result<msgr::Session, String> {
        let cookies = self.get("cookies").ok_or("not logged in to Messenger")?;
        msgr::session::fetch(&self.http, &cookies, &self.ua()).await
    }

    /// The account's encrypted backup (Meta's "Labyrinth"): does a PIN open older chats?
    pub async fn backup_status(&self) -> Result<msgr::backup::BackupStatus, String> {
        let s = self.fresh_session().await?;
        msgr::backup::status(&self.http, &s).await
    }

    /// Restores older encrypted chats with the backup PIN, typed by the user: this phone joins
    /// the account's backup (`msgr::backup`), then the encrypted chats' older messages are read
    /// from it in the background. The PIN is never stored or logged; it is wiped when this
    /// returns.
    pub async fn restore_backup(&self, typed_pin: &str) -> Result<(), RestoreError> {
        let pin = msgr::backup::normalize_pin(typed_pin)?;
        let fbid = self.me().ok_or_else(|| RestoreError::Network("not logged in".into()))?;
        // PINs already refused, kept between runs (never the digits).
        msgr::backup::keep_refused_in(self.dir.join(format!("msgr-backup-refused-{}", fbid.chars().filter(char::is_ascii_digit).collect::<String>())));
        let e2ee = self.registered_e2ee().await.ok_or_else(|| RestoreError::Network("encrypted chats not connected yet".into()))?;
        let s = self.fresh_session().await.map_err(RestoreError::Network)?;
        let web = msgr::backup::Web { http: &self.http, session: &s };
        let enrollment = match e2ee.history_device() {
            // Already a member of the backup.
            Some((d, _)) if !d.id.is_empty() => {
                drop(pin);
                self.spawn_history_backfill();
                return Ok(());
            }
            // Joined, but the server's answer was lost: sent again, without the PIN.
            Some((device, info)) if info.is_object() => {
                drop(pin);
                labyrinth::Enrollment { device, info }
            }
            _ => {
                let (private, public) = e2ee.identity_keys().ok_or_else(|| RestoreError::Invalid("identity key".into()))?;
                let who = msgr::backup::Identity { fbid, registration_id: s.web_session_id.clone().unwrap_or_default(), armadillo: (private, public) };
                let e = msgr::backup::prepare_with_pin(&web, &who, pin).await?;
                // Kept before asking: the server may enroll the device even if its answer is lost.
                e2ee.save_history_device(Some((&e.device, &e.info)));
                e
            }
        };
        match msgr::backup::add_device(&web, enrollment).await {
            Ok(device) => {
                log::info!("messenger backup: this phone joined the backup ({} epochs)", device.epochs.len());
                msgr::backup::forget_refused();
                e2ee.save_history_device(Some((&device, &Value::Null)));
                self.spawn_history_backfill();
                Ok(())
            }
            Err(e) => {
                if matches!(e, RestoreError::Rejected(_) | RestoreError::Invalid(_)) {
                    e2ee.save_history_device(None);
                }
                Err(e)
            }
        }
    }

    /// The encrypted half once registered (it may still be registering right after a login).
    async fn registered_e2ee(&self) -> Option<E2ee> {
        for _ in 0..60 {
            if let Some(e) = self.lock().e2ee.clone().filter(E2ee::is_registered) {
                return Some(e);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        None
    }

    // ---- Older encrypted messages, from the backup ----

    /// The backup's device of this phone, once enrolled.
    fn history_device(&self) -> Option<(E2ee, labyrinth::HistoryDevice)> {
        let e = self.lock().e2ee.clone()?;
        let (d, _) = e.history_device()?;
        (!d.id.is_empty()).then_some((e, d))
    }

    /// A page's session for the backup's calls, kept a few minutes.
    async fn history_session(&self) -> Result<msgr::Session, String> {
        if let Some((at, s)) = self.lock().history_session.clone()
            && at.elapsed() < Duration::from_secs(300)
        {
            return Ok(s);
        }
        let s = self.fresh_session().await?;
        self.lock().history_session = Some((std::time::Instant::now(), s.clone()));
        Ok(s)
    }

    /// The encrypted chat a room is, for the backup: `(chat, thread ID in the backup)`.
    fn history_chat(&self, portal: &str) -> Option<e2ee::ChatId> {
        if let Some(id) = portal.strip_suffix("@msgr") {
            return Some(e2ee::ChatId { jid: format!("{id}@msgr"), is_group: false });
        }
        if let Some(id) = portal.strip_suffix("@g.us") {
            return Some(e2ee::ChatId { jid: format!("{id}@g.us"), is_group: true });
        }
        let meta: Value = serde_json::from_str(&self.get(&format!("thread.{portal}"))?).ok()?;
        match meta["t"].as_i64()? {
            15 => meta["peer"].as_str().filter(|p| !p.is_empty()).map(|p| e2ee::ChatId { jid: format!("{p}@msgr"), is_group: false }),
            16 => Some(e2ee::ChatId { jid: format!("{portal}@g.us"), is_group: true }),
            _ => None,
        }
    }

    /// One page of a chat's older messages from the backup, before `before_ms`, into its room.
    /// Returns the next page's timestamp (None: the backup has nothing older).
    async fn history_page(&self, chat: &e2ee::ChatId, before_ms: i64) -> Result<Option<i64>, RestoreError> {
        static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _one = LOCK.lock().await;
        let (e2ee, mut dev) = self.history_device().ok_or(RestoreError::NoBackup)?;
        let me = self.me().unwrap_or_default();
        let s = self.history_session().await.map_err(RestoreError::Network)?;
        let web = msgr::backup::Web { http: &self.http, session: &s };
        let epochs = dev.epochs.len();
        let page = msgr::backup::history_page(&web, &mut dev, &me, chat.id(), chat.is_group, before_ms, 50).await;
        if dev.epochs.len() != epochs {
            e2ee.save_history_device(Some((&dev, &Value::Null)));
        }
        let page = page?;
        let room = self.room_of_chat(chat);
        for d in &page.messages {
            self.apply_history_message(&room, chat, d);
        }
        log::info!("messenger backup: {} older messages in a chat", page.messages.len());
        Ok(page.more_before.then_some(page.next_before_ms))
    }

    /// A message of the backup, as a live one but silent; then its reactions and edit.
    fn apply_history_message(&self, room: &str, chat: &e2ee::ChatId, d: &labyrinth::Decrypted) {
        let me = self.me().unwrap_or_default();
        let parent = if d.message.message_id.is_empty() { d.id.clone() } else { d.message.message_id.clone() };
        let incoming = |m: &labyrinth::BackupMessage, ts: i64, id: &str| -> Option<IncomingMessage> {
            let (content, quoted) = decode_application(m.application.as_deref()?)?;
            Some(IncomingMessage { id: id.to_string(), chat: chat.clone(), sender_fbid: m.sender_id.clone(), sender_device: 0, from_me: m.sender_id == me, timestamp_ms: ts, content, quoted })
        };
        let Some(first) = incoming(&d.message, d.timestamp_ms, &parent) else { return };
        if self.inbox.event_of(room, &parent).is_none() {
            self.apply_e2ee_message_as(first, false);
        }
        for (_, m, ts) in &d.supplementals {
            let id = if m.message_id.is_empty() { format!("{parent}.s{ts}") } else { m.message_id.clone() };
            let Some(mut s) = incoming(m, *ts, &id) else { continue };
            // A reaction or edit of the archive names its message, or none (this one).
            match &mut s.content {
                Consumer::Reaction { key, .. } | Consumer::Edit { key, .. } if key.id.is_empty() => key.id = parent.clone(),
                Consumer::Reaction { .. } | Consumer::Edit { .. } => {}
                _ => continue,
            }
            self.apply_e2ee_message_as(s, false);
        }
    }

    /// Reads the latest page of the encrypted chats' older messages from the backup, the most
    /// recent chats first (more as each chat is scrolled up: `want_older`).
    fn spawn_history_backfill(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            let Ok(ls) = me.ls() else { return };
            let mut threads: Vec<msgr::Thread> = ls.threads().into_iter().filter(|t| t.is_e2ee()).collect();
            threads.sort_by_key(|t| std::cmp::Reverse(t.last_activity_ms));
            let now = crate::inbox::now_ms() + 60_000;
            for t in threads.iter().take(40) {
                let Some(chat) = me.history_chat(&t.thread_key.to_string()) else { continue };
                let room = me.room_of_chat(&chat);
                // Read already (its cursor is kept), or nothing in the backup.
                if me.inbox.setting(&me.key(&format!("older.{room}"))).is_some() {
                    continue;
                }
                match me.history_page(&chat, now).await {
                    Ok(next) => me.inbox.set_setting(&me.key(&format!("older.{room}")), &next.map(|n| n.to_string()).unwrap_or_default()),
                    Err(RestoreError::NoBackup) => return,
                    Err(e) => log::warn!("messenger backup: a chat's history not read: {e}"),
                }
            }
        });
    }

    /// Scrolled up past the oldest message of an encrypted chat: its next older page from the
    /// backup, once this phone is in it.
    pub fn want_older(&self, room: &str, portal: &str) {
        let Some(chat) = self.history_chat(portal) else {
            self.want_older_plain(room, portal);
            return;
        };
        if self.history_device().is_none() {
            return;
        }
        let key = self.key(&format!("older.{room}"));
        let cursor = self.inbox.setting(&key);
        if cursor.as_deref() == Some("") {
            return; // nothing older in the backup
        }
        static BUSY: Mutex<Vec<String>> = Mutex::new(Vec::new());
        {
            let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
            if busy.iter().any(|r| r == room) {
                return;
            }
            busy.push(room.to_string());
        }
        let before = cursor.and_then(|c| c.parse::<i64>().ok()).unwrap_or_else(|| crate::inbox::now_ms() + 60_000);
        let (me, room) = (self.clone(), room.to_string());
        tokio::spawn(async move {
            match me.history_page(&chat, before).await {
                Ok(next) => me.inbox.set_setting(&key, &next.map(|n| n.to_string()).unwrap_or_default()),
                Err(e) => log::warn!("messenger backup: older messages not read: {e}"),
            }
            BUSY.lock().unwrap_or_else(|e| e.into_inner()).retain(|r| *r != room);
        });
    }

    /// A non-encrypted chat (most groups) scrolled up past its oldest message: Lightspeed's
    /// page before it. Those chats used to get no history at all (the backup is only for the
    /// encrypted ones): a group showed one message, or none, until new ones came.
    fn want_older_plain(&self, room: &str, portal: &str) {
        static GATE: std::sync::LazyLock<crate::older::Gate> = std::sync::LazyLock::new(|| crate::older::Gate::new(Duration::from_secs(4)));
        let Ok(thread_key) = portal.parse::<i64>() else { return };
        let Ok(ls) = self.ls() else { return };
        if ls.thread(thread_key).is_some_and(|t| t.is_e2ee()) {
            return;
        }
        let key = self.key(&format!("older.{room}"));
        if self.inbox.setting(&key).as_deref() == Some(OLDER_END) {
            return; // the start of the chat was reached
        }
        if self.lock().older_misses.get(&thread_key).is_some_and(|(n, at)| *n >= 3 && at.elapsed() < OLDER_REST) {
            return; // no answer lately: later
        }
        let (me, room) = (self.clone(), room.to_string());
        GATE.run(&room.clone(), async move {
            let oldest = crate::older::oldest_here(&me.inbox, &room);
            let before = crate::older::count(&me.inbox, &room);
            let (ts, mid) = oldest.map(|(id, _, ts)| (ts, id)).unwrap_or((crate::inbox::now_ms() + 60_000, String::new()));
            {
                let mut i = me.lock();
                i.older_anchor.insert(thread_key, ts);
                i.older_range.remove(&thread_key);
            }
            if let Err(e) = ls.fetch_messages_before(thread_key, ts, &mid).await {
                me.lock().older_anchor.remove(&thread_key);
                log::warn!("messenger: older messages not asked: {e}");
                return;
            }
            // The page comes back on the socket: its messages and a range saying whether
            // older ones exist.
            let mut range = None;
            for _ in 0..30 {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if let Some(r) = me.lock().older_range.remove(&thread_key) {
                    range = Some(r);
                    break;
                }
            }
            if range.is_some() {
                // The page's messages come in the same answer: a moment for them to be stored.
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            let grew = crate::older::count(&me.inbox, &room) > before;
            let end = {
                let mut i = me.lock();
                i.older_anchor.remove(&thread_key);
                let misses = i.older_misses.get(&thread_key).map_or(0, |m| m.0);
                let (end, misses) = older_page_ends(range, grew, misses);
                i.older_misses.insert(thread_key, (misses, std::time::Instant::now()));
                end
            };
            if end {
                me.inbox.set_setting(&key, OLDER_END);
            }
        });
    }

    fn e2ee(&self) -> R<E2ee> {
        self.lock().e2ee.clone().filter(E2ee::is_connected).ok_or_else(|| err("Messenger's encrypted chats are not connected yet"))
    }

    /// Our UUID for this account (`x-dgw-deviceid`), kept.
    fn device_id(&self) -> String {
        if let Some(d) = self.get("device").filter(|d| d.len() == 36) {
            return d;
        }
        let d = crate::instagram::uuid4();
        self.set("device", &d);
        d
    }

    /// Connects with the cookies of a messenger.com login ("name=value; …"), or the saved ones.
    pub async fn connect(&self, cookies: Option<String>) -> R<()> {
        let cookies = cookies
            .map(|c| msgr::session::cookie_header(&c))
            .filter(|c| c.contains("c_user=") && c.contains("xs="))
            .or_else(|| self.get("cookies"))
            .unwrap_or_default();
        if !(cookies.contains("c_user=") && cookies.contains("xs=")) {
            return Err(err("not logged in to Messenger"));
        }
        let session = match msgr::session::fetch(&self.http, &cookies, &self.ua()).await {
            Ok(s) => s,
            Err(e) => {
                if logged_out(&e) {
                    self.expired();
                    return Err(err("Messenger asked to log in again"));
                }
                self.lock().error = e.clone();
                self.changed();
                return Err(err(format!("Messenger can't be reached: {e}")));
            }
        };
        let fbid = session.fbid.to_string();
        if let Some(old) = self.me().filter(|old| *old != fbid) {
            log::warn!("messenger: the login is another account ({} → {} digits)", old.len(), fbid.len());
        }
        self.set("cookies", &cookies);
        self.set("fbid", &fbid);
        if let Some(r) = &session.region_hint {
            self.set("region", r);
        }
        let generation = {
            let mut i = self.lock();
            i.generation += 1;
            i.error.clear();
            if let Some(old) = i.ls.take() {
                old.close();
            }
            // The encrypted half's socket goes too: the new generation opens its own.
            if let Some(e) = &i.e2ee {
                e.restart();
            }
            i.generation
        };
        let first = self.open_ls(generation, session).await?;
        if let Some(first) = first {
            let me = self.clone();
            tokio::spawn(async move { me.follow_ls(generation, first).await });
        }
        self.start_e2ee(generation);
        self.start_calls(generation);
        Ok(())
    }

    /// Opens the Lightspeed connection from a page read and applies what it knows; the client
    /// and its events to follow (None when a newer connect took over).
    async fn open_ls(&self, generation: u64, session: msgr::Session) -> R<Option<(Messenger, mpsc::UnboundedReceiver<msgr::Event>)>> {
        let (on_event, rx) = event_channel();
        let mut config = msgr::Config::new(self.device_id());
        config.user_agent = self.ua();
        let r = Messenger::connect_with(session, config, on_event).await;
        self.adopt_ls(generation, r, rx)
    }

    /// A new Lightspeed socket resuming from an earlier connection (no page read): see
    /// [`Messenger::resume`].
    async fn resume_ls(&self, generation: u64, old: &Messenger) -> R<Option<(Messenger, mpsc::UnboundedReceiver<msgr::Event>)>> {
        let (on_event, rx) = event_channel();
        let r = old.resume(on_event).await;
        self.adopt_ls(generation, r, rx)
    }

    /// Takes a new Lightspeed connection unless a newer connect took over meanwhile.
    fn adopt_ls(
        &self,
        generation: u64,
        r: msgr::R<Messenger>,
        rx: mpsc::UnboundedReceiver<msgr::Event>,
    ) -> R<Option<(Messenger, mpsc::UnboundedReceiver<msgr::Event>)>> {
        let ls = match r {
            Ok(ls) => ls,
            Err(e) => {
                self.lock().error = e.to_string();
                self.changed();
                return Err(err(e));
            }
        };
        {
            let mut i = self.lock();
            if i.generation != generation {
                ls.close();
                return Ok(None);
            }
            i.ls = Some(ls.clone());
            i.last_ls = Some(ls.clone());
            i.error.clear();
        }
        self.apply_all(&ls);
        self.changed();
        Ok(Some((ls, rx)))
    }

    /// Applies Lightspeed's changes; when the connection drops, opens a new socket that
    /// resumes from where this one was (the page read again only when it is old, or after
    /// resuming failed twice), less often each time, then every 10 minutes for as long as
    /// the account stays logged in (it never stays offline for good after a long outage).
    /// Only a connection that lasted starts the waits again: one that drops right after
    /// opening must not be reopened every few seconds.
    async fn follow_ls(&self, generation: u64, first: (Messenger, mpsc::UnboundedReceiver<msgr::Event>)) {
        let mut current = Some(first);
        let mut failures = 0u32;
        while let Some((ls, rx)) = current.take() {
            let opened = std::time::Instant::now();
            if !self.follow_ls_once(generation, &ls, rx).await {
                return;
            }
            if opened.elapsed() >= LASTED {
                failures = 0;
            }
            let mut resumes = 0u32;
            loop {
                failures = failures.saturating_add(1);
                tokio::time::sleep(crate::client_id::jitter(reconnect_wait(failures), 0.2)).await;
                if self.generation() != generation || !self.paired() {
                    return;
                }
                if resumes < 2 && ls.session().age() < PAGE_MAX_AGE {
                    resumes += 1;
                    match self.resume_ls(generation, &ls).await {
                        Ok(None) => return,
                        Ok(next) => {
                            current = next;
                            break;
                        }
                        Err(e) => {
                            log::warn!("messenger reconnect: {e}");
                            continue;
                        }
                    }
                }
                let Some(cookies) = self.get("cookies") else { return };
                match msgr::session::fetch(&self.http, &cookies, &self.ua()).await {
                    Ok(session) => match self.open_ls(generation, session).await {
                        Ok(None) => return,
                        Ok(next) => {
                            current = next;
                            break;
                        }
                        Err(e) => log::warn!("messenger reconnect: {e}"),
                    },
                    Err(e) if logged_out(&e) => {
                        self.expired();
                        return;
                    }
                    Err(e) => log::warn!("messenger reconnect: {e}"),
                }
            }
        }
    }

    /// The phone changed networks: new sockets, the Lightspeed one resuming from where the
    /// last one was (what came meanwhile is synced). messenger.com is read again only when no
    /// connection was made yet, its page is old, or resuming fails: a browser tab doesn't
    /// reload its page when the network changes, and a page read at each change (a train,
    /// Wi-Fi coming and going) is not what a browser does.
    pub async fn network_changed(&self) -> R<()> {
        let old = self.lock().last_ls.clone().filter(|ls| ls.session().age() < PAGE_MAX_AGE);
        let Some(old) = old else { return self.connect(None).await };
        let generation = {
            let mut i = self.lock();
            i.generation += 1;
            if let Some(ls) = i.ls.take() {
                ls.close();
            }
            if let Some(e) = &i.e2ee {
                e.restart();
            }
            i.generation
        };
        match self.resume_ls(generation, &old).await {
            Ok(Some(first)) => {
                let me = self.clone();
                tokio::spawn(async move { me.follow_ls(generation, first).await });
            }
            Ok(None) => return Ok(()),
            Err(e) => {
                log::warn!("messenger: socket not resumed ({e}), reading the page again");
                return self.connect(None).await;
            }
        }
        self.start_e2ee(generation);
        self.start_calls(generation);
        Ok(())
    }

    /// Follows one connection; true when it was lost (rather than replaced or closed here).
    async fn follow_ls_once(&self, generation: u64, ls: &Messenger, mut rx: mpsc::UnboundedReceiver<msgr::Event>) -> bool {
        while let Some(e) = rx.recv().await {
            if self.generation() != generation {
                return false;
            }
            match e {
                msgr::Event::Disconnected(why) => {
                    log::warn!("messenger: Lightspeed closed: {why}");
                    {
                        let mut i = self.lock();
                        if i.generation == generation {
                            i.ls = None;
                            i.error = why;
                        }
                    }
                    self.changed();
                    return self.generation() == generation;
                }
                e => self.apply_event(ls, e),
            }
        }
        self.generation() == generation
    }

    /// The encrypted half: registers this device once, then keeps its socket open.
    fn start_e2ee(&self, generation: u64) {
        let me = self.clone();
        tokio::spawn(async move {
            let Some(fbid) = me.me() else { return };
            let e = {
                let existing = me.lock().e2ee.clone().filter(|e| e.fbid() == fbid);
                match existing {
                    Some(e) => e,
                    None => match E2ee::open_as(&me.dir, &fbid, me.browser()) {
                        Ok(e) => {
                            me.lock().e2ee = Some(e.clone());
                            e
                        }
                        Err(e) => {
                            log::warn!("messenger e2ee: state not opened: {e}");
                            return;
                        }
                    },
                }
            };
            let mut failures = 0u32;
            loop {
                if me.generation() != generation || !me.paired() {
                    return;
                }
                let Some(cookies) = me.get("cookies") else { return };
                if !e.is_registered() {
                    match e.register(&cookies, &me.ua()).await {
                        Ok(dev) => log::info!("messenger e2ee: registered as device {dev}"),
                        Err(err) => log::warn!("messenger e2ee: registration failed: {err}"),
                    }
                }
                if e.is_registered() {
                    let (tx, rx) = mpsc::unbounded_channel();
                    let follower = {
                        let me = me.clone();
                        tokio::spawn(async move { me.follow_e2ee(generation, rx).await })
                    };
                    let started = std::time::Instant::now();
                    let r = e.run(&cookies, &me.ua(), tx).await;
                    let logged_out = follower.await.unwrap_or(false);
                    if let Err(err) = r {
                        log::warn!("messenger e2ee: socket ended: {err}");
                    }
                    if logged_out {
                        return;
                    }
                    if started.elapsed() > Duration::from_secs(120) {
                        failures = 0;
                    }
                }
                failures = failures.saturating_add(1);
                let wait = [3u64, 10, 30, 60, 120, 300].get(failures as usize - 1).copied().unwrap_or(600);
                tokio::time::sleep(crate::client_id::jitter(Duration::from_secs(wait), 0.2)).await;
            }
        });
    }

    /// Applies the encrypted half's events; true when the device was logged out for good.
    async fn follow_e2ee(&self, generation: u64, mut rx: mpsc::UnboundedReceiver<e2ee::Event>) -> bool {
        while let Some(ev) = rx.recv().await {
            if self.generation() != generation {
                return false;
            }
            match ev {
                e2ee::Event::Connected { wa_device_id } => {
                    log::info!("messenger e2ee: connected as device {wa_device_id}");
                    // In the backup already: the chats whose history wasn't read yet (one that
                    // failed last time, a new one), once per run.
                    if self.history_device().is_some() && !std::mem::replace(&mut self.lock().backfilled, true) {
                        self.spawn_history_backfill();
                    }
                }
                e2ee::Event::Message(m) => self.apply_e2ee_message(m),
                e2ee::Event::Undecryptable { id, chat, sender_fbid, .. } => {
                    let room = self.room_of_chat(&chat);
                    if self.inbox.event_of(&room, &id).is_none() {
                        let content = json!({ "msgtype": "m.notice", "body": "This message couldn't be decrypted on this phone yet.", "com.omnichat.unsupported": true });
                        let mine = self.me().as_deref() == Some(sender_fbid.as_str());
                        self.inbox.add_message(NET, NewMessage { room: &room, remote_id: &id, remote_sender: if mine { "" } else { &sender_fbid }, mine, ts: crate::inbox::now_ms(), content, status: "sent", live: false });
                    }
                }
                e2ee::Event::Receipt { chat, sender_fbid, ids, kind, timestamp_ms } => {
                    let room = self.room_of_chat(&chat);
                    if self.me().as_deref() == Some(sender_fbid.as_str()) {
                        self.own_e2ee_receipt(&room, &ids, &kind, timestamp_ms);
                        continue;
                    }
                    match kind.as_str() {
                        "read" | "read-self" | "played" => {
                            if let Some(last) = ids.last() {
                                self.inbox.receipt(NET, &room, &sender_fbid, last, timestamp_ms);
                            }
                        }
                        "" | "delivery" => ids.iter().for_each(|id| self.inbox.set_status(&room, id, "delivered")),
                        _ => {}
                    }
                }
                e2ee::Event::Typing { chat, sender_fbid, typing, audio } => {
                    let room = self.room_of_chat(&chat);
                    let timeout = if typing { 10_000 } else { 0 };
                    let kind = if audio { "recording_media" } else { "text" };
                    self.inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": Inbox::user_id(NET, &sender_fbid), "timeout_ms": timeout, "type": kind })));
                }
                e2ee::Event::LoggedOut { reason } => {
                    log::warn!("messenger e2ee: logged out: {reason}");
                    return true;
                }
            }
        }
        false
    }

    pub fn disconnect(&self) {
        let ls = {
            let mut i = self.lock();
            i.generation += 1;
            if let Some(e) = &i.e2ee {
                e.restart();
            }
            i.ls.take()
        };
        if let Some(ls) = ls {
            ls.close();
        }
        self.end_all_calls();
        self.changed();
    }

    /// Forgets the session and removes this phone's encrypted-chat device from the account.
    pub async fn logout(&self) {
        let e2ee = {
            let mut i = self.lock();
            i.generation += 1;
            if let Some(ls) = i.ls.take() {
                ls.close();
            }
            i.last_ls = None;
            i.e2ee.take()
        };
        self.end_all_calls();
        let fbid = self.me();
        let e2ee = match (e2ee, &fbid) {
            (Some(e), _) => Some(e),
            (None, Some(f)) => E2ee::open_as(&self.dir, f, self.browser()).ok(),
            _ => None,
        };
        if let Some(e) = e2ee.filter(E2ee::is_registered) {
            // The device is removed over the encrypted socket: opened for that if needed.
            let runner = if e.is_connected() {
                None
            } else if let Some(cookies) = self.get("cookies") {
                let (tx, _rx) = mpsc::unbounded_channel();
                let e2 = e.clone();
                let ua = self.ua();
                let h = tokio::spawn(async move { e2.run(&cookies, &ua, tx).await });
                for _ in 0..40 {
                    if e.is_connected() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                Some(h)
            } else {
                None
            };
            match tokio::time::timeout(Duration::from_secs(20), e.logout()).await {
                Ok(Ok(())) => log::info!("messenger e2ee: device removed"),
                Ok(Err(err)) => log::warn!("messenger e2ee: device not removed: {err}"),
                Err(_) => log::warn!("messenger e2ee: device not removed (no answer)"),
            }
            if let Some(h) = runner {
                h.abort();
            }
        }
        if let Some(f) = &fbid {
            for ext in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(self.dir.join(format!("msgr-e2ee-{f}.sqlite{ext}")));
            }
        }
        // Its session and its chats' marks (threads, peers, reads), only its own.
        crate::accounts::forget_settings(
            &self.inbox,
            "msgr",
            self.slot,
            &["cookies", "fbid", "name", "mypic", "device", "region", "browser", "epoch_data_storage", "epoch_devices"],
            &["peer", "readts", "thread", "older"],
        );
        self.changed();
    }

    fn expired(&self) {
        log::warn!("messenger: the session ended");
        {
            let mut i = self.lock();
            i.generation += 1;
            if let Some(ls) = i.ls.take() {
                ls.close();
            }
            i.last_ls = None;
            i.error = "Messenger asked to log in again".into();
        }
        self.end_all_calls();
        self.inbox.set_setting(&self.key("cookies"), "");
        self.changed();
    }

    // ---- Rooms ----

    fn room_of_portal(&self, portal: &str) -> Option<String> {
        let login = self.me().unwrap_or_default();
        self.inbox
            .db()
            .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, login, portal], |r| r.get(0))
            .ok()
    }

    /// The room of an encrypted chat: its thread's, or one of its own until the thread is known.
    fn room_of_chat(&self, chat: &e2ee::ChatId) -> String {
        let portal = if chat.is_group {
            // An encrypted group's ID is its thread key: the thread's room when Lightspeed
            // listed it.
            if let Some(r) = self.room_of_portal(chat.id()) {
                return r;
            }
            chat.jid.clone()
        } else {
            self.get(&format!("peer.{}", chat.id())).unwrap_or_else(|| chat.jid.clone())
        };
        if let Some(r) = self.room_of_portal(&portal) {
            return r;
        }
        let login = self.me().unwrap_or_default();
        let name = if chat.is_group { String::new() } else { self.contact_name(chat.id()) };
        let room = self.inbox.room_for(NET, &login, &portal, !chat.is_group, &name).0;
        // A group Lightspeed hasn't listed yet: its name and members from the encrypted side.
        if chat.is_group {
            self.name_group(&room, &chat.jid);
        }
        // A new one-to-one encrypted chat: its person is a member (their name and picture show
        // once known), and asked for when not known yet.
        if !chat.is_group {
            self.inbox.set_member(&room, &Inbox::user_id(NET, chat.id()), &name, "");
            let ls = self.lock().ls.clone();
            if name.is_empty()
                && let Ok(id) = chat.id().parse::<i64>()
                && let Some(ls) = ls
                && let Ok(rt) = tokio::runtime::Handle::try_current()
            {
                rt.spawn(async move {
                    if let Err(e) = ls.fetch_contacts(&[id]).await {
                        log::info!("messenger: contact not asked: {e}");
                    }
                });
            }
        }
        room
    }

    /// Names an encrypted group's room and lists its members from `w:g2` (in the background).
    fn name_group(&self, room: &str, jid: &str) {
        let (Some(e), Ok(rt)) = (self.lock().e2ee.clone(), tokio::runtime::Handle::try_current()) else { return };
        let (me, room, jid) = (self.clone(), room.to_string(), jid.to_string());
        rt.spawn(async move {
            match e.group_info(&jid).await {
                Ok(info) => {
                    if !info.subject.is_empty() {
                        me.inbox.set_room_field(&room, "name", &info.subject);
                    }
                    let own = e.fbid();
                    for m in info.members.iter().filter(|m| **m != own) {
                        me.inbox.set_member(&room, &Inbox::user_id(NET, m), &me.contact_name(m), "");
                    }
                }
                Err(err) => log::info!("messenger e2ee: group info not read: {err}"),
            }
        });
    }

    /// People shown without a name: their rows asked from Messenger (they come back as
    /// contacts, which name them and draw their chats again).
    pub(crate) fn ask_contacts(&self, ids: &[String]) {
        let ids: Vec<i64> = ids.iter().filter_map(|id| id.parse().ok()).filter(|id| *id > 0).collect();
        let ls = self.lock().ls.clone();
        if let (Some(ls), false) = (ls, ids.is_empty()) {
            tokio::spawn(async move {
                if let Err(e) = ls.fetch_contacts(&ids).await {
                    log::info!("messenger: contacts not asked: {e}");
                }
            });
        }
    }

    fn contact_name(&self, fbid: &str) -> String {
        let id: i64 = fbid.parse().unwrap_or(0);
        self.lock().ls.as_ref().and_then(|ls| ls.contact(id)).and_then(|c| c.name).unwrap_or_default()
    }

    fn target_of(&self, portal: &str) -> R<Target> {
        if portal.ends_with("@g.us") && !e2ee_groups() {
            return Err(EngineError::NotYet("sending in encrypted Messenger groups".into()));
        }
        if portal.ends_with("@msgr") || portal.ends_with("@g.us") {
            return Ok(Target::Encrypted(e2ee::chat_for(portal)));
        }
        let key: i64 = portal.parse().map_err(|_| err("unknown Messenger chat"))?;
        let meta: Value = self.get(&format!("thread.{key}")).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let kind = meta["t"].as_i64().unwrap_or(0);
        match kind {
            15 => {
                let peer = meta["peer"].as_str().filter(|p| !p.is_empty()).ok_or_else(|| err("this encrypted chat's members aren't loaded yet"))?;
                Ok(Target::Encrypted(e2ee::chat_for(peer)))
            }
            16 if e2ee_groups() => Ok(Target::Encrypted(e2ee::ChatId { jid: group_jid(key), is_group: true })),
            16 => Err(EngineError::NotYet("sending in encrypted Messenger groups".into())),
            _ => Ok(Target::Thread(key)),
        }
    }

    /// Writes every chat, person and message Lightspeed knows (after a connect).
    fn apply_all(&self, ls: &Messenger) {
        let Some(me) = self.me() else { return };
        let my_id: i64 = me.parse().unwrap_or(0);
        if let Some(c) = ls.contact(my_id) {
            if let Some(n) = c.name.as_deref().filter(|n| !n.is_empty()) {
                self.set("name", n);
            }
            if let Some(p) = c.picture_url.as_deref() {
                self.set("mypic", p);
            }
        }
        for c in ls.contacts() {
            if c.id != my_id {
                self.inbox.set_profile(&Inbox::user_id(NET, &c.id.to_string()), c.name.as_deref().unwrap_or(""), c.picture_url.as_deref().unwrap_or(""));
            }
        }
        let mut threads = ls.threads();
        threads.sort_by_key(|t| t.last_activity_ms);
        for t in &threads {
            if let Some(room) = self.apply_thread(ls, t, false) {
                let mut msgs = ls.messages(t.thread_key);
                msgs.sort_by_key(|m| m.timestamp_ms);
                for m in msgs {
                    self.apply_ls_message(&room, &m, false);
                    for p in ls.polls_of_message(&m.message_id) {
                        self.apply_poll(&p);
                    }
                }
                if !t.unread() {
                    self.inbox.read_elsewhere_upto(&room, t.last_read_watermark_ms.max(t.last_activity_ms));
                }
            }
        }
    }

    /// A receipt of the account's own other device in an encrypted chat: it read these
    /// messages, so the chat is read here up to the newest of them (up to the receipt's time
    /// when none is known here).
    fn own_e2ee_receipt(&self, room: &str, ids: &[String], kind: &str, ts: i64) {
        if matches!(kind, "read" | "read-self" | "played") {
            let upto = self.inbox.newest_ts_of(room, ids).unwrap_or(ts);
            self.inbox.read_elsewhere(room, upto, false);
        }
    }

    /// A live thread update read on another device (`markThreadRead`, or the thread again
    /// with its watermark past its last activity): read here up to there.
    fn live_thread_read(&self, room: &str, t: &msgr::Thread) {
        if !t.unread() && t.last_read_watermark_ms > 0 {
            self.inbox.read_elsewhere(room, t.last_read_watermark_ms.max(t.last_activity_ms), false);
        }
    }

    /// A thread's room, name, picture and members. None for chats not shown (pages, folders…).
    fn apply_thread(&self, ls: &Messenger, t: &msgr::Thread, live: bool) -> Option<String> {
        let me = self.me()?;
        let my_id: i64 = me.parse().unwrap_or(0);
        let members = ls.participants(t.thread_key);
        let peer = members.iter().find(|p| p.contact_id != my_id && p.contact_id != 0).map(|p| p.contact_id.to_string()).unwrap_or_default();
        let meta = json!({ "t": t.thread_type, "peer": peer, "g": t.sync_group }).to_string();
        self.set(&format!("thread.{}", t.thread_key), &meta);
        let dm = !t.is_group();
        let name = ls.display_name(t.thread_key).unwrap_or_default();
        let portal = t.thread_key.to_string();
        let (room, _) = self.inbox.room_for(NET, &me, &portal, dm, &name);
        // Message requests are the chats of the "pending" folder.
        if let Some(folder) = t.folder.as_deref() {
            self.inbox.set_request(&room, folder == "pending");
        }
        if t.is_e2ee() && !dm {
            // Group messages that came before the thread was known: into its room.
            if let Some(early) = self.room_of_portal(&group_jid(t.thread_key)) {
                self.inbox.merge_rooms(&early, &room);
            }
        }
        if t.is_e2ee() && dm && !peer.is_empty() {
            self.set(&format!("peer.{peer}"), &portal);
            // Messages that came before the thread was known: into its room.
            if let Some(early) = self.room_of_portal(&format!("{peer}@msgr")) {
                self.inbox.merge_rooms(&early, &room);
            }
        }
        let peer_contact = peer.parse::<i64>().ok().and_then(|id| ls.contact(id));
        let pic = t.picture_url.clone().filter(|p| !p.is_empty()).or_else(|| if dm { peer_contact.as_ref().and_then(|c| c.picture_url.clone()) } else { None });
        if let Some(pic) = pic.filter(|p| !p.is_empty()) {
            self.inbox.set_room_field(&room, "avatar", &pic);
        }
        for p in &members {
            if p.contact_id == my_id || p.contact_id == 0 {
                continue;
            }
            let c = ls.contact(p.contact_id).unwrap_or_default();
            let n = p.nickname.clone().filter(|n| !n.is_empty()).or(c.name).unwrap_or_default();
            self.inbox.set_member(&room, &Inbox::user_id(NET, &p.contact_id.to_string()), &n, c.picture_url.as_deref().unwrap_or(""));
        }
        if t.last_activity_ms > 0 {
            self.inbox.server_bump(&room, t.last_activity_ms, false, false);
        }
        if live {
            self.live_thread_read(&room, t);
        }
        // Muted on another device, or no longer (its end, or -1 for good); archived there, or
        // back in the inbox, as its folder says.
        // (As a list: a thread row that says the same again changes nothing set here.)
        self.inbox.chat_state_from_network(&room, &crate::inbox::NetChatState { muted_until: t.mute_until_ms, archived: t.archived(), ..Default::default() }, false);
        if t.unread() && !live {
            let _ = self.inbox.db().execute(
                "UPDATE room SET unread=MAX(unread, 1) WHERE room_id=?1 AND read_upto_ts < ?2",
                rusqlite::params![room, t.last_activity_ms],
            );
            self.inbox.emit("room", &room, "", NET, None);
        }
        Some(room)
    }

    fn apply_event(&self, ls: &Messenger, e: msgr::Event) {
        let me: i64 = self.me().and_then(|m| m.parse().ok()).unwrap_or(0);
        let room_of = |key: i64| self.room_of_portal(&key.to_string());
        match e {
            msgr::Event::Thread(t) => {
                self.apply_thread(ls, &t, true);
            }
            msgr::Event::Participant(p) => {
                if let Some(t) = ls.thread(p.thread_key) {
                    self.apply_thread(ls, &t, true);
                }
            }
            msgr::Event::Contact(c) => {
                if c.id != me {
                    let user = Inbox::user_id(NET, &c.id.to_string());
                    self.inbox.set_profile(&user, c.name.as_deref().unwrap_or(""), c.picture_url.as_deref().unwrap_or(""));
                    self.inbox.name_unnamed_dms(NET, &user, c.name.as_deref().unwrap_or(""));
                    if c.name.as_deref().is_some_and(|n| !n.is_empty()) && crate::names::was_asked(&user) {
                        self.inbox.names_learned(NET, &[user]);
                    }
                }
            }
            msgr::Event::Message(m) => {
                let room = room_of(m.thread_key).or_else(|| ls.thread(m.thread_key).and_then(|t| self.apply_thread(ls, &t, true)));
                if let Some(room) = room {
                    // A page of history asked by want_older_plain: no notifications for it.
                    let live = self.lock().older_anchor.get(&m.thread_key).is_none_or(|a| m.timestamp_ms >= *a);
                    self.apply_ls_message(&room, &m, live);
                    // A poll whose message came after it.
                    for p in ls.polls_of_message(&m.message_id) {
                        self.apply_poll(&p);
                    }
                }
            }
            msgr::Event::Poll(p) => self.apply_poll(&p),
            msgr::Event::Request { thread_key, pending } => {
                if let Some(room) = room_of(thread_key) {
                    self.inbox.set_request(&room, pending);
                }
            }
            msgr::Event::Archived { thread_key, archived } => {
                if let Some(room) = room_of(thread_key) {
                    self.inbox.chat_state_from_network(&room, &crate::inbox::NetChatState { archived: Some(archived), ..Default::default() }, true);
                }
            }
            msgr::Event::MessageDeleted { thread_key, message_id } => {
                if let Some(room) = room_of(thread_key) {
                    self.inbox.redact(&room, &message_id);
                }
            }
            msgr::Event::MessageEdited { message_id, text, .. } => {
                // This account's copy: a group message another account here got has the same ID.
                let room: Option<String> = self
                    .inbox
                    .db()
                    .query_row(
                        "SELECT m.room_id FROM rs_message m JOIN room r ON r.room_id=m.room_id WHERE m.remote_id=?1 AND r.network=?2 AND r.login_id=?3",
                        rusqlite::params![message_id, NET, self.me().unwrap_or_default()],
                        |r| r.get(0),
                    )
                    .ok();
                if let (Some(room), Some(text)) = (room, text) {
                    self.apply_edit(&room, &message_id, &text, crate::inbox::now_ms());
                }
            }
            msgr::Event::Reaction { thread_key, message_id, actor_id, reaction } => {
                if let Some(room) = room_of(thread_key) {
                    let mine = actor_id == me;
                    self.inbox.react(NET, &room, &message_id, &actor_id.to_string(), mine, reaction.as_deref().unwrap_or(""), crate::inbox::now_ms());
                }
            }
            msgr::Event::Read { thread_key, contact_id, watermark_ms } => {
                if let Some(room) = room_of(thread_key) {
                    if contact_id == me || contact_id == 0 {
                        self.inbox.read_elsewhere_upto(&room, watermark_ms);
                    } else {
                        self.inbox.receipt_upto(NET, &room, &contact_id.to_string(), watermark_ms);
                    }
                }
            }
            msgr::Event::Typing { thread_key, sender_id, typing } => {
                if let Some(room) = room_of(thread_key).filter(|_| sender_id != me) {
                    let timeout = if typing { 10_000 } else { 0 };
                    self.inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": Inbox::user_id(NET, &sender_id.to_string()), "timeout_ms": timeout, "type": "text" })));
                }
            }
            msgr::Event::ParticipantRemoved { thread_key, contact_id } => {
                if let Some(room) = room_of(thread_key) {
                    let user = if contact_id == me { crate::inbox::ME.to_string() } else { Inbox::user_id(NET, &contact_id.to_string()) };
                    let _ = self.inbox.db().execute("UPDATE member SET membership='leave' WHERE room_id=? AND user_id=?", rusqlite::params![room, user]);
                    self.inbox.emit("room", &room, "", NET, None);
                }
            }
            msgr::Event::MessageRange { thread_key, has_more_before, .. } => {
                // Only for a page asked by want_older_plain (the page's own ranges say nothing
                // of a scroll).
                let mut i = self.lock();
                if i.older_anchor.contains_key(&thread_key) {
                    i.older_range.insert(thread_key, has_more_before);
                }
            }
            msgr::Event::ThreadDeleted { thread_key } => {
                if room_of(thread_key).is_none() || tokio::runtime::Handle::try_current().is_err() {
                    return;
                }
                // Messenger also deletes a chat to write it again, sometimes over two answers:
                // gone for good only when it hasn't come back.
                let (me, ls) = (self.clone(), ls.clone());
                tokio::spawn(async move {
                    tokio::time::sleep(DELETE_SETTLES).await;
                    if ls.is_connected() && ls.thread(thread_key).is_none() {
                        me.thread_gone(thread_key);
                    }
                });
            }
            msgr::Event::Synced | msgr::Event::Disconnected(_) => {}
        }
    }

    /// A chat deleted on another device: out of the inbox here, its messages kept in the
    /// archive (nothing could bring them back). Written to again, its row brings it back.
    fn thread_gone(&self, thread_key: i64) {
        if let Some(room) = self.room_of_portal(&thread_key.to_string()) {
            self.inbox.chat_state_from_network(&room, &crate::inbox::NetChatState { archived: Some(true), ..Default::default() }, true);
        }
    }

    fn apply_ls_message(&self, room: &str, m: &msgr::Message, live: bool) {
        if m.message_id.is_empty() {
            return;
        }
        if m.is_unsent {
            self.inbox.redact(room, &m.message_id);
            return;
        }
        if let Some(ev) = self.inbox.event_of(room, &m.message_id) {
            if m.edit_count > 0
                && let Some(t) = &m.text {
                    self.apply_edit(room, &m.message_id, t, m.timestamp_ms);
                }
            // Its attachments came after it: shown now, in place of the "not supported" note.
            if !m.attachments.is_empty() && self.shown_as_unsupported(&ev) {
                let content = self.ls_content(room, m);
                self.inbox.update_content(room, &m.message_id, |c| {
                    let rel = c.get("m.relates_to").cloned();
                    *c = content;
                    if let Some(rel) = rel {
                        c["m.relates_to"] = rel;
                    }
                    true
                });
                self.add_extra_attachments(room, m);
            }
            return;
        }
        let me: i64 = self.me().and_then(|m| m.parse().ok()).unwrap_or(0);
        let mine = m.sender_id == me;
        // Sent from here: the message shown takes Messenger's ID now.
        if mine
            && let Some(ev) = m.offline_threading_id.as_ref().and_then(|o| self.inbox.event_of(room, &format!("pending-{o}"))) {
                self.inbox.sent(&ev, Some(&m.message_id), None);
                return;
            }
        let mut content = self.ls_content(room, m);
        if let Some(ev) = m.reply_to_message_id.as_deref().and_then(|r| self.inbox.event_of(room, r)) {
            content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
        }
        let sender = m.sender_id.to_string();
        self.inbox.add_message(NET, NewMessage { room, remote_id: &m.message_id, remote_sender: if mine { "" } else { &sender }, mine, ts: m.timestamp_ms, content, status: "sent", live });
        self.add_extra_attachments(room, m);
    }

    /// A message's new text from its sender. A photo's, video's or file's caption changes and
    /// the media stays (Messenger edits a caption as the message's text); the same text again
    /// (an edit Messenger sends twice, or a resync) changes nothing.
    fn apply_edit(&self, room: &str, remote_id: &str, text: &str, ts: i64) {
        let Some(event) = self.inbox.event_of(room, remote_id) else { return };
        let content: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&event], |r| r.get(0)).unwrap_or_default();
        let c: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
        match edit_kind(&c, text) {
            EditKind::Same => {}
            EditKind::Caption => self.inbox.edit_caption(room, remote_id, text, ts),
            EditKind::Text => self.inbox.edit(room, remote_id, json!({ "msgtype": "m.text", "body": text }), ts),
        }
    }

    fn shown_as_unsupported(&self, event: &str) -> bool {
        let content: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [event], |r| r.get(0)).unwrap_or_default();
        serde_json::from_str::<Value>(&content).is_ok_and(|c| c["com.omnichat.unsupported"] == true)
    }

    /// What a Lightspeed message shows: its text, or its first attachment (the text as caption).
    fn ls_content(&self, room: &str, m: &msgr::Message) -> Value {
        let text = m.text.clone().unwrap_or_default();
        if m.is_admin_message {
            return json!({ "msgtype": "m.notice", "body": text });
        }
        let shown: Vec<&msgr::Attachment> = m.attachments.iter().filter(|a| shows_as_media(a)).collect();
        if let Some(a) = shown.first() {
            return self.attachment_content(room, m, a, &text);
        }
        if let Some(card) = m.attachments.iter().find(|a| a.kind == msgr::ls::kind::XMA) {
            return card_content(card, &text);
        }
        if !text.is_empty() {
            let mut c = json!({ "msgtype": "m.text", "body": text });
            if let Some(map) = ls_mention_map(&text, &m.mentions) {
                c["com.omnichat.mentions"] = map;
            }
            return c;
        }
        if m.sticker_id.is_some() {
            return unsupported("Sticker");
        }
        unsupported(UNSUPPORTED)
    }

    /// The message's other photos and files, each a message of its own (`<id>/<n>`).
    fn add_extra_attachments(&self, room: &str, m: &msgr::Message) {
        let me: i64 = self.me().and_then(|m| m.parse().ok()).unwrap_or(0);
        let mine = m.sender_id == me;
        let sender = m.sender_id.to_string();
        for (i, a) in m.attachments.iter().filter(|a| shows_as_media(a)).enumerate().skip(1) {
            let remote = format!("{}/{i}", m.message_id);
            if self.inbox.event_of(room, &remote).is_some() {
                continue;
            }
            let content = self.attachment_content(room, m, a, "");
            self.inbox.add_message(NET, NewMessage { room, remote_id: &remote, remote_sender: if mine { "" } else { &sender }, mine, ts: m.timestamp_ms, content, status: "sent", live: false });
        }
    }

    /// A photo, video, voice message, file or sticker of a non-encrypted chat: shown at once,
    /// downloaded from Facebook's CDN when first seen (`download`).
    fn attachment_content(&self, room: &str, m: &msgr::Message, a: &msgr::Attachment, caption: &str) -> Value {
        use msgr::ls::kind;
        let (msgtype, what) = match a.kind {
            kind::IMAGE | kind::ANIMATED_IMAGE | kind::EPHEMERAL_IMAGE => ("m.image", "Photo"),
            kind::VIDEO | kind::EPHEMERAL_VIDEO => ("m.video", "Video"),
            kind::AUDIO => ("m.audio", "Voice message"),
            kind::STICKER => ("m.sticker", "Sticker"),
            _ => ("m.file", "File"),
        };
        let mime = attachment_mime(a);
        let name = a.filename.clone().unwrap_or_default();
        let source = json!({
            "type": "msgr-cdn", "url": attachment_url(a).unwrap_or_default(), "thread": m.thread_key, "mid": m.message_id,
            "fbid": a.fbid, "mime": mime, "name": name,
        });
        let uri = self.inbox.media_later(room, &source);
        let body = if !caption.is_empty() { caption.to_string() } else if !name.is_empty() && msgtype == "m.file" { name.clone() } else { what.to_string() };
        let mut info = json!({ "mimetype": mime });
        if a.filesize > 0 {
            info["size"] = json!(a.filesize);
        }
        if a.width > 0 && a.height > 0 {
            info["w"] = json!(a.width);
            info["h"] = json!(a.height);
        }
        if a.duration_ms > 0 {
            info["duration"] = json!(a.duration_ms);
        }
        let mut c = json!({ "msgtype": msgtype, "body": body, "url": uri, "info": info });
        if !name.is_empty() {
            c["filename"] = json!(name);
        }
        if a.kind == kind::AUDIO {
            c["org.matrix.msc3245.voice"] = json!({});
            c["org.matrix.msc1767.audio"] = json!({ "duration": a.duration_ms });
        }
        c
    }

    fn apply_e2ee_message(&self, m: IncomingMessage) {
        // Live unless it is our own (from another device of ours).
        let live = !m.from_me;
        self.apply_e2ee_message_as(m, live);
    }

    fn apply_e2ee_message_as(&self, m: IncomingMessage, live: bool) {
        let room = self.room_of_chat(&m.chat);
        let sender = if m.from_me { String::new() } else { m.sender_fbid.clone() };
        let ts = m.timestamp_ms;
        // Only the author edits or deletes a message, in a group as in a chat for two.
        let not_author = |id: &str| !author_may_change(self.inbox.author_of(&room, id), &sender, m.from_me);
        match &m.content {
            Consumer::Reaction { key, text, .. } => {
                self.inbox.react(NET, &room, &key.id, &sender, m.from_me, text, ts);
                return;
            }
            Consumer::Edit { key, text, .. } => {
                if not_author(&key.id) {
                    log::warn!("messenger e2ee: an edit of someone else's message, ignored");
                    return;
                }
                self.apply_edit(&room, &key.id, &text.text, ts);
                return;
            }
            Consumer::Revoke { key } => {
                if not_author(&key.id) {
                    log::warn!("messenger e2ee: a deletion of someone else's message, ignored");
                    return;
                }
                self.inbox.redact(&room, &key.id);
                return;
            }
            _ => {}
        }
        if self.inbox.event_of(&room, &m.id).is_some() {
            return;
        }
        let content = match &m.content {
            Consumer::Media { kind, media, caption, file_name, view_once } => Some(self.media_content(&room, *kind, media, caption.as_ref().map(|c| c.text.as_str()), file_name.as_deref(), *view_once)),
            other => e2ee_content(other),
        };
        let Some(mut content) = content else { return };
        if let Some(ev) = m.quoted.as_ref().and_then(|q| self.inbox.event_of(&room, &q.stanza_id)) {
            content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
        }
        self.inbox.add_message(NET, NewMessage { room: &room, remote_id: &m.id, remote_sender: &sender, mine: m.from_me, ts, content, status: "sent", live });
    }

    /// Who sent a message of a room ("" for ours), when it is known.
    /// A photo, video, voice message, file or sticker of an encrypted chat: shown at once,
    /// downloaded and decrypted when it is first seen (`download`).
    fn media_content(&self, room: &str, kind: MediaKind, media: &crate::msgr::e2ee_proto::Media, caption: Option<&str>, file_name: Option<&str>, view_once: bool) -> Value {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD;
        let (msgtype, what) = match kind {
            MediaKind::Image => ("m.image", "image"),
            MediaKind::Video => ("m.video", "video"),
            MediaKind::Audio | MediaKind::Voice => ("m.audio", "audio"),
            MediaKind::Document => ("m.file", "document"),
            MediaKind::Sticker => ("m.sticker", "sticker"),
        };
        let mime = if media.mimetype.is_empty() {
            match kind {
                MediaKind::Image => "image/jpeg",
                MediaKind::Video => "video/mp4",
                MediaKind::Audio | MediaKind::Voice => "audio/ogg",
                MediaKind::Sticker => "image/webp",
                MediaKind::Document => "application/octet-stream",
            }
            .to_string()
        } else {
            media.mimetype.clone()
        };
        let name = file_name.unwrap_or("").to_string();
        let source = json!({
            "type": "msgr-e2ee", "kind": what, "dp": media.direct_path, "mk": b64.encode(&media.media_key),
            "sha": b64.encode(&media.file_sha256), "esha": b64.encode(&media.file_enc_sha256),
            "len": media.file_length, "mime": mime, "name": name,
        });
        let uri = self.inbox.media_later(room, &source);
        let body = caption.filter(|c| !c.is_empty()).map(str::to_string).unwrap_or_else(|| if name.is_empty() { what.to_string() } else { name.clone() });
        let mut c = json!({ "msgtype": msgtype, "body": body, "url": uri, "filename": if name.is_empty() { what.to_string() } else { name },
                            "info": { "mimetype": mime, "size": media.file_length, "w": media.width, "h": media.height } });
        if kind == MediaKind::Voice {
            c["org.matrix.msc3245.voice"] = json!({});
        }
        if view_once {
            c["com.omnichat.view_once"] = json!("viewed");
        }
        c
    }

    /// Sends a photo, video, voice message, file or sticker in an encrypted chat: encrypted
    /// here, uploaded to Messenger's media server, then sent as a message that points to it.
    pub async fn send_media(&self, portal: &str, data: Vec<u8>, mime: &str, kind: MediaKind, caption: &str, file_name: &str, size: (u32, u32), seconds: u32) -> R<String> {
        use base64::Engine as _;
        use wacore::download::MediaType;
        let chat = match self.target_of(portal)? {
            Target::Encrypted(chat) => chat,
            Target::Thread(key) => return self.send_plain_media(key, &data, mime, kind, caption, file_name).await,
        };
        let e = self.e2ee()?;
        let (media_type, mms) = match kind {
            MediaKind::Image => (MediaType::Image, "image"),
            MediaKind::Video => (MediaType::Video, "video"),
            // Messenger takes voice messages only, not audio files (as whatsmeow found).
            MediaKind::Audio | MediaKind::Voice => (MediaType::Audio, "ptt"),
            MediaKind::Sticker => (MediaType::Sticker, "image"),
            MediaKind::Document => (MediaType::Document, "document"),
        };
        let enc = wacore::upload::encrypt_media(&data, media_type).map_err(|e| err(format!("couldn't encrypt the file: {e}")))?;
        let (auth, hosts) = e.media_conn().await.map_err(err)?;
        // The last host (rupload.facebook.com) is the one that takes Messenger's uploads.
        let host = hosts.last().cloned().unwrap_or_default();
        let token = base64::engine::general_purpose::URL_SAFE.encode(enc.file_enc_sha256);
        let url = url::Url::parse_with_params(&format!("https://{host}/wa-msgr/mms/{mms}/{token}"), &[("auth", auth.as_str()), ("token", token.as_str())])
            .map_err(err)?;
        let resp = self
            .http
            .post(url.as_str())
            .header("Origin", "https://www.messenger.com")
            .header("Referer", "https://www.messenger.com/")
            .headers(self.browser().headers())
            .body(enc.data_to_upload)
            .send()
            .await
            .map_err(err)?;
        if !resp.status().is_success() {
            return Err(err(format!("Messenger's media server refused the file ({})", resp.status())));
        }
        let up: Value = resp.json().await.map_err(err)?;
        let direct_path = up["direct_path"].as_str().unwrap_or_default().to_string();
        if direct_path.is_empty() {
            return Err(err("Messenger's media server gave no address for the file"));
        }
        let media = crate::msgr::e2ee_proto::Media {
            file_sha256: enc.file_sha256.to_vec(),
            media_key: enc.media_key.to_vec(),
            file_enc_sha256: enc.file_enc_sha256.to_vec(),
            direct_path,
            media_key_timestamp: crate::inbox::now_ms() / 1000,
            file_length: data.len() as u64,
            mimetype: mime.to_string(),
            object_id: up["object_id"].as_str().map(str::to_string).or_else(|| up["handle"].as_str().map(str::to_string)).unwrap_or_default(),
            width: size.0,
            height: size.1,
            seconds,
        };
        let caption = (!caption.is_empty()).then(|| crate::msgr::e2ee_proto::MessageText::plain(caption));
        let name = (!file_name.is_empty()).then(|| file_name.to_string());
        e.send(&chat, Consumer::Media { kind, media, caption, file_name: name, view_once: false }, None).await.map_err(err)
    }

    /// A photo, video, voice message or file in a non-encrypted chat: uploaded as messenger.com
    /// does (`msgr::upload`), then sent; the message ID (`pending-<otid>` until echoed).
    async fn send_plain_media(&self, thread_key: i64, data: &[u8], mime: &str, kind: MediaKind, caption: &str, file_name: &str) -> R<String> {
        let ls = self.ls()?;
        let name = if file_name.is_empty() { default_file_name(kind, mime) } else { file_name.to_string() };
        let up = msgr::upload::Upload { data, file_name: &name, mime, voice: kind == MediaKind::Voice };
        // The socket's page tokens first; a fresh page read when they no longer pass.
        let id = match ls.upload(&self.http, thread_key, &up).await {
            Ok(id) => id,
            Err(first) => {
                log::info!("messenger upload: {first}; again with a fresh page");
                let s = self.fresh_session().await.map_err(err)?;
                msgr::upload::upload(&self.http, &s, thread_key, &up).await.map_err(err)?
            }
        };
        let otid = ls.send(thread_key, caption, None, &[id]).await.map_err(err)?;
        Ok(format!("pending-{otid}"))
    }

    /// Downloads an attachment: from Facebook's CDN for non-encrypted chats (`msgr-cdn`, with
    /// the newest link Lightspeed gave), else decrypted (`media_content`'s source).
    pub async fn download(&self, source: &Value) -> R<Vec<u8>> {
        use base64::Engine as _;
        use wacore::download::{DownloadUtils, MediaType};
        if source["type"] == "msgr-cdn" {
            let mut url = source["url"].as_str().unwrap_or_default().to_string();
            // Links expire: the one of the message as Lightspeed knows it now, when newer.
            if let (Some(key), Some(mid), Some(fbid), Ok(ls)) = (source["thread"].as_i64(), source["mid"].as_str(), source["fbid"].as_str(), self.ls()) {
                let msgs = ls.messages(key);
                let fresh = msgs.iter().filter(|m| m.message_id == mid).flat_map(|m| m.attachments.iter()).find(|a| a.fbid == fbid).and_then(attachment_url);
                if let Some(u) = fresh {
                    url = u;
                }
            }
            return self.fetch_cdn(&url).await;
        }
        let b64 = base64::engine::general_purpose::STANDARD;
        let s = |k: &str| source[k].as_str().unwrap_or_default().to_string();
        let dp = s("dp");
        if !dp.starts_with('/') {
            return Err(err("this attachment has no address"));
        }
        let key = b64.decode(s("mk")).map_err(|_| err("bad media key"))?;
        let esha = b64.decode(s("esha")).unwrap_or_default();
        let (media_type, mms) = match s("kind").as_str() {
            "image" => (MediaType::Image, "image"),
            "video" => (MediaType::Video, "video"),
            "audio" => (MediaType::Audio, "audio"),
            "sticker" => (MediaType::Sticker, "image"),
            _ => (MediaType::Document, "document"),
        };
        let hosts = self.e2ee()?.media_hosts().await.map_err(|e| err(e.to_string()))?;
        let hash = base64::engine::general_purpose::URL_SAFE.encode(&esha);
        let mut last = String::new();
        for host in hosts {
            let url = format!("https://{host}{dp}&hash={hash}&mms-type={mms}&__wa-mms=");
            // messenger.com's script reads the encrypted file (it decrypts it): a cross-site fetch.
            let rb = crate::chrome_net::fetch_without_cookies(self.http.get(&url).headers(self.browser().headers()), &wreq::Method::GET, &url, "https://www.messenger.com/");
            let resp = match rb.send().await {
                Ok(r) => r,
                Err(e) => { last = e.to_string(); continue; }
            };
            if !resp.status().is_success() {
                last = format!("Messenger's media server answered {}", resp.status());
                if matches!(resp.status().as_u16(), 403 | 404 | 410) {
                    break;
                }
                continue;
            }
            let data = crate::chrome_net::body_capped(resp, crate::chrome_net::MAX_MEDIA).await.map_err(err)?;
            return DownloadUtils::verify_and_decrypt(&data, &key, media_type).map_err(|e| err(format!("couldn't decrypt the attachment: {e:?}")));
        }
        log::warn!("messenger: attachment not downloaded: {last}");
        Err(err(if last.is_empty() { "couldn't download the attachment".to_string() } else { last }))
    }

    // ---- Actions ----

    /// Sends a text; the message's ID on Messenger (`pending-<otid>` until Lightspeed echoes it).
    /// `reply` = (remote ID, remote sender) of the message answered.
    /// Its "@Name" parts mention people (`mentions`: name, app user ID; none for a plain text).
    /// Non-encrypted chats take the mentions by place in the text (`mention_data`); encrypted
    /// ones as Meta's apps write them, "@<fbid>@msgr" in the text with the JID in
    /// `mentionedJID` (the receiving app shows the name).
    pub async fn send_text_mentioning(&self, portal: &str, text: &str, reply: Option<(String, String)>, mentions: &[(String, String)]) -> R<String> {
        let picks: Vec<(String, i64)> = mentions.iter().filter_map(|(name, uid)| Some((name.clone(), fbid_of_user(uid)?))).collect();
        match self.target_of(portal)? {
            Target::Thread(key) => {
                let reply_to = reply.as_ref().map(|r| r.0.as_str()).filter(|r| !r.starts_with("pending-"));
                let otid = self.ls()?.send_mentioning(key, text, reply_to, &[], &ls_mentions_in(text, &picks)).await.map_err(err)?;
                Ok(format!("pending-{otid}"))
            }
            Target::Encrypted(chat) => {
                let quoted = reply.map(|(id, sender)| Quoted { stanza_id: id, remote_jid: chat.jid.clone(), participant: self.jid_of_sender(&sender) });
                self.e2ee()?.send(&chat, Consumer::Text(e2ee_mention_text(text, &picks)), quoted).await.map_err(err)
            }
        }
    }

    fn jid_of_sender(&self, remote_sender: &str) -> String {
        let fbid = if remote_sender.is_empty() { self.me().unwrap_or_default() } else { remote_sender.to_string() };
        format!("{fbid}@msgr")
    }

    /// A reaction (empty `key`: removed) on a message of an encrypted chat.
    pub async fn react(&self, portal: &str, remote: &str, remote_sender: &str, mine: bool, key: &str) -> R<()> {
        match self.target_of(portal)? {
            Target::Encrypted(chat) => {
                let participant = if chat.is_group { self.jid_of_sender(remote_sender) } else { String::new() };
                let k = MessageKey { remote_jid: chat.jid.clone(), from_me: mine, id: remote.to_string(), participant };
                let content = Consumer::Reaction { key: k, text: key.to_string(), timestamp_ms: crate::inbox::now_ms() };
                self.e2ee()?.send(&chat, content, None).await.map(|_| ()).map_err(err)
            }
            Target::Thread(thread_key) => {
                sent_already(remote)?;
                self.ls()?.react(thread_key, remote, key).await.map_err(err)
            }
        }
    }

    /// Retracts a message of ours for everyone (encrypted chats); someone else's in a group is
    /// removed as an admin would.
    pub async fn revoke(&self, portal: &str, remote: &str, remote_sender: &str, mine: bool) -> R<()> {
        match self.target_of(portal)? {
            Target::Encrypted(chat) => {
                let participant = if chat.is_group && !mine { self.jid_of_sender(remote_sender) } else { String::new() };
                let key = MessageKey { remote_jid: chat.jid.clone(), from_me: mine, id: remote.to_string(), participant };
                self.e2ee()?.send(&chat, Consumer::Revoke { key }, None).await.map(|_| ()).map_err(err)
            }
            // Messenger unsends only one's own messages; someone else's goes from our view.
            Target::Thread(thread_key) => {
                sent_already(remote)?;
                let ls = self.ls()?;
                let r = if mine { ls.unsend(remote).await } else { ls.delete_for_me(thread_key, remote).await };
                r.map_err(err)
            }
        }
    }

    /// Changes the text of a message of ours (encrypted chats).
    pub async fn edit(&self, portal: &str, remote: &str, text: &str) -> R<()> {
        match self.target_of(portal)? {
            Target::Encrypted(chat) => {
                let key = MessageKey { remote_jid: chat.jid.clone(), from_me: true, id: remote.to_string(), participant: String::new() };
                let content = Consumer::Edit { key, text: crate::msgr::e2ee_proto::MessageText::plain(text), timestamp_ms: crate::inbox::now_ms() };
                self.e2ee()?.send(&chat, content, None).await.map(|_| ()).map_err(err)
            }
            Target::Thread(_) => {
                sent_already(remote)?;
                self.ls()?.edit(remote, text).await.map_err(err)
            }
        }
    }

    // ---- Chats: groups, polls, requests, blocking (non-encrypted chats) ----

    /// What the app may offer in a chat: group settings and polls in non-encrypted chats,
    /// blocking in one-to-one chats.
    pub fn room_caps(&self, portal: &str, is_dm: bool) -> Value {
        let target = self.target_of(portal);
        let plain = matches!(target, Ok(Target::Thread(_)));
        // Encrypted groups not yet sent to: nothing can be sent there.
        let send = target.is_ok();
        let group = plain && !is_dm;
        json!({
            "send_text": send, "send_media": send, "send_file": send, "send_voice": send, "send_sticker": send,
            "reply": send, "edit": send, "react": send, "unsend": send,
            "mute": true, "mark_unread": true, "delete": true, "block": is_dm, "polls": plain,
            "rename": group, "avatar": group, "members": group, "leave": group,
        })
    }

    /// The Lightspeed thread of a non-encrypted chat; an error for the encrypted ones.
    fn plain(&self, portal: &str, what: &str) -> R<(Messenger, i64)> {
        match self.target_of(portal)? {
            Target::Thread(key) => Ok((self.ls()?, key)),
            Target::Encrypted(_) => Err(EngineError::NotYet(format!("{what} in end-to-end encrypted Messenger chats"))),
        }
    }

    /// Starts a poll (several answers can be chosen, as on Messenger).
    pub async fn create_poll(&self, portal: &str, question: &str, answers: &[String]) -> R<()> {
        let (ls, key) = self.plain(portal, "polls")?;
        ls.create_poll(key, question, answers).await.map_err(err)
    }

    /// Our answers to a poll: its ID and the answers' IDs (the poll's message carries both).
    /// A poll whose answers aren't all known here is asked for in full first, and the vote
    /// waits for it (a few seconds at most), as an answer Messenger doesn't know is refused.
    pub async fn vote_poll(&self, portal: &str, poll_id: i64, answers: &[String]) -> R<()> {
        let (ls, key) = self.plain(portal, "polls")?;
        let ids: Vec<i64> = answers.iter().filter_map(|a| a.parse().ok()).collect();
        if ids.len() != answers.len() {
            return Err(EngineError::msg("unknown answer"));
        }
        let known = |ls: &Messenger| ls.poll(poll_id).is_some_and(|p| p.options.len() >= 2 && ids.iter().all(|i| p.options.iter().any(|o| o.0 == *i)));
        if !known(&ls) {
            ls.fetch_poll(key, poll_id).await.map_err(err)?;
            let mut waited = 0;
            while !known(&ls) && waited < 4_000 {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                waited += 200;
            }
            if !known(&ls) {
                return Err(EngineError::msg("The poll is still loading. Try again in a moment."));
            }
        }
        ls.vote_poll(key, poll_id, &ids).await.map_err(err)
    }

    /// Asks Messenger for a poll in full (its answers may have come a few at a time).
    pub async fn refresh_poll(&self, portal: &str, poll_id: i64) -> R<()> {
        let (ls, key) = self.plain(portal, "polls")?;
        ls.fetch_poll(key, poll_id).await.map_err(err)
    }

    pub async fn rename(&self, portal: &str, name: &str) -> R<()> {
        let (ls, key) = self.plain(portal, "renaming groups")?;
        ls.rename_thread(key, name).await.map_err(err)
    }

    /// A group's new picture: uploaded, then set.
    pub async fn set_picture(&self, portal: &str, data: &[u8]) -> R<()> {
        let (ls, key) = self.plain(portal, "group pictures")?;
        let up = msgr::upload::Upload { data, file_name: "avatar.jpg", mime: "image/jpeg", voice: false };
        let id = ls.upload(&self.http, key, &up).await.map_err(err)?;
        ls.set_thread_image(key, id).await.map_err(err)
    }

    /// Adds (`invite`/`join`) or removes (`leave`/`ban`) someone (an fbid), or leaves (`None`).
    pub async fn set_member(&self, portal: &str, fbid: Option<i64>, membership: &str) -> R<()> {
        let (ls, key) = self.plain(portal, "changing members")?;
        let me: i64 = self.me().and_then(|m| m.parse().ok()).ok_or_else(|| err("Messenger is not connected"))?;
        let r = match (fbid, membership) {
            (Some(id), "invite" | "join") if id != me => ls.add_participants(key, &[id]).await,
            (Some(id), _) if id != me => ls.remove_participant(key, id).await,
            (_, "leave") => ls.remove_participant(key, me).await,
            _ => return Err(err("unknown membership change")),
        };
        r.map_err(err)
    }

    /// Blocks or unblocks the other person of a one-to-one chat (on Messenger, for every chat).
    pub async fn set_blocked(&self, portal: &str, block: bool) -> R<()> {
        let peer = match self.target_of(portal)? {
            Target::Encrypted(chat) if !chat.is_group => chat.id().to_string(),
            Target::Thread(key) => {
                let meta: Value = self.get(&format!("thread.{key}")).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
                meta["peer"].as_str().unwrap_or_default().to_string()
            }
            _ => String::new(),
        };
        let id: i64 = peer.parse().map_err(|_| err("blocking works in one-to-one chats"))?;
        self.ls()?.set_blocked(id, block).await.map_err(err)
    }

    /// Accepts a message request.
    pub async fn accept_request(&self, portal: &str) -> R<()> {
        let key: i64 = portal.parse().map_err(|_| err("this chat isn't a Messenger message request"))?;
        self.ls()?.accept_request(key).await.map_err(err)
    }

    /// Deletes the chat from the Messenger account (also declines a message request).
    pub async fn delete_thread(&self, portal: &str) -> R<()> {
        let key: i64 = portal.parse().map_err(|_| err("this chat can't be deleted on Messenger from here yet"))?;
        self.ls()?.delete_thread(key).await.map_err(err)
    }

    /// A poll of a non-encrypted chat on the message that started it: its answers (by their
    /// Messenger IDs) and everyone's choices, as the app's polls show them.
    fn apply_poll(&self, p: &msgr::Poll) {
        let Some(mid) = p.message_id.as_deref() else { return };
        let Some(room) = self.room_of_portal(&p.thread_key.to_string()) else { return };
        let Some(event) = self.inbox.event_of(&room, mid) else { return };
        if p.options.is_empty() {
            return;
        }
        let content = poll_content(p);
        self.inbox.update_content(&room, mid, |c| {
            let mut next = content.clone();
            if let Some(rel) = c.get("m.relates_to") {
                next["m.relates_to"] = rel.clone();
            }
            if *c == next {
                return false;
            }
            *c = next;
            true
        });
        let me: i64 = self.me().and_then(|m| m.parse().ok()).unwrap_or(0);
        for (voter, chosen) in &p.votes {
            let sender = if *voter == me { crate::inbox::ME.to_string() } else { Inbox::user_id(NET, &voter.to_string()) };
            let answers: Vec<String> = chosen.iter().map(|o| o.to_string()).collect();
            // A new answer only when it changed (the latest one counts).
            if self.latest_answers(&event, &sender).unwrap_or_default() != answers {
                self.inbox.poll_response(&room, &event, &sender, &answers, crate::inbox::now_ms());
            }
        }
    }

    /// Someone's latest answers to a poll shown here.
    fn latest_answers(&self, poll_event: &str, sender: &str) -> Option<Vec<String>> {
        let content: String = self
            .inbox
            .db()
            .query_row(
                "SELECT content FROM event WHERE type='org.matrix.msc3381.poll.response' AND sender=?
                   AND json_extract(content, '$.\"m.relates_to\".event_id')=? ORDER BY ts DESC, rowid DESC LIMIT 1",
                rusqlite::params![sender, poll_event],
                |r| r.get(0),
            )
            .ok()?;
        let c: Value = serde_json::from_str(&content).ok()?;
        Some(c["org.matrix.msc3381.poll.response"]["answers"].as_array()?.iter().filter_map(|a| a.as_str().map(str::to_string)).collect())
    }

    /// Marks a chat read on Messenger: the encrypted messages received since the last time,
    /// and the thread's read mark.
    /// Muted, archived or marked unread here: in Messenger too (its chat list's tasks).
    pub async fn push_state(&self, portal: &str, s: crate::inbox::NetChatState) {
        let Ok(key) = portal.parse::<i64>() else { return };
        let Ok(ls) = self.ls() else { return };
        if let Some(until) = s.muted_until
            && let Err(e) = ls.mute_thread(key, until).await {
                log::info!("messenger mute: {e}");
            }
        let known_group = self.get(&format!("thread.{key}")).and_then(|m| serde_json::from_str::<Value>(&m).ok()).and_then(|m| m["g"].as_i64());
        if let Some(on) = s.archived
            && let Err(e) = ls.archive_thread(key, on, known_group).await {
                log::info!("messenger archive: {e}");
            }
        if s.unread_mark == Some(true)
            && let Err(e) = ls.mark_unread(key).await {
                log::info!("messenger unread mark: {e}");
            }
    }

    pub async fn mark_read(&self, room: &str, portal: &str) {
        let since: i64 = self.get(&format!("readts.{room}")).and_then(|s| s.parse().ok()).unwrap_or(0);
        let rows: Vec<(String, String, i64)> = {
            let db = self.inbox.db();
            let mut st = match db.prepare(
                "SELECT m.remote_id, m.remote_sender, e.ts FROM rs_message m JOIN event e ON e.event_id=m.event_id
                 WHERE m.room_id=? AND e.sender<>? AND e.ts>? AND m.remote_id NOT LIKE 'pending-%' ORDER BY e.ts DESC LIMIT 50",
            ) {
                Ok(s) => s,
                Err(_) => return,
            };
            st.query_map(rusqlite::params![room, crate::inbox::ME, since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map(|it| it.flatten().collect())
                .unwrap_or_default()
        };
        let last_ts = rows.iter().map(|r| r.2).max().unwrap_or(0);
        match self.target_of(portal) {
            Ok(Target::Encrypted(chat)) => {
                let Ok(e) = self.e2ee() else { return };
                // One receipt per sender (it matters in groups), newest first as the apps send.
                let mut by_sender: BTreeMap<String, Vec<String>> = BTreeMap::new();
                for (id, sender, _) in rows {
                    by_sender.entry(sender).or_default().push(id);
                }
                for (sender, ids) in by_sender {
                    if let Err(err) = e.mark_read(&chat, &sender, &ids) {
                        log::info!("messenger mark read: {err}");
                        return;
                    }
                }
            }
            Ok(Target::Thread(key)) => {
                let Ok(ls) = self.ls() else { return };
                let upto = ls.thread(key).map(|t| t.last_activity_ms).unwrap_or(0).max(last_ts);
                if upto == 0 {
                    return;
                }
                if let Err(e) = ls.mark_read(key, upto).await {
                    log::info!("messenger mark read: {e}");
                    return;
                }
            }
            Err(_) => return,
        }
        if last_ts > since {
            self.set(&format!("readts.{room}"), &last_ts.to_string());
        }
    }

    /// Typing: a Lightspeed task in non-encrypted chats, a `chatstate` on the encrypted socket
    /// in the others.
    pub async fn typing(&self, portal: &str, typing: bool) {
        match self.target_of(portal) {
            Ok(Target::Thread(key)) => {
                if let Ok(ls) = self.ls() {
                    let _ = ls.typing(key, typing).await;
                }
            }
            Ok(Target::Encrypted(chat)) => {
                if let Ok(e) = self.e2ee() {
                    let _ = e.chat_presence(&chat, typing, false);
                }
            }
            Err(_) => {}
        }
    }

    /// A picture of Facebook's CDN (profile and chat pictures).
    pub async fn fetch_cdn(&self, url: &str) -> R<Vec<u8>> {
        if !is_cdn(url) {
            return Err(err("media not allowed"));
        }
        // As messenger.com's <img> or <video> loads it (Chrome's Accept, fetch metadata, order).
        let r = crate::chrome_net::subresource(self.http.get(url).headers(self.browser().headers()), url, "https://www.messenger.com/", crate::chrome_net::Media::of(url))
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(err)?;
        if !r.status().is_success() {
            return Err(err(format!("Messenger's server answered {}", r.status())));
        }
        crate::chrome_net::body_capped(r, crate::chrome_net::MAX_MEDIA).await.map_err(err)
    }
}

/// The login step asking for the backup's PIN (optional), with `instructions` and their
/// `tr` arguments.
pub fn pin_step(session_id: &str, instructions: &str, args: &[String]) -> Value {
    json!({ "session_id": session_id, "network": NET, "step": {
        "type": "user_input", "step_id": "pin",
        "instructions": instructions, "instructions_args": args,
        "user_input": { "fields": [{ "type": "password", "id": "pin", "name": "Messenger PIN",
            "description": "6 digits, optional: leave it empty to skip. Mosaik never stores it." }] }
    }})
}

/// The page read says the session is gone (logged out or a checkpoint), not a network failure.
/// Whether an edit or a deletion may change a stored message (`author`: `Inbox::author_of`):
/// the user's own from the user's devices, someone's from that person only.
fn author_may_change(author: Option<Option<String>>, sender: &str, from_me: bool) -> bool {
    match author {
        Some(None) => from_me,
        Some(Some(a)) => !from_me && a == sender,
        None => false,
    }
}

/// A Lightspeed client's event callback and the channel its events come out of.
fn event_channel() -> (Arc<dyn Fn(msgr::Event) + Send + Sync>, mpsc::UnboundedReceiver<msgr::Event>) {
    let (tx, rx) = mpsc::unbounded_channel::<msgr::Event>();
    let on_event: Arc<dyn Fn(msgr::Event) + Send + Sync> = Arc::new(move |e| {
        let _ = tx.send(e);
    });
    (on_event, rx)
}

fn logged_out(e: &str) -> bool {
    e.contains("logged out") || e.contains("checkpoint") || e.contains("c_user and xs")
}

/// Links of Facebook's picture servers.
pub fn is_cdn(url: &str) -> bool {
    crate::cdn::on(url, &["fbcdn.net", "fbsbx.com"])
}

const UNSUPPORTED: &str = "Message not supported here yet: open Messenger to see it.";

fn unsupported(body: &str) -> Value {
    json!({ "msgtype": "m.notice", "body": body, "com.omnichat.unsupported": true })
}

/// A message ID Messenger gave (not ours while it is being sent).
fn sent_already(remote: &str) -> R<()> {
    if remote.starts_with("pending-") || remote.is_empty() {
        return Err(err("this message isn't sent yet"));
    }
    Ok(())
}

/// Attachments shown as a picture, video, sound or file (not link cards).
fn shows_as_media(a: &msgr::Attachment) -> bool {
    a.kind != msgr::ls::kind::XMA && attachment_url(a).is_some()
}

/// The link of an attachment's file (its picture for photos without one).
fn attachment_url(a: &msgr::Attachment) -> Option<String> {
    a.playable_url.clone().or_else(|| a.preview_url.clone()).filter(|u| is_cdn(u))
}

fn attachment_mime(a: &msgr::Attachment) -> String {
    use msgr::ls::kind;
    let given = if a.playable_url.is_some() { a.playable_mime.clone() } else { a.preview_mime.clone() };
    given.filter(|m| m.contains('/')).unwrap_or_else(|| {
        match a.kind {
            kind::IMAGE | kind::EPHEMERAL_IMAGE => "image/jpeg",
            kind::ANIMATED_IMAGE => "image/gif",
            kind::VIDEO | kind::EPHEMERAL_VIDEO => "video/mp4",
            kind::AUDIO => "audio/mpeg",
            kind::STICKER => "image/png",
            _ => "application/octet-stream",
        }
        .to_string()
    })
}

/// How a sender's edit changes a message shown here.
#[derive(Debug, PartialEq)]
enum EditKind {
    /// It says that already.
    Same,
    /// A photo, video, voice message or file: its caption.
    Caption,
    Text,
}

fn edit_kind(content: &Value, text: &str) -> EditKind {
    let media = matches!(content["msgtype"].as_str(), Some("m.image" | "m.video" | "m.audio" | "m.file"));
    if content["body"].as_str() == Some(text) {
        EditKind::Same
    } else if media {
        EditKind::Caption
    } else {
        EditKind::Text
    }
}

/// The fbid of an app user ID of Messenger (`@messenger_<fbid>:…`).
fn fbid_of_user(user_id: &str) -> Option<i64> {
    match crate::names::split_user(user_id) {
        Some((net, remote)) if net == NET => remote.parse().ok(),
        _ => None,
    }
}

/// The text between two UTF-16 positions (Messenger counts mentions in UTF-16 code units).
fn utf16_slice(text: &str, offset: usize, length: usize) -> Option<String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let end = offset.checked_add(length)?.min(units.len());
    (offset < end).then(|| String::from_utf16_lossy(&units[offset..end]))
}

/// The mentions of a non-encrypted chat's message as the app keeps them: the name as written
/// (without its "@") → the person. "@everyone" and other mentions of the whole chat are left
/// as text.
fn ls_mention_map(text: &str, mentions: &[msgr::Mention]) -> Option<Value> {
    let mut map = serde_json::Map::new();
    for m in mentions.iter().filter(|m| matches!(m.kind.as_str(), "p" | "s" | "")) {
        let Some(shown) = utf16_slice(text, m.offset, m.length) else { continue };
        let name = shown.trim().trim_start_matches('@').trim().to_string();
        if !name.is_empty() {
            map.insert(name, json!(Inbox::user_id(NET, &m.id.to_string())));
        }
    }
    (!map.is_empty()).then_some(Value::Object(map))
}

/// Where each "@Name" picked is in the text, as Messenger's send task takes mentions: UTF-16
/// offset and length of "@Name", type "p" (a person). Overlaps keep the first (the longer
/// name when two start at the same place).
fn ls_mentions_in(text: &str, picks: &[(String, i64)]) -> Vec<msgr::Mention> {
    let mut found: Vec<msgr::Mention> = Vec::new();
    for (name, id) in picks {
        if name.is_empty() {
            continue;
        }
        let at = format!("@{name}");
        for (i, _) in text.match_indices(&at) {
            found.push(msgr::Mention { id: *id, offset: text[..i].encode_utf16().count(), length: at.encode_utf16().count(), kind: "p".into() });
        }
    }
    found.sort_by_key(|m| (m.offset, std::cmp::Reverse(m.length)));
    let mut out: Vec<msgr::Mention> = Vec::new();
    for m in found {
        if out.last().is_none_or(|p| m.offset >= p.offset + p.length) {
            out.push(m);
        }
    }
    out
}

/// A text of an encrypted chat with its mentions written as Meta's apps write them: "@Name"
/// becomes "@<fbid>@msgr", whose JID goes in `mentionedJID`.
fn e2ee_mention_text(text: &str, picks: &[(String, i64)]) -> crate::msgr::e2ee_proto::MessageText {
    let mut picks: Vec<&(String, i64)> = picks.iter().filter(|(n, _)| !n.is_empty() && text.contains(&format!("@{n}"))).collect();
    // Longest first: "@Ann Lee" must not lose its end to "@Ann".
    picks.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
    let mut out = text.to_string();
    let mut jids: Vec<String> = Vec::new();
    for (name, id) in picks {
        let jid = format!("{id}@msgr");
        if out.contains(&format!("@{name}")) {
            out = out.replace(&format!("@{name}"), &format!("@{jid}"));
            if !jids.contains(&jid) {
                jids.push(jid);
            }
        }
    }
    crate::msgr::e2ee_proto::MessageText { text: out, mentioned_jids: jids }
}

/// A text of an encrypted chat: its mentions ("@<fbid>@msgr", or "@<fbid>") written "@<fbid>"
/// with the person in `com.omnichat.mentions`, so the app shows their current name there.
fn e2ee_text(t: &crate::msgr::e2ee_proto::MessageText) -> Value {
    let mut body = t.text.clone();
    let mut map = serde_json::Map::new();
    for jid in &t.mentioned_jids {
        let Some(fbid) = jid.split('@').next().filter(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_digit())) else { continue };
        body = body.replace(&format!("@{fbid}@msgr"), &format!("@{fbid}"));
        if body.contains(&format!("@{fbid}")) {
            map.insert(fbid.to_string(), json!(Inbox::user_id(NET, fbid)));
        }
    }
    let mut c = json!({ "msgtype": "m.text", "body": body });
    if !map.is_empty() {
        c["com.omnichat.mentions"] = Value::Object(map);
    }
    c
}

/// A shared link or post (an "XMA" card): the text, with the card as a link preview.
fn card_content(card: &msgr::Attachment, text: &str) -> Value {
    let title = card.title.clone().unwrap_or_default();
    let url = card.action_url.clone().unwrap_or_default();
    let body = if !text.is_empty() {
        text.to_string()
    } else {
        [title.as_str(), url.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join("\n")
    };
    if body.is_empty() {
        return unsupported(UNSUPPORTED);
    }
    let mut out = json!({ "msgtype": "m.text", "body": body });
    if !url.is_empty() {
        let mut p = json!({ "matched_url": url, "og:url": url });
        if !title.is_empty() {
            p["og:title"] = json!(title);
        }
        if let Some(d) = card.subtitle.as_deref().filter(|d| !d.is_empty()) {
            p["og:description"] = json!(d);
        }
        out["com.beeper.linkpreviews"] = json!([p]);
    }
    out
}

/// A poll as the app shows polls: answers by their Messenger IDs, several choices allowed.
fn poll_content(p: &msgr::Poll) -> Value {
    let question = p.question.clone().unwrap_or_else(|| "Poll".into());
    let answers: Vec<Value> = p.options.iter().map(|(id, text)| json!({ "id": id.to_string(), "org.matrix.msc1767.text": text })).collect();
    json!({
        "org.matrix.msc3381.poll.start": {
            "kind": "org.matrix.msc3381.poll.disclosed",
            "max_selections": p.options.len().max(1),
            "question": { "org.matrix.msc1767.text": question },
            "answers": answers,
        },
        "org.matrix.msc1767.text": question,
        "body": question,
        "com.omnichat.msgr_poll": p.poll_id,
    })
}

/// A name for a file sent without one (Messenger's upload wants one).
fn default_file_name(kind: MediaKind, mime: &str) -> String {
    let ext = mime.split('/').nth(1).map(|e| e.split(';').next().unwrap_or(e)).unwrap_or("bin");
    let ext = match ext {
        "jpeg" => "jpg",
        "quicktime" => "mov",
        "mpeg" if mime.starts_with("audio/") => "mp3",
        e => e,
    };
    let stem = match kind {
        MediaKind::Image | MediaKind::Sticker => "photo",
        MediaKind::Video => "video",
        MediaKind::Audio | MediaKind::Voice => "audio",
        MediaKind::Document => "file",
    };
    format!("{stem}.{ext}")
}

/// A `MessageApplication` (as the backup keeps them) to its consumer content and quote.
fn decode_application(buf: &[u8]) -> Option<(Consumer, Option<Quoted>)> {
    use crate::msgr::e2ee_proto::{AppContent, MessageApplication};
    let a = MessageApplication::decode(buf).ok()?;
    let consumer = match &a.content {
        AppContent::Consumer(sub) => Consumer::decode(&sub.payload).ok()?,
        _ => return None,
    };
    Some((consumer, a.metadata.quoted))
}

/// What an encrypted message shows; None for kinds handled elsewhere (reactions, edits).
fn e2ee_content(c: &Consumer) -> Option<Value> {
    Some(match c {
        Consumer::Text(t) => e2ee_text(t),
        Consumer::ExtendedText { text, url, title, description } => {
            let mut out = e2ee_text(text);
            if !url.is_empty() {
                let mut p = json!({ "matched_url": url, "og:url": url });
                if !title.is_empty() {
                    p["og:title"] = json!(title);
                }
                if !description.is_empty() {
                    p["og:description"] = json!(description);
                }
                out["com.beeper.linkpreviews"] = json!([p]);
            }
            out
        }
        Consumer::Media { kind, caption, .. } => {
            // Said in the app's language (crate::said): the kind, and the caption as it is.
            let (with_caption, alone) = match kind {
                MediaKind::Image => ("Photo: %1$s", "Photo (open Messenger to see it)"),
                MediaKind::Video => ("Video: %1$s", "Video (open Messenger to see it)"),
                MediaKind::Audio | MediaKind::Voice => ("Voice message: %1$s", "Voice message (open Messenger to see it)"),
                MediaKind::Document => ("File: %1$s", "File (open Messenger to see it)"),
                MediaKind::Sticker => ("Sticker: %1$s", "Sticker (open Messenger to see it)"),
            };
            let mut c = unsupported("");
            match caption.as_ref().map(|c| c.text.as_str()).filter(|t| !t.is_empty()) {
                Some(t) => crate::said::mark(&mut c, with_caption, &[t]),
                None => c["body"] = json!(alone),
            }
            c
        }
        Consumer::Location { name, point, .. } => {
            // Without its point, a place is only its name (never 0,0 on the map).
            let mut c = match point {
                Some((lat, lng)) => json!({ "msgtype": "m.location", "body": "Location", "geo_uri": format!("geo:{lat},{lng}") }),
                None => json!({ "msgtype": "m.notice", "body": "Location" }),
            };
            if !name.is_empty() {
                crate::said::mark(&mut c, "Location: %1$s", &[name.as_str()]);
            }
            c
        }
        Consumer::Contact { display_name } => crate::said::notice("Contact: %1$s", &[display_name.as_str()]),
        Consumer::Poll { name, .. } => {
            let mut c = unsupported("");
            crate::said::mark(&mut c, "Poll: %1$s", &[name.as_str()]);
            c
        }
        Consumer::Reaction { .. } | Consumer::Edit { .. } | Consumer::Revoke { .. } => return None,
        Consumer::Other(_) => unsupported(UNSUPPORTED),
    })
}

impl crate::accounts::Account for Msgr {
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

/// The Facebook ID a messenger.com session is for (its `c_user` cookie), before connecting:
/// the same account twice is refused without touching the first one's encrypted state
/// (both would share one file, named after the ID).
pub fn cookie_fbid(cookies: &str) -> Option<String> {
    let header = msgr::session::cookie_header(cookies);
    msgr::session::cookie(&header, "c_user").map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
}

#[cfg(test)]
mod tests {
    #[test]
    fn older_pages_end_only_when_the_server_says_so() {
        // The server's range decides.
        assert_eq!(older_page_ends(Some(Some(false)), true, 2), (true, 0));
        assert_eq!(older_page_ends(Some(Some(true)), false, 2), (false, 0));
        // "Nothing new" for the page asked: the start, unless messages came anyway.
        assert_eq!(older_page_ends(Some(None), false, 0), (true, 0));
        assert_eq!(older_page_ends(Some(None), true, 0), (false, 0));
        // A slow or lost answer no longer marks the chat complete for good: only three empty,
        // silent pages in a row do.
        assert_eq!(older_page_ends(None, false, 0), (false, 1));
        assert_eq!(older_page_ends(None, false, 1), (false, 2));
        assert_eq!(older_page_ends(None, false, 2), (false, 3), "no answer is not an end");
        assert_eq!(older_page_ends(None, true, 2), (false, 0));
    }

    #[test]
    fn reconnection_waits_grow_and_cap() {
        let w: Vec<u64> = (1..=8).map(|f| reconnect_wait(f).as_secs()).collect();
        assert_eq!(w, [3, 10, 30, 60, 120, 300, 600, 600]);
        assert_eq!(reconnect_wait(0).as_secs(), 3);
    }

    #[test]
    fn mentions_both_ways() {
        let ann = Inbox::user_id(NET, "100");
        // Received in a non-encrypted chat: the name as written, by UTF-16 place ("é" is one
        // unit, the emoji two).
        let text = "😀 é @Ann Lee and @everyone";
        let ms = vec![
            msgr::Mention { id: 100, offset: 5, length: 8, kind: "p".into() },
            msgr::Mention { id: 556, offset: 18, length: 9, kind: "t".into() },
        ];
        assert_eq!(ls_mention_map(text, &ms), Some(json!({ "Ann Lee": ann })));
        assert_eq!(ls_mention_map(text, &[msgr::Mention { id: 1, offset: 90, length: 3, kind: "p".into() }]), None);
        // Sent in a non-encrypted chat: the places of "@Name", longer names first.
        let picks = vec![("Ann".to_string(), 100), ("Ann Lee".to_string(), 101)];
        let found = ls_mentions_in("😀 @Ann Lee, @Ann", &picks);
        assert_eq!(found, vec![
            msgr::Mention { id: 101, offset: 3, length: 8, kind: "p".into() },
            msgr::Mention { id: 100, offset: 13, length: 4, kind: "p".into() },
        ]);
        // Sent in an encrypted chat: "@<fbid>@msgr" and the JID.
        let t = e2ee_mention_text("hi @Ann Lee and @Ann", &picks);
        assert_eq!(t.text, "hi @101@msgr and @100@msgr");
        assert_eq!(t.mentioned_jids, ["101@msgr", "100@msgr"]);
        assert!(e2ee_mention_text("no one", &picks).mentioned_jids.is_empty());
        // Received in an encrypted chat: "@<fbid>", the person in the map (named when shown).
        let c = e2ee_text(&crate::msgr::e2ee_proto::MessageText { text: "hey @100@msgr".into(), mentioned_jids: vec!["100@msgr".into()] });
        assert_eq!((c["body"].as_str(), &c["com.omnichat.mentions"]), (Some("hey @100"), &json!({ "100": ann })));
        assert!(e2ee_text(&crate::msgr::e2ee_proto::MessageText::plain("x")).get("com.omnichat.mentions").is_none());
        assert_eq!(fbid_of_user(&ann), Some(100));
        assert_eq!(fbid_of_user(&Inbox::user_id("whatsapp", "100")), None);
    }

    #[test]
    fn a_chat_deleted_elsewhere_leaves_the_inbox_with_its_messages_kept() {
        let m = test_msgr();
        let me = m.me().unwrap_or_default();
        let (room, _) = m.inbox.room_for(NET, &me, "556", false, "G");
        let (kept, _) = m.inbox.room_for(NET, &me, "557", false, "H");
        let msg = msgr::Message { thread_key: 556, message_id: "m1".into(), sender_id: 2, text: Some("old".into()), timestamp_ms: 5, ..Default::default() };
        m.apply_ls_message(&room, &msg, false);
        m.thread_gone(556);
        m.thread_gone(999);
        assert!(m.inbox.event_of(&room, "m1").is_some());
        let archived = |room: &str| -> bool {
            let tags: String = m.inbox.db().query_row("SELECT tags FROM room WHERE room_id=?", [room], |r| r.get(0)).unwrap();
            tags.contains(crate::inbox::TAG_ARCHIVED)
        };
        assert!(archived(&room) && !archived(&kept));
    }

    #[test]
    fn edits_keep_media_and_skip_repeats() {
        assert_eq!(edit_kind(&json!({ "msgtype": "m.text", "body": "a" }), "a"), EditKind::Same);
        assert_eq!(edit_kind(&json!({ "msgtype": "m.text", "body": "a" }), "b"), EditKind::Text);
        assert_eq!(edit_kind(&json!({ "msgtype": "m.image", "body": "look" }), "new caption"), EditKind::Caption);
        let m = test_msgr();
        let (room, _) = m.inbox.room_for(NET, "100", "556", false, "G");
        let msg = msgr::Message { thread_key: 556, message_id: "m1".into(), sender_id: 2, text: Some("old".into()), timestamp_ms: 5, ..Default::default() };
        m.apply_ls_message(&room, &msg, false);
        m.apply_edit(&room, "m1", "new", 6);
        let c = content_of(&m, &room, "m1");
        assert_eq!(c["body"], "new");
        // The event looked up first: the database lock isn't taken twice.
        let edited = |m: &Msgr| -> i64 {
            let ev = m.inbox.event_of(&room, "m1").unwrap();
            m.inbox.db().query_row("SELECT edited_ts FROM event WHERE event_id=?", [ev], |r| r.get(0)).unwrap()
        };
        assert_eq!(edited(&m), 6);
        // The same edit again: nothing changes (not even the edit's time).
        m.apply_edit(&room, "m1", "new", 9);
        assert_eq!(edited(&m), 6);
    }

    #[test]
    fn only_the_author_edits_or_deletes() {
        use super::author_may_change as may;
        assert!(may(Some(None), "", true));
        assert!(!may(Some(None), "200", false));
        assert!(may(Some(Some("100".into())), "100", false));
        assert!(!may(Some(Some("100".into())), "200", false));
        assert!(!may(Some(Some("100".into())), "", true));
        assert!(!may(None, "100", false));
    }

    use super::*;
    use crate::msgr::e2ee_proto::MessageText;

    #[test]
    fn messenger_pictures_are_facebook_cdn() {
        assert!(is_cdn("https://scontent-zrh1-1.xx.fbcdn.net/v/t39.30808-1/x.jpg"));
        assert!(!is_cdn("https://evil.example/fbcdn.net/x.jpg"));
        assert!(!is_cdn("http://scontent.xx.fbcdn.net/x.jpg"));
    }

    #[test]
    fn contents() {
        let t = e2ee_content(&Consumer::Text(MessageText::plain("hi"))).unwrap();
        assert_eq!((t["msgtype"].as_str(), t["body"].as_str()), (Some("m.text"), Some("hi")));
        let k = MessageKey { remote_jid: "1@msgr".into(), from_me: false, id: "x".into(), participant: String::new() };
        assert!(e2ee_content(&Consumer::Reaction { key: k, text: "👍".into(), timestamp_ms: 1 }).is_none());
        assert!(logged_out("messenger.com sent the session to /login (logged out or checkpoint)"));
        assert!(!logged_out("messenger.com: connection reset"));
    }

    fn test_msgr() -> Msgr {
        struct Silent;
        impl crate::inbox::ChangeListener for Silent {
            fn on_change(&self, _: String) {}
        }
        let inbox = Arc::new(Inbox::in_memory(Arc::new(Silent)).unwrap());
        let m = Msgr::new(inbox, std::env::temp_dir(), 0);
        m.set("fbid", "100");
        m
    }

    fn content_of(m: &Msgr, room: &str, remote: &str) -> Value {
        let ev = m.inbox.event_of(room, remote).unwrap();
        let content: String = m.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&ev], |r| r.get(0)).unwrap();
        serde_json::from_str(&content).unwrap()
    }

    #[test]
    fn plain_chat_contents() {
        use msgr::ls::kind;
        let m = test_msgr();
        let room = m.inbox.room_for(NET, "100", "556", false, "G").0;
        let text = msgr::Message { message_id: "m1".into(), text: Some("yo".into()), ..Default::default() };
        assert_eq!(m.ls_content(&room, &text)["body"], "yo");
        let s = msgr::Message { message_id: "m2".into(), sticker_id: Some(3), ..Default::default() };
        assert_eq!(m.ls_content(&room, &s)["com.omnichat.unsupported"], true);
        // A photo with a caption, then a second one as a message of its own.
        let pic = |i: i64, fbid: &str| msgr::Attachment {
            thread_key: 556,
            message_id: "m3".into(),
            fbid: fbid.into(),
            kind: kind::IMAGE,
            index: i,
            width: 4,
            height: 3,
            preview_url: Some(format!("https://scontent.xx.fbcdn.net/{fbid}.jpg")),
            ..Default::default()
        };
        let photo = msgr::Message { thread_key: 556, message_id: "m3".into(), sender_id: 200, text: Some("look".into()), attachments: vec![pic(0, "a"), pic(1, "b")], ..Default::default() };
        let c = m.ls_content(&room, &photo);
        assert_eq!((c["msgtype"].as_str(), c["body"].as_str(), c["info"]["w"].as_i64(), c["info"]["mimetype"].as_str()), (Some("m.image"), Some("look"), Some(4), Some("image/jpeg")));
        let (_, source) = m.inbox.media_source(c["url"].as_str().unwrap()).unwrap();
        assert_eq!((source["type"].as_str(), source["fbid"].as_str(), source["mid"].as_str()), (Some("msgr-cdn"), Some("a"), Some("m3")));
        m.apply_ls_message(&room, &photo, false);
        assert!(m.inbox.event_of(&room, "m3").is_some() && m.inbox.event_of(&room, "m3/1").is_some());
        // Links of other servers are not taken.
        let evil = msgr::Attachment { kind: kind::FILE, playable_url: Some("https://evil.example/x".into()), ..Default::default() };
        assert!(!shows_as_media(&evil));
        // A link card.
        let card = msgr::Attachment { kind: kind::XMA, title: Some("T".into()), action_url: Some("https://example.com/a".into()), ..Default::default() };
        let l = msgr::Message { message_id: "m4".into(), attachments: vec![card], ..Default::default() };
        let c = m.ls_content(&room, &l);
        assert_eq!((c["body"].as_str(), c["com.beeper.linkpreviews"][0]["og:title"].as_str()), (Some("T\nhttps://example.com/a"), Some("T")));
        // A message shown before its attachment came: shown again with it.
        let bare = msgr::Message { thread_key: 556, message_id: "m5".into(), sender_id: 200, ..Default::default() };
        m.apply_ls_message(&room, &bare, false);
        let mut full = bare.clone();
        full.attachments = vec![msgr::Attachment {
            kind: kind::AUDIO,
            fbid: "v".into(),
            duration_ms: 3000,
            playable_url: Some("https://cdn.fbsbx.com/v.mp4".into()),
            playable_mime: Some("audio/mp4".into()),
            ..Default::default()
        }];
        m.apply_ls_message(&room, &full, false);
        let content = content_of(&m, &room, "m5");
        assert_eq!((content["msgtype"].as_str(), content["info"]["mimetype"].as_str()), (Some("m.audio"), Some("audio/mp4")));
        assert!(content.get("org.matrix.msc3245.voice").is_some());
        assert_eq!(default_file_name(MediaKind::Image, "image/jpeg"), "photo.jpg");
        assert_eq!(default_file_name(MediaKind::Voice, "audio/ogg; codecs=opus"), "audio.ogg");
        assert!(sent_already("pending-1").is_err() && sent_already("mid.$x").is_ok());
    }

    #[test]
    fn plain_chat_polls() {
        let m = test_msgr();
        let room = m.inbox.room_for(NET, "100", "556", false, "G").0;
        let admin = msgr::Message { thread_key: 556, message_id: "mp".into(), sender_id: 200, is_admin_message: true, text: Some("B created a poll".into()), ..Default::default() };
        m.apply_ls_message(&room, &admin, false);
        let mut p = msgr::Poll { poll_id: 7, thread_key: 556, message_id: Some("mp".into()), question: Some("Q?".into()), options: vec![(11, "a".into()), (12, "b".into())], ..Default::default() };
        p.votes.entry(200).or_default().insert(12);
        p.votes.entry(100).or_default().insert(11);
        m.apply_poll(&p);
        m.apply_poll(&p);
        let content = content_of(&m, &room, "mp");
        assert_eq!(content["org.matrix.msc3381.poll.start"]["answers"][1]["id"], "12");
        assert_eq!(content["com.omnichat.msgr_poll"], 7);
        let ev = m.inbox.event_of(&room, "mp").unwrap();
        // One answer each, not written again when it didn't change.
        let n: i64 = m.inbox.db().query_row("SELECT COUNT(*) FROM event WHERE type='org.matrix.msc3381.poll.response'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
        assert_eq!(m.latest_answers(&ev, crate::inbox::ME), Some(vec!["11".to_string()]));
        // A vote taken back.
        p.votes.get_mut(&200).unwrap().clear();
        m.apply_poll(&p);
        assert_eq!(m.latest_answers(&ev, &Inbox::user_id(NET, "200")), Some(vec![]));
    }

    #[test]
    fn reads_on_other_devices() {
        let m = test_msgr();
        let room = m.inbox.room_for(NET, "100", "556", true, "A").0;
        for (id, ts) in [("mid.1", 1_000), ("mid.2", 2_000), ("mid.3", 3_000)] {
            let msg = msgr::Message { thread_key: 556, message_id: id.into(), sender_id: 200, text: Some("x".into()), timestamp_ms: ts, ..Default::default() };
            m.apply_ls_message(&room, &msg, true);
        }
        let unread = |m: &Msgr| m.inbox.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(unread(&m), 3);
        // The encrypted half: our phone's read receipt for the first two.
        m.own_e2ee_receipt(&room, &["mid.1".into(), "mid.2".into()], "read", 9_000);
        assert_eq!(unread(&m), 1);
        // A delivery receipt of our own device reads nothing.
        m.own_e2ee_receipt(&room, &["mid.3".into()], "delivery", 9_000);
        assert_eq!(unread(&m), 1);
        // Lightspeed: the thread's watermark moved past the last message.
        let t = msgr::Thread { thread_key: 556, thread_type: 1, last_activity_ms: 3_000, last_read_watermark_ms: 3_000, ..Default::default() };
        m.live_thread_read(&room, &t);
        assert_eq!(unread(&m), 0);
    }

    #[test]
    fn encrypted_chats_are_reached_by_fbid() {
        struct Silent;
        impl crate::inbox::ChangeListener for Silent {
            fn on_change(&self, _: String) {}
        }
        let inbox = Arc::new(Inbox::in_memory(Arc::new(Silent)).unwrap());
        let m = Msgr::new(inbox, std::env::temp_dir(), 0);
        m.set("fbid", "100");
        m.set("thread.555", &json!({ "t": 15, "peer": "200" }).to_string());
        m.set("thread.556", &json!({ "t": 1, "peer": "300" }).to_string());
        assert!(matches!(m.target_of("555"), Ok(Target::Encrypted(c)) if c.jid == "200@msgr"));
        assert!(matches!(m.target_of("556"), Ok(Target::Thread(556))));
        assert!(matches!(m.target_of("200@msgr"), Ok(Target::Encrypted(c)) if !c.is_group));
        assert!(m.target_of("nope").is_err());
        // A message before its thread: a room of its own, merged into the thread's later.
        let chat = e2ee::chat_for("200");
        let early = m.room_of_chat(&chat);
        assert_eq!(m.inbox.portal(&early).map(|p| p.2), Some("200@msgr".to_string()));
        m.set("peer.200", "555");
        let later = m.room_of_chat(&chat);
        assert_ne!(early, later);
        assert_eq!(m.inbox.portal(&later).map(|p| p.2), Some("555".to_string()));

        // Encrypted groups: `<thread key>@g.us`; sending answers "not yet" while off.
        m.set("thread.777", &json!({ "t": 16 }).to_string());
        if !e2ee_groups() {
            assert!(matches!(m.target_of("777"), Err(EngineError::NotYet(_))));
            assert!(matches!(m.target_of("777@g.us"), Err(EngineError::NotYet(_))));
        }
        let g = e2ee::chat_for("777@g.us");
        assert!(g.is_group && g.id() == "777");
        // Before the thread is listed: a room of its own; once its room exists, that one.
        let early = m.room_of_chat(&g);
        assert_eq!(m.inbox.portal(&early).map(|p| p.2), Some("777@g.us".to_string()));
        let thread_room = m.inbox.room_for(NET, "100", "777", false, "Test Mosaik").0;
        assert_eq!(m.room_of_chat(&g), thread_room);
    }
}
