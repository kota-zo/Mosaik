//! Native sync & messaging for the signed-in Snapchat session (zero WebView at runtime).
mod chat_text;
mod contacts;
mod coverage;
mod duplex;
mod presence;
mod fidelius;
mod kraken;
#[cfg(test)]
mod lab;
mod send_ack;
mod story;
mod story_feed;
mod terms;
mod transport;
mod upload;
mod wire;

/// The parsers of what Snapchat sends, for the crate's fuzz tests.
#[cfg(test)]
pub(crate) mod fuzz {
    use super::*;
    pub(crate) fn decode_feed(b: &[u8]) -> bool {
        story::decode_feed(b).is_ok()
    }
    pub(crate) fn decode_view_history(b: &[u8]) -> bool {
        story::decode_view_history(b).is_ok()
    }
    pub(crate) fn extract_zip_media(b: &[u8]) -> bool {
        chat_text::extract_zip_media(b).is_some()
    }
    pub(crate) fn sniff_mime(b: &[u8]) -> (String, String) {
        chat_text::sniff_mime(b, "image/jpeg", "snap.jpg")
    }
    pub(crate) fn decode_envelope(b: &[u8]) -> bool {
        chat_text::decode_envelope(b).is_ok() && chat_text::decode_chat(b).is_ok()
    }
    pub(crate) fn snap_timer(b: &[u8]) -> Option<u32> {
        chat_text::snap_timer(b)
    }
    pub(crate) fn batch_version(b: &[u8]) -> Option<i64> {
        fidelius::batch_reencryption_new_version(b)
    }
    pub(crate) fn public_info(b: &[u8]) -> bool {
        contacts::public_info_response(b, &["a", "b"]).is_ok()
    }
    pub(crate) fn upload_location(b: &[u8]) -> bool {
        upload::decode_upload_location(b).is_ok()
    }
    pub(crate) fn send_ack(b: &[u8]) -> bool {
        send_ack::decode_send_ack(b, 1, "00000000-0000-0000-0000-000000000000").is_ok()
    }
    pub(crate) fn text_contents(b: &[u8]) -> bool {
        wire::decode_text_contents(b).is_ok()
    }
    pub(crate) fn chat(b: &[u8]) -> bool {
        let mut page = SyncPage::default();
        let decode = |e: &[u8], _: &[u8], _: &[u8]| chat_text::decode_envelope(e);
        wire::chat(b, &mut page, &decode).is_ok()
    }
}

/// Notices older versions showed that Snapchat's app doesn't (repaired once, see `names.rs`).
pub(crate) use chat_text::NOW_HIDDEN;

use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use crate::inbox::{Inbox, ME, NewMessage};
use fidelius::FideliusIdentity;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, task::JoinHandle};
use transport::{Access, Endpoint, Error};
use wire::{ChatBody, Method, SyncPage};

pub const NET: &str = "snapchat";
pub(crate) use upload::MediaKind;
pub(crate) use wire::{GroupChange, UpdateKind, one_to_one_id, react_kind, unreact_kind};

pub(crate) fn is_user_id(id: &str) -> bool {
    wire::raw_id(id).is_ok()
}
pub use story_feed::stories_enabled;
pub(crate) use story::{Kind as StoryKind, StorySnap};

/// Direct sending from Mosaik. On since a live send on 22 Nov 2026 was acknowledged by
/// Snapchat's servers and then shown by Snapchat Web. Set it to false to fall back to handing
/// drafts to the Snapchat app; `OMNI_SNAP_DIRECT_SEND=1` then still turns it on for a test.
const DIRECT_SEND: bool = true;

pub fn direct_send() -> bool {
    DIRECT_SEND || std::env::var_os("OMNI_SNAP_DIRECT_SEND").is_some_and(|v| v == "1")
}

pub fn is_cdn(url: &str) -> bool {
    transport::is_cdn(url)
}

#[derive(Clone, Serialize, Deserialize)]
struct Account {
    id: String,
    cookies: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Checkpoint {
    cursor: Option<Vec<u8>>,
    #[serde(default)]
    oldest: Option<(i64, String)>,
    versions: BTreeMap<String, i64>,
    #[serde(default)]
    pending: BTreeMap<String, PendingRoom>,
    /// The feed's older chats were asked for, page by page, down to the oldest. Snapchat's
    /// sync only gives the newest chats; its own client asks for the older ones
    /// (`QueryConversations`) as the list scrolls, so without this walk the chats past the
    /// first page were never listed. A checkpoint saved before it has `false`: its feed is
    /// read again from the start once (see [Checkpoint::resume]).
    #[serde(default)]
    walked: bool,
    /// Where the walk was interrupted (older pages that kept failing): not its end, it goes on
    /// from here a while later, or at the next start.
    #[serde(default)]
    stalled: Option<(i64, String)>,
}

impl Checkpoint {
    /// A saved checkpoint as the sync goes on from it: one whose feed was never walked down to
    /// its oldest chat (saved by an earlier version) starts the feed again, so the walk begins
    /// from its first page. The chats' versions stay, so their messages aren't read again.
    fn resume(mut self) -> Self {
        self.walk_again();
        if !self.walked && self.oldest.is_none() && self.cursor.is_some() {
            log::info!("snapchat feed: older chats never asked for; the feed is read again from its first page");
            self.cursor = None;
        }
        self
    }

    /// An interrupted walk goes on from where it was.
    fn walk_again(&mut self) {
        if self.oldest.is_none() {
            self.oldest = self.stalled.take();
        }
    }

    /// The walk is interrupted: the live sync goes on without it ("walked" for now, so that it
    /// doesn't start over at once), its place kept.
    fn stall(&mut self) {
        self.stalled = self.oldest.take();
        self.walked = true;
    }

    /// The chats' versions sent with the feed request: none for a first page (as at login).
    fn feed_versions(&self) -> Vec<(&str, i64)> {
        if self.cursor.is_none() {
            return Vec::new();
        }
        self.versions.iter().map(|(k, v)| (k.as_str(), *v)).collect()
    }
}

/// Where the feed goes after a page: the marker of the older page to ask for next (`None`:
/// nothing more to ask), and whether the walk down to the oldest chat is done. `asked_older`
/// is the marker the page was asked with (a `QueryConversations` page), `None` for a sync page.
///
/// A sync page asks for older chats while Snapchat says it is incomplete, and once after the
/// feed's first page (or a reset) even when it doesn't: that page holds only the newest chats.
/// An older page goes on until Snapchat says there are no more, the page is empty, or its
/// marker doesn't move back (never asked again in a loop: the walk ends there).
pub(crate) fn feed_next(asked_older: Option<&(i64, String)>, walked: bool, page: &SyncPage) -> (Option<(i64, String)>, bool) {
    let marker = page.last_conversation.clone().or_else(|| wire::oldest_entry(&page.conversations));
    match asked_older {
        Some(prev) => {
            if !page.incomplete {
                return (None, true);
            }
            match marker {
                Some(m) if m != *prev && m.0 <= prev.0 => (Some(m), walked),
                _ => {
                    log::warn!("snapchat feed: an older page without a marker further back; the walk ends there");
                    (None, true)
                }
            }
        }
        None => {
            let walked = walked && !page.reset_feed;
            if !page.incomplete && walked {
                return (None, true);
            }
            match marker {
                Some(m) => (Some(m), walked),
                // Nothing to start from: an empty feed has nothing older either.
                None => (None, walked || !page.incomplete),
            }
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct PendingRoom {
    peer: Option<String>,
    version: Option<i64>,
    /// Times in a row Snapchat failed this chat's delta: after [ROOM_TRIES] it is left until
    /// it changes again, so one chat never holds back the others.
    #[serde(default)]
    fails: u32,
}

/// The chats of a batch that its answer says nothing about: neither their delta (metadata or
/// messages) nor a failure naming them.
fn unanswered_rooms<'a>(delta: &wire::SyncPage, asked: impl Iterator<Item = &'a str>) -> Vec<String> {
    asked
        .filter(|id| {
            !delta.conversations.iter().any(|c| c.id == *id)
                && !delta.messages.iter().any(|m| m.conversation_id == *id)
                && !delta.deleted_messages.iter().any(|(c, _)| c == id)
                && !delta.failed_rooms.iter().any(|(c, _)| c == id)
        })
        .map(String::from)
        .collect()
}

/// How long an interrupted walk to the older chats waits before it goes on.
const WALK_AGAIN: Duration = Duration::from_secs(30 * 60);

/// Failed deltas in a row after which a chat is left until its next change.
const ROOM_TRIES: u32 = 6;

/// What becomes of a chat whose delta failed: tried again (with one more failure counted),
/// or, after [ROOM_TRIES], left at its version until it changes again.
fn after_failure(room: &PendingRoom) -> Option<PendingRoom> {
    let fails = room.fails.saturating_add(1);
    (fails < ROOM_TRIES).then(|| PendingRoom { fails, ..room.clone() })
}

/// How many times one message is asked to be encrypted again for our key, and how long apart:
/// a phone that can't (or a key taken over by another session) is not asked forever.
const REENCRYPT_TRIES: u32 = 3;
const REENCRYPT_AGAIN_MS: i64 = 10 * 60 * 1000;

/// Whether a message may be asked for again, from when and how often it was asked before.
pub(crate) fn reencrypt_due(asked: Option<(i64, u32)>, now_ms: i64) -> bool {
    asked.is_none_or(|(at, tries)| tries < REENCRYPT_TRIES && now_ms - at >= REENCRYPT_AGAIN_MS)
}

/// The re-encryption requests to send: per chat, the conversation version to send them at
/// (from `version`, which must be the one the sync just read: a write at an older version is
/// refused by Snapchat) and its message IDs in order, ten at most per request. Each message is
/// asked for only when due (see [reencrypt_due]), and noted as asked.
pub(crate) fn reencrypt_plan(
    pending: Vec<(String, i64)>,
    asked: &mut HashMap<(String, i64), (i64, u32)>,
    now_ms: i64,
    version: impl Fn(&str) -> i64,
) -> Vec<(String, i64, Vec<Vec<i64>>)> {
    let mut by_portal: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for (portal, msg_id) in pending {
        let key = (portal.clone(), msg_id);
        let before = asked.get(&key).copied();
        if reencrypt_due(before, now_ms) {
            asked.insert(key, (now_ms, before.map_or(1, |(_, n)| n + 1)));
            by_portal.entry(portal).or_default().push(msg_id);
        }
    }
    by_portal
        .into_iter()
        .map(|(portal, mut ids)| {
            ids.sort_unstable();
            ids.dedup();
            let v = version(&portal);
            (portal, v, ids.chunks(10).map(<[i64]>::to_vec).collect())
        })
        .collect()
}

fn registration_needed(registered_ms: i64, elsewhere: bool) -> bool {
    !elsewhere && registered_ms == 0
}

fn historical_message(created_ms: i64, registered_ms: i64) -> bool {
    created_ms > 0 && created_ms < registered_ms
}

/// A message sent well after our key was registered (half an hour, for the senders' devices to
/// learn it) that still doesn't carry it: our key is likely no longer the account's web key.
const KEY_LEARN_MS: i64 = 30 * 60 * 1000;

pub(crate) fn sent_after_key(created_at_ms: i64, registered_at_ms: i64) -> bool {
    registered_at_ms > 0 && created_at_ms > registered_at_ms + KEY_LEARN_MS
}

/// Several such messages, in at least two chats, that can't be read here: Snapchat may no longer
/// have our key, which its list of the account's devices then tells (`Snap::watch_key`). One
/// chat alone may be a person whose Snapchat doesn't encrypt for web keys.
pub(crate) fn key_maybe_gone(late: &std::collections::BTreeSet<(String, i64)>) -> bool {
    let chats: std::collections::BTreeSet<&str> = late.iter().map(|(c, _)| c.as_str()).collect();
    late.len() >= 3 && chats.len() >= 2
}

struct Run {
    account: Option<Account>,
    state: &'static str,
    epoch: u64,
    worker: Option<JoinHandle<()>>,
}

pub struct Snap {
    inbox: Arc<Inbox>,
    /// The account's slot (several Snapchat accounts: see accounts.rs).
    slot: u32,
    account_file: PathBuf,
    fidelius_file: PathBuf,
    fidelius: Mutex<Option<FideliusIdentity>>,
    last_registration_attempt: Mutex<Option<Instant>>,
    // When each re-encryption was last asked for and how many times, per (portal, message id).
    reencrypt_requested: Mutex<HashMap<(String, i64), (i64, u32)>>,
    // Messages sent after our key was registered that don't carry it (see `key_maybe_gone`).
    late_unreadable: Mutex<std::collections::BTreeSet<(String, i64)>>,
    run: Mutex<Run>,
    // One send at a time: each uses the conversation version the previous one left.
    sending: tokio::sync::Mutex<()>,
    // Snaps opened and replayed here reach Snapchat in the order they were watched: a replay
    // is never sent before the first view it follows.
    opening: tokio::sync::Mutex<()>,
    // The version each of our writes left per conversation: the next write starts from it (as
    // Snapchat Web does). Kept apart from the sync checkpoint, whose deltas must not be skipped.
    write_versions: Mutex<HashMap<String, i64>>,
    // What a save in the chat says of each message's encryption, read just before saving it (see
    // `save_encryption`): a chat saved message after message asks once per window. Never on disk.
    save_encryptions: Mutex<HashMap<(String, i64), Vec<u8>>>,
    // The friends' devices as Snapchat last gave them, and when (see `recipients`). Never on disk.
    friend_keys: Mutex<Option<(Instant, fidelius::FriendKeys)>>,
    // The friends themselves, from the same answer (see `friends`).
    friend_list: Mutex<Option<(Instant, Vec<contacts::PublicName>)>>,
    // The groups whose keys were asked for, and when (see `read_page`).
    groups_asked: Mutex<HashMap<String, Instant>>,
}

/// Whether texts and Snaps of one-to-one chats are sent encrypted for devices, as Snapchat Web
/// sends them, unless the setting `snap.encrypt_sends` says otherwise ("1" or "0"). Off until a
/// message sent this way was read on a phone: a build made with `MOSAIK_SNAP_ENCRYPT_SENDS` set
/// has it on, for that check.
const ENCRYPT_SENDS: bool = option_env!("MOSAIK_SNAP_ENCRYPT_SENDS").is_some();

/// How long the friends' devices are kept before they are asked for again: a device added since
/// can't open what is sent to the others.
const FRIEND_KEYS_KEPT: Duration = Duration::from_secs(10 * 60);

/// How long before the keys of a group whose messages can't be read are asked for again.
const GROUP_ASKED_AGAIN: Duration = Duration::from_secs(60 * 60);

/// Messages asked for at once when one is about to be saved.
const SAVE_WINDOW: u32 = 40;

fn database_error(_: rusqlite::Error) -> Error {
    Error::Protocol("Could not save the Snapchat conversation.")
}

/// What watching a received Snap here tells Snapchat, from how many times it was watched here
/// before: the first view opens it, the second is its one replay, and nothing after that.
pub(crate) fn view_update(watched_before: i64) -> Option<UpdateKind> {
    match watched_before {
        0 => Some(UpdateKind::Read),
        1 => Some(UpdateKind::Replay),
        _ => None,
    }
}

/// A sync that says a Snap is opened while it was watched once here and not replayed yet: its
/// one replay stays offered (the media is still kept here), so the replay still reaches Snapchat.
pub(crate) fn replay_still_open(watched_here: i64, synced_view_once: Option<&str>) -> bool {
    watched_here == 1 && synced_view_once == Some("opened")
}

/// A message's `com.omnichat.snap` after we saved it in the chat or unsaved it: our own mark
/// changes, the other person's stays (each one keeps a message for themselves on Snapchat, and
/// it stays in the chat while anyone keeps it).
pub(crate) fn saved_after(meta: &Value, save_me: bool) -> Value {
    let mut out = meta.as_object().cloned().unwrap_or_default();
    let other = meta["saved_other"].as_bool().unwrap_or(false);
    out.insert("saved".into(), json!(save_me || other));
    out.insert("saved_me".into(), json!(save_me));
    out.insert("saved_other".into(), json!(other));
    Value::Object(out)
}

impl Snap {
    /// The account in `slot`: its session and Fidelius key are "snapchat-session.json" and
    /// "snapchat-fidelius.json" for the first one (as before several accounts),
    /// "snapchat-session-2.json"… for slot 2. The stand-in for chats of an account no longer
    /// here (slot u32::MAX, see accounts.rs) reads and makes nothing.
    pub fn new(inbox: Arc<Inbox>, dir: PathBuf, slot: u32) -> Arc<Self> {
        let account_file = dir.join(crate::accounts::slot_file("snapchat-session", "json", slot));
        let fidelius_file = dir.join(crate::accounts::slot_file("snapchat-fidelius", "json", slot));
        let gone = slot == u32::MAX;
        let account = crate::at_rest::read_file(&account_file)
            .ok()
            .filter(|_| !gone)
            .and_then(|data| serde_json::from_slice(&data).ok());
        // Another slot without a session makes its key at login (fidelius_snapshot), not before.
        let fidelius = if account.is_some() || slot == 0 { FideliusIdentity::load_or_create(&fidelius_file).ok() } else { None };
        // The browser the account's requests name, kept with it (client_id.rs): each account
        // its own ("snap.browser" for the first, "snap#2.browser"…).
        if !gone {
            crate::client_id::account_browser(&inbox, &transport::browser_key(slot), crate::client_id::network_platform(NET));
        }
        Arc::new(Self {
            inbox,
            slot,
            account_file,
            fidelius_file,
            fidelius: Mutex::new(fidelius),
            last_registration_attempt: Mutex::new(None),
            reencrypt_requested: Mutex::new(HashMap::new()),
            late_unreadable: Mutex::new(Default::default()),
            run: Mutex::new(Run {
                account,
                epoch: 0,
                worker: None,
                // Until the first sync step answers (a login's first one reads a lot): connecting,
                // not "disconnected, trying again".
                state: "CONNECTING",
            }),
            sending: tokio::sync::Mutex::new(()),
            opening: tokio::sync::Mutex::new(()),
            write_versions: Mutex::new(HashMap::new()),
            save_encryptions: Mutex::new(HashMap::new()),
            friend_keys: Mutex::new(None),
            friend_list: Mutex::new(None),
            groups_asked: Mutex::new(HashMap::new()),
        })
    }

    fn fidelius_snapshot(&self) -> Option<FideliusIdentity> {
        let mut guard = self.fidelius.lock().unwrap();
        if guard.is_none() {
            *guard = FideliusIdentity::load_or_create(&self.fidelius_file).ok();
        }
        guard.clone()
    }

    /// Registers this installation's key, once for an account: Snapchat keeps a limited number of
    /// them, so another device of the account can lose its own (seen on 2026-12-22, 9 before and
    /// after). A key Snapchat already lists is not registered again, whether "Use Snapchat here"
    /// asked for it or the answer to a first try was lost.
    async fn ensure_fidelius(&self, http: &wreq::Client, access: &Access) {
        let Some(id) = self.fidelius_snapshot() else { return };
        if !registration_needed(id.registered_at_ms, self.key_elsewhere()) {
            return;
        }
        let now = crate::inbox::now_ms();
        // A refusal or ambiguous timeout is not permission to retry every poll.
        {
            let mut last = self.last_registration_attempt.lock().unwrap();
            if last.is_some_and(|t| t.elapsed() < Duration::from_secs(15 * 60)) {
                return;
            }
            *last = Some(Instant::now());
        }
        if let Err(e) = self.read_friend_keys(http, access).await {
            log::warn!("snapchat fidelius: key not registered yet, the account's devices could not be read: {e}");
            return;
        }
        if self.listed(access, &id) == Some(true) {
            log::info!("snapchat fidelius: our key is already among the account's devices");
            self.registered(id, now);
            return;
        }
        let Ok(req) = id.init_web_key_request() else { return };
        match transport::rpc(http, access, Endpoint::InitializeWebKey, req).await {
            Ok(r) => {
                log::info!("snapchat fidelius: InitializeWebKey answered {} B", r.len());
                self.registered(id, now);
                // The list read above is from before.
                *self.friend_keys.lock().unwrap() = None;
                log::info!("snapchat: registered native Rust Fidelius web key");
            }
            Err(e) => {
                log::warn!("snapchat: InitializeWebKey failed: {e}");
            }
        }
    }

    fn registered(&self, mut id: FideliusIdentity, now: i64) {
        id.registered_at_ms = now;
        if let Err(e) = id.save(&self.fidelius_file) {
            log::warn!("snapchat fidelius: the key's registration could not be noted ({:?})", e.kind());
        }
        *self.fidelius.lock().unwrap() = Some(id);
    }

    /// Where an account's key waits while the account is logged out here (see `logout`).
    fn kept_key_file(&self, account: &str) -> PathBuf {
        use sha2::Digest;
        let name: String = sha2::Sha256::digest(account.as_bytes())[..8].iter().map(|b| format!("{b:02x}")).collect();
        self.fidelius_file.with_file_name(format!("snapchat-fidelius-kept-{name}.json"))
    }

    /// Takes back the key this installation had for the account, instead of registering another.
    fn take_kept_key(&self, account: &str) {
        let kept = self.kept_key_file(account);
        if !kept.exists() || self.fidelius.lock().unwrap().as_ref().is_some_and(|id| id.registered_at_ms > 0) {
            return;
        }
        if std::fs::rename(&kept, &self.fidelius_file).is_ok() {
            *self.fidelius.lock().unwrap() = FideliusIdentity::load_or_create(&self.fidelius_file).ok();
        }
    }

    /// Requests re-encryption (`BatchUpdateContentMessages`, matching Snapchat Web) for messages
    /// encrypted before our key was registered. Groups up to 10 messages per conversation per RPC
    /// so the user's phone or sender adds an `OverrideEncryptorInfo` entry for our 5-byte
    /// uncompressed key ID.
    async fn request_reencrypt(&self, http: &wreq::Client, access: &Access, pending: Vec<(String, i64, i64)>, fresh: &BTreeMap<String, i64>) {
        let Some(id) = self.fidelius_snapshot() else { return };
        if id.registered_at_ms <= 0 || pending.is_empty() || self.key_elsewhere() {
            return;
        }
        // Never ask a phone to rewrite recent text that was sent after registration.
        let pending = pending.into_iter().filter_map(|(chat, msg, at)| {
            historical_message(at, id.registered_at_ms).then_some((chat, msg))
        }).collect();
        let key_id = *id.primary_key_id();
        let now = crate::inbox::now_ms();
        let plan = {
            let mut asked = self.reencrypt_requested.lock().unwrap();
            reencrypt_plan(pending, &mut asked, now, |portal| {
                self.version_of(&access.me, portal).max(fresh.get(portal).copied().unwrap_or(0))
            })
        };
        for (portal, mut version, chunks) in plan {
            for chunk in chunks {
                if self.key_elsewhere() || self.paused() { return; }
                if let Ok(body) = fidelius::batch_reencryption_init_request(&key_id, &portal, version, &chunk) {
                    match transport::rpc(http, access, Endpoint::BatchUpdateMessages, body).await {
                        Ok(r) => {
                            let back = fidelius::batch_reencryption_new_version(&r);
                            // The version sent and the one back (numbers only), to tell from
                            // the log whether Snapchat took the request at the version sent.
                            log::info!(
                                "snapchat fidelius: batch re-encryption asked for {} messages at version {version} ({} B back, version back {})",
                                chunk.len(),
                                r.len(),
                                back.map_or_else(|| "none".to_string(), |v| v.to_string()),
                            );
                            if let Some(new_ver) = back {
                                version = new_ver;
                                self.write_versions.lock().unwrap().insert(portal.clone(), new_ver);
                            }
                        }
                        Err(e) => {
                            log::warn!("snapchat fidelius: batch re-encryption request refused: {e}");
                            if matches!(e, Error::Limited(_)) {
                                return;
                            }
                            break;
                        }
                    }
                }
            }
        }
    }

    fn elsewhere_setting(&self) -> String {
        crate::accounts::slot_key("snap", self.slot, "key_elsewhere")
    }

    /// Whether Snapchat no longer has this session's key (see `watch_key`): messages aren't asked
    /// for again, nor the key registered again, until "Use Snapchat here".
    pub fn key_elsewhere(&self) -> bool {
        self.inbox.setting(&self.elsewhere_setting()).is_some_and(|v| v == "1")
    }

    fn terms_setting(&self) -> String {
        crate::accounts::slot_key("snap", self.slot, "terms")
    }

    /// The terms of service this account still has to accept, or None.
    fn terms_due(&self) -> Option<terms::Terms> {
        self.inbox.setting(&self.terms_setting()).and_then(|s| serde_json::from_str(&s).ok())
    }

    /// Whether Snapchat has new terms of service that this account hasn't accepted.
    pub fn terms_wanted(&self) -> bool {
        self.terms_due().is_some()
    }

    fn note_terms(&self, due: Option<&terms::Terms>) {
        let now = due.and_then(|t| serde_json::to_string(t).ok()).unwrap_or_default();
        if self.inbox.setting(&self.terms_setting()).unwrap_or_default() != now {
            self.inbox.set_setting(&self.terms_setting(), &now);
            self.inbox.emit("accounts", "", "", NET, None);
        }
    }

    /// Compares the terms in force with those the account accepted, as Snapchat Web does when it
    /// opens. An answer that can't be had or read changes nothing, and never holds the sync back.
    async fn check_terms(&self, http: &wreq::Client, access: &Access) {
        let read = async {
            let raw = transport::rpc(http, access, Endpoint::Settings, terms::config_request()).await?;
            let Some(now) = terms::in_force(&raw).map_err(Error::Protocol)? else { return Ok(None) };
            let raw = transport::rpc(http, access, Endpoint::CoreData, terms::core_data_request()).await?;
            Ok::<_, Error>(terms::accepted(&raw).map_err(Error::Protocol)?.map(|v| (now, v)))
        };
        match read.await {
            Ok(Some((now, accepted))) => self.note_terms((accepted < now.version).then_some(&now)),
            Ok(None) => (),
            Err(e) => log::info!("snapchat terms: not checked ({e})"),
        }
    }

    /// The terms to accept, as `{version, text, link}` with Snapchat's own words in `language`
    /// (else in English); `{}` when there is nothing to accept.
    pub async fn terms(&self, language: &str) -> Result<serde_json::Value, String> {
        let Some(due) = self.terms_due() else { return Ok(serde_json::json!({})) };
        let http = self.http().map_err(|e| e.to_string())?;
        for url in terms::addresses(&due.text, language) {
            if let Ok(page) = transport::fetch_cdn(&http, &url).await
                && let Some((text, link)) = terms::plain(&page) {
                    let link = if link.is_empty() { "https://www.snap.com/terms".into() } else { link };
                    return Ok(serde_json::json!({ "version": due.version, "text": text, "link": link }));
                }
        }
        Err("Couldn't load Snapchat's terms. Try again.".into())
    }

    /// The user accepts the terms they were shown: that version only.
    pub async fn accept_terms(&self, version: i64) -> Result<(), String> {
        let due = self.terms_due().filter(|t| t.version == version).ok_or("These terms have changed. Open them again.")?;
        let body = terms::accept_request(due.version).ok_or("These terms have changed. Open them again.")?;
        let account = self.run.lock().unwrap().account.clone().ok_or("this account isn't logged in")?;
        let http = self.http().map_err(|e| e.to_string())?;
        let access = self.authorize(&http, &account.cookies).await.map_err(|e| e.to_string())?;
        transport::rpc(&http, &access, Endpoint::AcceptTerms, body).await.map_err(|e| e.to_string())?;
        self.note_terms(None);
        Ok(())
    }

    /// Notes the messages that can't be read here although sent well after our key was
    /// registered. Enough of them, and the account's own devices are read: only when our key
    /// isn't there any more does the account say so.
    async fn watch_key(&self, http: &wreq::Client, access: &Access, unreadable: &[(String, i64, i64)]) {
        let Some(id) = self.fidelius_snapshot() else { return };
        if unreadable.is_empty() || self.key_elsewhere() {
            return;
        }
        let doubt = {
            let mut late = self.late_unreadable.lock().unwrap();
            for (chat, msg, at) in unreadable {
                if sent_after_key(*at, id.registered_at_ms) {
                    late.insert((chat.clone(), *msg));
                }
            }
            key_maybe_gone(&late)
        };
        if !doubt {
            return;
        }
        // Whatever the answer, as many new messages are needed before it is asked for again.
        self.late_unreadable.lock().unwrap().clear();
        let listed = self.key_listed(http, access, &id).await;
        log::warn!("snapchat fidelius: new messages don't carry our key; among the account's devices: {listed:?}");
        if listed == Some(false) {
            self.inbox.set_setting(&self.elsewhere_setting(), "1");
            self.inbox.emit("accounts", "", "", NET, None);
        }
    }

    /// Whether Snapchat still lists our key, read now. `None`: it couldn't be told.
    async fn key_listed(&self, http: &wreq::Client, access: &Access, id: &FideliusIdentity) -> Option<bool> {
        self.read_friend_keys(http, access).await.ok()?;
        self.listed(access, id)
    }

    /// The same, from the friends' keys last read.
    fn listed(&self, access: &Access, id: &FideliusIdentity) -> Option<bool> {
        let me = wire::raw_id(&access.me).ok()?;
        fidelius::has_key(&self.friend_keys.lock().unwrap().as_ref()?.1, &me, id)
    }

    /// Versions before this one took unreadable messages alone for a lost key: an account that
    /// says so is checked at each start, and goes on as usual when its key is still there.
    async fn recheck_key(&self, http: &wreq::Client, access: &Access) {
        if !self.key_elsewhere() {
            return;
        }
        let Some(id) = self.fidelius_snapshot() else { return };
        if self.key_listed(http, access, &id).await == Some(true) {
            log::info!("snapchat fidelius: our key is still among the account's devices");
            self.inbox.set_setting(&self.elsewhere_setting(), "");
            self.inbox.emit("accounts", "", "", NET, None);
        }
    }

    async fn read_friend_keys(&self, http: &wreq::Client, access: &Access) -> Result<(), Error> {
        let body = fidelius::friend_keys_request().map_err(Error::Protocol)?;
        let raw = transport::rpc(http, access, Endpoint::Friends, body).await?;
        let keys = fidelius::friend_keys(&raw).map_err(Error::Protocol)?;
        *self.friend_keys.lock().unwrap() = Some((Instant::now(), keys));
        let mut friends = contacts::friends(&raw).map_err(Error::Protocol)?;
        friends.retain(|f| f.id != access.me);
        *self.friend_list.lock().unwrap() = Some((Instant::now(), friends));
        Ok(())
    }

    /// "Use Snapchat here": the key is registered again at the next sync unless Snapchat still
    /// lists it, and messages are asked for again from the start.
    pub fn use_here(&self) {
        self.inbox.set_setting(&self.elsewhere_setting(), "");
        *self.last_registration_attempt.lock().unwrap() = None;
        self.late_unreadable.lock().unwrap().clear();
        self.reencrypt_requested.lock().unwrap().clear();
        let mut guard = self.fidelius.lock().unwrap();
        if let Some(id) = guard.as_mut() {
            id.registered_at_ms = 0;
            let _ = id.save(&self.fidelius_file);
        }
        drop(guard);
        self.inbox.emit("accounts", "", "", NET, None);
    }

    /// Re-fetches message windows for any Snapchat rooms that still hold stored `"encrypted"`
    /// placeholders so messages decryptable with our Fidelius key restore automatically on startup
    /// (and older messages missing our key get queued for batch re-encryption).
    async fn recover_encrypted_rooms(&self, http: &wreq::Client, access: &Access) {
        let targets: Vec<(String, i64)> = {
            let db = self.inbox.db();
            let Ok(mut stmt) = db.prepare(
                "SELECT r.portal_id, MAX(CAST(e.remote_id AS INTEGER))
                 FROM event e
                 JOIN room r ON r.room_id = e.room_id
                 WHERE r.network = ?1 AND r.login_id = ?2
                   AND e.state_key IS NULL AND e.redacted = 0
                   AND json_extract(e.content, '$.\"com.omnichat.snap\".kind') = 'encrypted'
                 GROUP BY r.portal_id
                 ORDER BY MAX(e.ts) DESC
                 LIMIT 24",
            ) else {
                return;
            };
            stmt.query_map(params![NET, &access.me], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
                .ok()
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        };
        if targets.is_empty() {
            return;
        }
        let count_encrypted = || -> i64 {
            self.inbox
                .db()
                .query_row(
                    "SELECT COUNT(*) FROM event e JOIN room r ON r.room_id = e.room_id
                     WHERE r.network = ?1 AND r.login_id = ?2 AND e.state_key IS NULL AND e.redacted = 0
                       AND json_extract(e.content, '$.\"com.omnichat.snap\".kind') = 'encrypted'",
                    params![NET, &access.me],
                    |r| r.get(0),
                )
                .unwrap_or(0)
        };
        let before = count_encrypted();
        log::info!(
            "snapchat fidelius: recovering {before} stored encrypted message(s) across {} room(s)",
            targets.len()
        );
        let mut unreadable = Vec::new();
        for (portal, max_enc_id) in targets {
            let start_id = max_enc_id.saturating_add(10).max(60);
            let Ok(body) = wire::query_window_request(&portal, start_id, 60) else { continue };
            let raw = match transport::rpc(http, access, Endpoint::QueryMessageWindow, body).await {
                Ok(raw) => raw,
                // Told to slow down (or no network): the others too, at the next start.
                Err(e @ (Error::Limited(_) | Error::Offline | Error::Auth)) => {
                    log::warn!("snapchat fidelius: recovery stopped: {e}");
                    break;
                }
                Err(_) => continue,
            };
            let Ok(page) = self.read_page(http, access, Method::QueryMessageWindow, &raw).await else {
                continue;
            };
            for m in &page.messages {
                if matches!(m.body, ChatBody::DeviceEncrypted) {
                    unreadable.push((m.conversation_id.clone(), m.id, m.created_at_ms));
                }
            }
            let _ = self.apply(&access.me, page, false);
        }
        let after = count_encrypted();
        log::info!(
            "snapchat fidelius: recovery finished ({} restored, {} still waiting for phone re-encryption)",
            before.saturating_sub(after),
            after,
        );
        fidelius::log_misses("stored");
        self.watch_key(http, access, &unreadable).await;
        if !unreadable.is_empty() {
            self.request_reencrypt(http, access, unreadable, &BTreeMap::new()).await;
        }
    }

    /// The messages of an answer, read with this device's keys. Group chats' keys come first: those
    /// the answer brings, then, for a group with messages they don't open, its own asked for.
    async fn read_page(&self, http: &wreq::Client, access: &Access, method: Method, raw: &[u8]) -> wire::WireResult<SyncPage> {
        self.learn_groups(access, method, raw);
        let me = wire::raw_id(&access.me)?;
        let read = || {
            let device = self.fidelius_snapshot();
            wire::decode_response_full_dest(method, raw, |envelope, destination, sender| {
                chat_text::decode_envelope_with_fidelius(envelope, destination, sender, &me, device.as_ref())
            })
        };
        let page = read()?;
        let closed: BTreeSet<&str> =
            page.messages.iter().filter(|m| matches!(m.body, ChatBody::GroupEncrypted)).map(|m| m.conversation_id.as_str()).collect();
        let mut learned = false;
        for group in closed {
            {
                let mut asked = self.groups_asked.lock().unwrap();
                if asked.get(group).is_some_and(|at| at.elapsed() < GROUP_ASKED_AGAIN) {
                    continue;
                }
                asked.insert(group.to_owned(), Instant::now());
            }
            // From the start of the chat: its metadata then comes whole, epochs included.
            let Ok(body) = wire::delta_request(&access.me, group, None, 0) else { continue };
            match transport::rpc(http, access, Endpoint::Delta, body).await {
                Ok(raw) => learned |= self.learn_groups(access, Method::DeltaSync, &raw),
                Err(e) => log::warn!("snapchat: a group's keys could not be read: {e}"),
            }
        }
        if learned { read() } else { Ok(page) }
    }

    /// Keeps the group chats' keys an answer brings, with this device's own. Whether any is new.
    fn learn_groups(&self, access: &Access, method: Method, raw: &[u8]) -> bool {
        let found = wire::group_epochs(method, raw);
        let (false, Some(device), Ok(me)) = (found.is_empty(), self.fidelius_snapshot(), wire::raw_id(&access.me)) else { return false };
        let new = {
            let mut groups = device.groups.lock().unwrap();
            let before = groups.clone();
            for (group, metadata) in found {
                groups.learn(&device, &me, group, metadata);
            }
            before != *groups
        };
        if new && let Err(e) = device.save(&self.fidelius_file) {
            log::warn!("snapchat: the groups' keys could not be saved ({:?})", e.kind());
        }
        new
    }

    /// The browser web.snapchat.com runs in for this account (its own, kept in its settings).
    /// The stand-in for accounts no longer here keeps none.
    pub(crate) fn browser(&self) -> crate::client_id::Browser {
        let platform = crate::client_id::network_platform(NET);
        if self.slot == u32::MAX {
            return crate::client_id::Browser::current(platform);
        }
        crate::client_id::account_browser(&self.inbox, &transport::browser_key(self.slot), platform)
    }

    // Pausing stops the polling worker. Direct requests (for instance from a
    // notification or an already open conversation) must respect the switch too.
    fn paused(&self) -> bool {
        self.inbox.setting("paused")
            .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
            .is_some_and(|nets| nets.iter().any(|n| n == NET))
    }

    /// An HTTP client naming this account's browser.
    fn http(&self) -> Result<wreq::Client, Error> {
        if self.paused() {
            return Err(Error::Protocol("Snapchat is paused."));
        }
        transport::kept_client(&transport::browser_key(self.slot), self.browser())
    }

    /// The account's bearer from its session cookies, its requests naming its browser.
    async fn authorize(&self, http: &wreq::Client, cookies: &str) -> Result<Access, Error> {
        transport::authorize(http, cookies, self.browser()).await
    }

    pub fn account(&self) -> Option<(String, &'static str)> {
        let run = self.run.lock().unwrap();
        run.account.as_ref().map(|a| (a.id.clone(), run.state))
    }

    /// The account's username (learned from its public profile at the first sync), or "".
    pub fn my_name(&self, id: &str) -> String {
        self.inbox.setting(&format!("snap.username.{id}")).unwrap_or_default()
    }

    // File in the app's private directory, outside the inbox DB and its chat exports.
    fn save_account(&self, account: &Account) -> Result<(), Error> {
        // Sealed with the device's data key, if any (at_rest.rs).
        let save = || -> std::io::Result<()> { crate::at_rest::write_file(&self.account_file, &serde_json::to_vec(account)?) };
        save().map_err(|_| Error::Protocol("Could not save the Snapchat session."))
    }

    pub async fn check_login(&self, raw: &str) -> Result<Verified, String> {
        let cookies = transport::account_cookies(raw).map_err(|e| e.to_string())?;
        // Checking an explicit login does not start a paused account.
        let http = transport::kept_client(&transport::browser_key(self.slot), self.browser()).map_err(|e| e.to_string())?;
        let access = self.authorize(&http, &cookies).await.map_err(|e| e.to_string())?;
        let first = feed(&http, &access, &Checkpoint::default())
            .await
            .map_err(|e| e.to_string())?;
        if first.sync_token.as_ref().is_none_or(Vec::is_empty) {
            return Err("Missing Snapchat sync cursor.".into());
        }
        Ok(Verified {
            account: Account {
                id: access.me.clone(),
                cookies,
            },
            http,
            access,
            first,
        })
    }

    pub fn login(self: &Arc<Self>, verified: Verified, rt: &Handle, paused: bool) -> Result<String, String> {
        let mut run = self.run.lock().unwrap();
        self.save_account(&verified.account).map_err(|e| e.to_string())?;
        stop_worker(&mut run);
        let id = verified.account.id.clone();
        self.take_kept_key(&id);
        run.account = Some(verified.account.clone());
        if !paused {
            self.spawn(&mut run, rt, Some(verified));
        }
        Ok(id)
    }

    pub fn connect(self: &Arc<Self>, rt: &Handle) {
        let mut run = self.run.lock().unwrap();
        if run.account.is_some() && !run.worker.as_ref().is_some_and(|w| !w.is_finished()) {
            self.spawn(&mut run, rt, None);
        }
    }

    fn spawn(self: &Arc<Self>, run: &mut Run, rt: &Handle, verified: Option<Verified>) {
        run.epoch = run.epoch.wrapping_add(1);
        let (snap, epoch, account) = (self.clone(), run.epoch, run.account.clone().unwrap());
        run.state = "CONNECTING";
        run.worker = Some(rt.spawn(async move { snap.poll(account, epoch, verified).await }));
    }

    pub fn disconnect(&self) {
        stop_worker(&mut self.run.lock().unwrap());
    }

    /// Reads the login files again (they were just written: a paired phone's copy). Returns
    /// the account's ID.
    pub fn reload(&self) -> Result<String, String> {
        let account: Account = crate::at_rest::read_file(&self.account_file)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .ok_or("no Snapchat session")?;
        let fidelius = FideliusIdentity::load_or_create(&self.fidelius_file).map_err(|e| e.to_string())?;
        *self.fidelius.lock().unwrap() = Some(fidelius);
        // The phone's key now: what was noted about the one before doesn't hold any more.
        *self.last_registration_attempt.lock().unwrap() = None;
        self.late_unreadable.lock().unwrap().clear();
        self.reencrypt_requested.lock().unwrap().clear();
        let mut run = self.run.lock().unwrap();
        stop_worker(&mut run);
        let id = account.id.clone();
        run.account = Some(account);
        Ok(id)
    }

    pub fn logout(&self, id: &str) -> Result<(), String> {
        let mut run = self.run.lock().unwrap();
        if run.account.as_ref().is_some_and(|a| a.id != id && !id.is_empty()) {
            return Err("This Snapchat account is no longer connected.".into());
        }
        match std::fs::remove_file(&self.account_file) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err("Could not remove the Snapchat session.".into()),
        }
        crate::accounts::remove_file_and_kept(&self.account_file);
        // The key is kept for the account's next login here: a new one each time could take another
        // device's place. Nothing it could read stays: neither messages nor the groups' keys.
        if let (Some(a), Some(key)) = (&run.account, self.fidelius.lock().unwrap().as_ref().filter(|k| k.registered_at_ms > 0)) {
            *key.groups.lock().unwrap() = Default::default();
            if let Err(e) = key.save(&self.kept_key_file(&a.id)) {
                log::warn!("snapchat fidelius: the key could not be kept ({:?})", e.kind());
            }
        }
        crate::accounts::remove_file_and_kept(&self.fidelius_file);
        // What this account kept here: its name, its sync places, its browser.
        if let Some(me) = run.account.as_ref().map(|a| a.id.clone()) {
            for k in [format!("snap.username.{me}"), format!("snap.sync.{me}")] {
                let _ = self.inbox.db().execute("DELETE FROM setting WHERE key = ?1", [k]);
            }
        }
        crate::accounts::forget_settings(&self.inbox, "snap", self.slot, &["browser", "key_elsewhere", "terms"], &[]);
        *self.fidelius.lock().unwrap() = None;
        self.save_encryptions.lock().unwrap().clear();
        *self.friend_keys.lock().unwrap() = None;
        *self.friend_list.lock().unwrap() = None;
        self.reencrypt_requested.lock().unwrap().clear();
        *self.last_registration_attempt.lock().unwrap() = None;
        self.late_unreadable.lock().unwrap().clear();
        stop_worker(&mut run);
        run.account = None;
        Ok(())
    }

    pub async fn fetch_cdn(&self, url: &str) -> Result<Vec<u8>, String> {
        let http = self.http().map_err(|e| e.to_string())?;
        transport::fetch_cdn(&http, url).await.map_err(|e| e.to_string())
    }

    /// Downloads and AES-256-CBC decrypts a Snapchat Bolt media object (Snap, external media, or
    /// voice note), resolves its regional CDN bucket from `network_mapping.bin`, extracts `media~`
    /// from STORED ZIP overlays when present, and returns `(bytes, mime, filename)`.
    pub async fn download_bolt(&self, source: &Value) -> Result<(Vec<u8>, String, String), String> {
        if self.paused() { return Err("Snapchat is paused.".into()); }
        Self::bolt(source, self.browser()).await
    }

    /// `download_bolt` without a session (Bolt media need none), fetched as `browser`.
    pub(crate) async fn bolt(source: &Value, browser: crate::client_id::Browser) -> Result<(Vec<u8>, String, String), String> {
        let cid = source["snap_bolt"].as_str().unwrap_or_default();
        if cid.is_empty() {
            return Err("Missing Snapchat media reference.".into());
        }
        let loc = source["loc"].as_u64().unwrap_or(92);
        let started = std::time::Instant::now();
        let http = transport::kept_client(&format!("bolt/{}", browser.encode()), browser).map_err(|e| e.to_string())?;
        let enc = if cid.starts_with("https://") {
            transport::fetch_bolt(&http, cid).await.map_err(|e| e.to_string())?
        } else {
            let bucket = transport::bolt_bucket(&http, loc).await;
            let primary = format!("https://bolt-gcdn.sc-cdn.net/{bucket}/{cid}?uc=4");
            match transport::fetch_bolt(&http, &primary).await {
                Ok(b) => b,
                // The same file, as large, at the other addresses.
                Err(e @ Error::TooLarge) => return Err(e.to_string()),
                Err(_) => {
                    let fallback = format!("https://cf-st.sc-cdn.net/{bucket}/{cid}");
                    match transport::fetch_bolt(&http, &fallback).await {
                        Ok(b) => b,
                        Err(_) => {
                            // Try EU `bg` and US `d` as last resort for legacy stored rows without `loc`.
                            let alt_bucket = if bucket == "bg" { "d" } else { "bg" };
                            let alt = format!("https://bolt-gcdn.sc-cdn.net/{alt_bucket}/{cid}?uc=4");
                            transport::fetch_bolt(&http, &alt).await.map_err(|e| e.to_string())?
                        }
                    }
                }
            }
        };
        let fetch_ms = started.elapsed().as_millis();
        let decrypting = std::time::Instant::now();
        let key_b64 = source["key"].as_str().unwrap_or_default();
        let iv_b64 = source["iv"].as_str().unwrap_or_default();
        let plain = if key_b64.is_empty() || iv_b64.is_empty() {
            enc
        } else {
            let key = B64.decode(key_b64).map_err(|_| "Invalid Snapchat media key.".to_string())?;
            let iv = B64.decode(iv_b64).map_err(|_| "Invalid Snapchat media IV.".to_string())?;
            let plain = chat_text::decrypt_bolt_media(&enc, &key, &iv).map_err(str::to_string)?;
            drop(enc);
            plain
        };
        let media = chat_text::extract_zip_media(&plain).unwrap_or(plain);
        let fb_mime = source["mime"].as_str().unwrap_or("application/octet-stream");
        let fb_name = source["name"].as_str().unwrap_or("snap.bin");
        let (mime, name) = chat_text::sniff_mime(&media, fb_mime, fb_name);
        // Where a Snap's download goes (sizes only).
        log::info!("snap media: fetch {fetch_ms} ms ({} KB), decrypt {} ms", media.len() / 1024, decrypting.elapsed().as_millis());
        Ok((media, mime, name))
    }

    fn version_of(&self, account_id: &str, portal: &str) -> i64 {
        let written = self.write_versions.lock().unwrap().get(portal).copied().unwrap_or(0);
        written.max(self.synced_version(account_id, portal))
    }

    fn note_version(&self, portal: &str, version: Option<i64>) {
        if let Some(v) = version.filter(|v| *v > 0) {
            let mut map = self.write_versions.lock().unwrap();
            let e = map.entry(portal.to_owned()).or_insert(0);
            *e = (*e).max(v);
        }
    }

    fn synced_version(&self, account_id: &str, portal: &str) -> i64 {
        self.inbox
            .setting(&format!("snap.sync.{account_id}"))
            .and_then(|s| serde_json::from_str::<Checkpoint>(&s).ok())
            .and_then(|c| c.versions.get(portal).copied())
            .unwrap_or(0)
    }

    /// The connected account; just woken up (a scheduled message, a notification's reply),
    /// it may still be connecting, so it is waited for a little.
    async fn account_ready(&self) -> Option<Account> {
        for _ in 0..40 {
            if let Some(a) = self.run.lock().unwrap().account.clone() {
                return Some(a);
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        None
    }

    fn encrypts_sends(&self) -> bool {
        self.inbox.setting("snap.encrypt_sends").map_or(ENCRYPT_SENDS, |v| v == "1")
    }

    /// The same for groups, on its own and off unless `snap.encrypt_group_sends` is "1": no group
    /// message encrypted this way was seen, so nothing shows yet that phones would read ours.
    fn encrypts_group_sends(&self) -> bool {
        self.inbox.setting("snap.encrypt_group_sends").is_some_and(|v| v == "1")
    }

    /// What a message to this chat is encrypted for: both people's devices, or a group's current
    /// epoch. `None`: it is sent in clear, which every device opens: someone who isn't a friend
    /// (as Snapchat Web), a group without an epoch of its own, or keys that can't be had or used.
    async fn recipients(&self, http: &wreq::Client, access: &Access, portal: &str) -> Option<Box<dyn fidelius::Seal>> {
        let peer = one_to_one_peer(&self.inbox, &access.me, portal);
        if !(if peer.is_some() { self.encrypts_sends() } else { self.encrypts_group_sends() }) {
            return None;
        }
        let from = self.fidelius_snapshot()?;
        let me = wire::raw_id(&access.me).ok()?;
        let group = match peer {
            Some(_) => None,
            None => Some(kraken::ToGroup::new(from.clone(), me, wire::raw_id(portal).ok()?)?),
        };
        let kept = |keys: &Option<(Instant, fidelius::FriendKeys)>| keys.as_ref().is_some_and(|(at, _)| at.elapsed() < FRIEND_KEYS_KEPT);
        let stale = !kept(&self.friend_keys.lock().unwrap());
        if stale && let Err(e) = self.read_friend_keys(http, access).await {
            log::warn!("snapchat fidelius: sent in clear, the friends' keys could not be read: {e}");
            return None;
        }
        let keys = self.friend_keys.lock().unwrap();
        let keys = &keys.as_ref()?.1;
        let made = match (peer, group) {
            (Some(peer), _) => fidelius::Recipients::new(from, me, peer, keys).map(|r| Box::new(r) as Box<dyn fidelius::Seal>),
            // Signed with our key: the others must be able to find it.
            (_, Some(group)) if fidelius::has_key(keys, &me, &from) == Some(true) => Ok(Box::new(group) as _),
            _ => Err("this device's key isn't the one Snapchat has"),
        };
        made.inspect_err(|why| log::info!("snapchat fidelius: sent in clear: {why}")).ok()
    }

    /// Sends one text to a conversation (`portal`, its UUID) and returns Snapchat's message ID.
    /// Succeeds only on an acknowledgement for this request and this conversation; never
    /// tried again by itself, since a lost answer may hide a message Snapchat took.
    pub async fn send_text(&self, portal: &str, text: &str, reply_to: Option<i64>) -> Result<String, String> {
        if !direct_send() {
            return Err("Sending Snapchat messages is unavailable.".into());
        }
        let account = self.account_ready().await.ok_or("Snapchat is not connected.")?;
        let _one = self.sending.lock().await;
        let http = self.http().map_err(|e| e.to_string())?;
        let access = self.authorize(&http, &account.cookies).await.map_err(|e| e.to_string())?;
        if access.me != account.id {
            return Err(Error::Auth.to_string());
        }
        let recipients = self.recipients(&http, &access, portal).await;
        let version = self.version_of(&account.id, portal);
        let mut random = [0u8; 24];
        getrandom::getrandom(&mut random).map_err(|_| "No randomness for the Snapchat request.")?;
        let resolution = u64::from_le_bytes(random[..8].try_into().unwrap()).max(1);
        let attempt: [u8; 16] = random[8..].try_into().unwrap();
        let body = send_ack::text_request(&access.me, portal, version, text, resolution, attempt, reply_to, recipients.as_deref())?;
        let raw = transport::rpc(&http, &access, Endpoint::Send, body).await.map_err(|e| e.to_string())?;
        let (id, new_ver) = send_ack::decode_send_ack_version(&raw, resolution, portal)?;
        self.note_version(portal, new_ver);
        Ok(id.to_string())
    }

    /// Uploads media to Snapchat Bolt CDN (AES-256-CBC) and sends a Snap (photo/video with timer
    /// or unlimited), Chat photo/video (`EXTERNAL_MEDIA`), or Voice Note (`NOTE`).
    pub async fn send_media_kind(&self, portal: &str, data: &[u8], kind: MediaKind) -> Result<String, String> {
        if !direct_send() {
            return Err("Sending Snapchat media is unavailable.".into());
        }
        if data.len() > transport::MAX_MEDIA {
            return Err("This file is too big for Snapchat.".into());
        }
        let account = self.account_ready().await.ok_or("Snapchat is not connected.")?;
        let _one = self.sending.lock().await;
        let http = self.http().map_err(|e| e.to_string())?;
        let access = self.authorize(&http, &account.cookies).await.map_err(|e| e.to_string())?;
        if access.me != account.id {
            return Err(Error::Auth.to_string());
        }
        let recipients = match kind {
            MediaKind::Snap { .. } => self.recipients(&http, &access, portal).await,
            _ => None,
        };
        let (encrypted, key, iv) = upload::encrypt_bolt_media(data).map_err(str::to_string)?;
        let loc_req = upload::get_upload_locations_request().map_err(str::to_string)?;
        let loc_raw = transport::rpc(&http, &access, Endpoint::GetUploadLocations, loc_req)
            .await
            .map_err(|e| e.to_string())?;
        let (upload_url, content_object) = upload::decode_upload_location(&loc_raw).map_err(str::to_string)?;
        transport::put_upload(&http, &upload_url, encrypted)
            .await
            .map_err(|e| e.to_string())?;

        let version = self.version_of(&account.id, portal);
        let mut random = [0u8; 24];
        getrandom::getrandom(&mut random).map_err(|_| "No randomness for the Snapchat request.")?;
        let resolution = u64::from_le_bytes(random[..8].try_into().unwrap()).max(1);
        let attempt: [u8; 16] = random[8..].try_into().unwrap();
        let body = upload::media_message_request(
            &access.me,
            portal,
            version,
            &content_object,
            &key,
            &iv,
            kind,
            resolution,
            attempt,
            recipients.as_deref(),
        )?;
        let raw = transport::rpc(&http, &access, Endpoint::Send, body).await.map_err(|e| e.to_string())?;
        let (id, new_ver) = send_ack::decode_send_ack_version(&raw, resolution, portal)?;
        self.note_version(portal, new_ver);
        Ok(id.to_string())
    }

    /// Updates a Snapchat message (read receipt, release/open snap, erase, react, unreact).
    /// A write refused at an old conversation version (the answer then carries a newer one) is
    /// sent again once at that version, as nothing was changed by the refused one.
    pub async fn update_message(&self, portal: &str, message_id: i64, kind: UpdateKind) -> Result<(), String> {
        if message_id <= 0 {
            return Ok(());
        }
        self.update_messages(portal, &[message_id], kind).await?.pop().unwrap_or_else(|| Err("Snapchat did not confirm the change.".to_string()))
    }

    /// The same change on several messages of one chat, in order, with one authorization and
    /// each one sent at the version the one before gave back (no refusal, no wait between).
    /// The outer error: nothing could be sent; else one result per message.
    pub async fn update_messages(&self, portal: &str, ids: &[i64], kind: UpdateKind) -> Result<Vec<Result<(), String>>, String> {
        let account = self.account_ready().await.ok_or("Snapchat is not connected.")?;
        let http = self.http().map_err(|e| e.to_string())?;
        let access = self.authorize(&http, &account.cookies).await.map_err(|e| e.to_string())?;
        if access.me != account.id {
            return Err(Error::Auth.to_string());
        }
        let _one = self.sending.lock().await;
        let mut out = Vec::with_capacity(ids.len());
        for (n, &message_id) in ids.iter().enumerate() {
            // A few at a time as a person would, not a burst (marking many Snaps seen).
            if n > 0 {
                tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(400), 0.3)).await;
            }
            if self.paused() {
                out.resize(ids.len(), Err("Snapchat is paused.".to_string()));
                break;
            }
            let encryption = if kind == UpdateKind::Save {
                match self.save_encryption(&http, &access, portal, message_id).await {
                    Ok(e) => e,
                    Err(e) => {
                        let limited = matches!(e, Error::Limited(_));
                        out.push(Err(e.to_string()));
                        if limited {
                            out.resize(ids.len(), Err(e.to_string()));
                            break;
                        }
                        continue;
                    }
                }
            } else {
                Vec::new()
            };
            let mut version = self.version_of(&account.id, portal);
            let mut done = Err("Snapchat refused the change.".to_string());
            let mut limited = false;
            for attempt in 0..2 {
                let mut random = [0u8; 8];
                getrandom::getrandom(&mut random).map_err(|_| "No randomness for the Snapchat request.")?;
                let resolution = u64::from_le_bytes(random).max(1);
                let now = crate::inbox::now_ms();
                let body = if kind == UpdateKind::Save {
                    wire::save_message_request(&access.me, portal, version, message_id, resolution, now, &encryption)?
                } else {
                    wire::update_message_request(&access.me, portal, version, message_id, resolution, now, kind)?
                };
                let raw = match transport::rpc(&http, &access, Endpoint::UpdateMessage, body).await {
                    Ok(r) => r,
                    Err(e) => {
                        limited = matches!(e, Error::Limited(_));
                        done = Err(e.to_string());
                        break;
                    }
                };
                let (new_version, ok) = wire::write_result(&raw, false).map_err(str::to_string)?;
                self.note_version(portal, new_version);
                if ok {
                    done = Ok(());
                    break;
                }
                let fresh = self.version_of(&account.id, portal);
                if attempt > 0 || fresh == version {
                    break;
                }
                log::info!("snapchat {}: refused at an older conversation version, sent again", kind.label());
                version = fresh;
            }
            // Told to slow down: the rest isn't sent at all.
            if limited {
                out.resize(ids.len(), done);
                break;
            }
            out.push(done);
        }
        Ok(out)
    }

    /// The encryption a save of this message must carry, from the message as Snapchat has it now.
    async fn save_encryption(&self, http: &wreq::Client, access: &Access, portal: &str, message_id: i64) -> Result<Vec<u8>, Error> {
        let key = (portal.to_owned(), message_id);
        if let Some(known) = self.save_encryptions.lock().unwrap().get(&key).cloned() {
            return Ok(known);
        }
        let body = wire::query_window_request(portal, message_id, SAVE_WINDOW).map_err(Error::Protocol)?;
        let raw = transport::rpc(http, access, Endpoint::QueryMessageWindow, body).await?;
        let me = wire::raw_id(&access.me).map_err(Error::Protocol)?;
        let fidelius = self.fidelius_snapshot();
        let mut found = Err(Error::Protocol("Snapchat no longer has this message."));
        let mut kept = self.save_encryptions.lock().unwrap();
        if kept.len() > 2000 {
            kept.clear();
        }
        for (id, envelope, destination, sender) in wire::window_envelopes(&raw).map_err(Error::Protocol)? {
            let one = chat_text::save_encryption(envelope, destination, sender, &me, fidelius.as_ref());
            if id == message_id {
                found = one.clone().map_err(Error::Protocol);
            }
            // The first answer stays: an opened Snap may come back without what was in it.
            if let Ok(encryption) = one {
                kept.entry((portal.to_owned(), id)).or_insert(encryption);
            }
        }
        found
    }

    /// Before a Snap is opened, when it is to be saved right after: its key is read while
    /// Snapchat still gives the Snap whole. The save asks again if this fails.
    pub async fn prepare_save(&self, portal: &str, message_id: i64) {
        let read = async {
            let account = self.account_ready().await.ok_or("Snapchat is not connected.")?;
            let http = self.http().map_err(|e| e.to_string())?;
            let access = self.authorize(&http, &account.cookies).await.map_err(|e| e.to_string())?;
            if access.me != account.id {
                return Err(Error::Auth.to_string());
            }
            self.save_encryption(&http, &access, portal, message_id).await.map(|_| ()).map_err(|e| e.to_string())
        };
        if let Err(e) = read.await {
            log::warn!("snapchat save, before the opening: {e}");
        }
    }

    /// Tells Snapchat a received Snap was watched here: its first view opens it (`Read`), its
    /// second view is its one replay (`Replay`), as Snapchat Web sends them when the Snap is
    /// opened (closing it sends nothing). Views reach Snapchat in the order they happened.
    pub async fn snap_viewed(&self, portal: &str, message_id: i64, kind: UpdateKind) -> Result<(), String> {
        let _order = self.opening.lock().await;
        let done = self.update_message(portal, message_id, kind).await;
        match &done {
            Ok(()) => log::info!("snapchat {}: taken", kind.label()),
            Err(e) => log::warn!("snapchat {}: {e}", kind.label()),
        }
        done
    }

    /// Tells Snapchat the chat was viewed (`UpdateConversation` field 19) and reads its chats up to
    /// `last_message_id` (field 10), as Snapchat Web does with a chat on screen. It never opens a
    /// Snap: Snaps are opened one at a time with `update_message(.., UpdateKind::Read)` when watched.
    pub async fn mark_conversation_viewed(&self, portal: &str, last_message_id: i64) -> Result<(), String> {
        if last_message_id <= 0 {
            return Ok(());
        }
        let account = self.run.lock().unwrap().account.clone().ok_or("Snapchat is not connected.")?;
        let http = self.http().map_err(|e| e.to_string())?;
        let access = self.authorize(&http, &account.cookies).await.map_err(|e| e.to_string())?;
        if access.me != account.id {
            return Err(Error::Auth.to_string());
        }
        let _one = self.sending.lock().await;
        let mut random = [0u8; 16];
        getrandom::getrandom(&mut random).map_err(|_| "No randomness for the Snapchat request.")?;
        let res1 = u64::from_le_bytes(random[..8].try_into().unwrap()).max(1);
        let res2 = u64::from_le_bytes(random[8..].try_into().unwrap()).max(1);
        let body = wire::conversation_viewed_request(&access.me, portal, self.version_of(&account.id, portal), res1)?;
        let raw = transport::rpc(&http, &access, Endpoint::UpdateConversation, body).await.map_err(|e| e.to_string())?;
        let (v, accepted) = wire::write_result(&raw, true).map_err(str::to_string)?;
        self.note_version(portal, v);
        // A refusal can still supply a newer version. It is not permission to
        // continue with the read watermark.
        if !accepted {
            return Err("Snapchat refused the change.".into());
        }
        let body = wire::read_conversation_request(&access.me, portal, self.version_of(&account.id, portal), last_message_id, res2)?;
        let raw = transport::rpc(&http, &access, Endpoint::UpdateConversation, body).await.map_err(|e| e.to_string())?;
        let (v, ok) = wire::write_result(&raw, true).map_err(str::to_string)?;
        self.note_version(portal, v);
        if !ok {
            return Err("Snapchat refused the change.".into());
        }
        Ok(())
    }

    /// The account's friends (kept ten minutes, with their devices).
    pub(crate) async fn friends(&self) -> Result<Vec<contacts::PublicName>, String> {
        let kept = |list: &Option<(Instant, Vec<contacts::PublicName>)>| {
            list.as_ref().filter(|(at, _)| at.elapsed() < FRIEND_KEYS_KEPT).map(|(_, l)| l.clone())
        };
        if let Some(list) = kept(&self.friend_list.lock().unwrap()) {
            return Ok(list);
        }
        let (http, access) = self.session().await?;
        self.read_friend_keys(&http, &access).await.map_err(|e| e.to_string())?;
        let list = kept(&self.friend_list.lock().unwrap()).unwrap_or_default();
        Ok(list)
    }

    /// The account's session, ready for a request.
    async fn session(&self) -> Result<(wreq::Client, Access), String> {
        let account = self.account_ready().await.ok_or("Snapchat is not connected.")?;
        let http = self.http().map_err(|e| e.to_string())?;
        let access = self.authorize(&http, &account.cookies).await.map_err(|e| e.to_string())?;
        if access.me != account.id {
            return Err(Error::Auth.to_string());
        }
        Ok((http, access))
    }

    /// The chat with one person. Snapchat has nothing to create: its first message makes it.
    pub(crate) fn open_dm(&self, who: &str) -> Result<String, String> {
        let me = self.run.lock().unwrap().account.as_ref().map(|a| a.id.clone()).ok_or("Snapchat is not connected.")?;
        let portal = wire::one_to_one_id(&me, who)?;
        self.new_room(&me, &portal, &[who.to_owned()], None)
    }

    /// Creates a group of at least two other people.
    pub(crate) async fn create_group(&self, name: &str, people: &[String]) -> Result<String, String> {
        let (http, access) = self.session().await?;
        let mut random = [0u8; 24];
        getrandom::getrandom(&mut random).map_err(|_| "No randomness for the Snapchat request.")?;
        let resolution = u64::from_le_bytes(random[..8].try_into().unwrap()).max(1);
        let mut id: [u8; 16] = random[8..].try_into().unwrap();
        id[6] = id[6] & 0x0f | 0x40;
        id[8] = id[8] & 0x3f | 0x80;
        let asked = wire::uuid_string(&id).ok_or("No randomness for the Snapchat request.")?;
        let body = wire::create_group_request(&access.me, people, name, &asked, resolution)?;
        let _one = self.sending.lock().await;
        let raw = transport::rpc(&http, &access, Endpoint::CreateConversation, body).await.map_err(|e| e.to_string())?;
        let portal = wire::created_group(&raw, &asked)?.ok_or("Snapchat refused the change.")?;
        self.new_room(&access.me, &portal, people, Some(name))
    }

    /// The room of a chat made here, with its people; `group`: a group's name.
    fn new_room(&self, me: &str, portal: &str, people: &[String], group: Option<&str>) -> Result<String, String> {
        let (name, avatar) = match (group, people) {
            (None, [one]) => self.profile(one),
            _ => (group.unwrap_or_default().to_owned(), String::new()),
        };
        let (room, created) = self.inbox.room_for(NET, me, portal, group.is_none(), &name);
        if room.is_empty() {
            return Err("The chat couldn't be saved.".into());
        }
        if created {
            if !avatar.is_empty() {
                self.inbox.set_room_field(&room, "avatar", &avatar);
            }
            self.inbox.set_member(&room, ME, "", "");
            for id in people {
                self.add_member(&room, id);
            }
            self.inbox.emit("room", &room, "", NET, None);
        }
        Ok(room)
    }

    pub(crate) fn add_member(&self, room: &str, id: &str) {
        let (name, avatar) = self.profile(id);
        self.inbox.set_member(room, &Inbox::user_id(NET, id), &name, &avatar);
        let _ = self.inbox.db().execute("UPDATE member SET membership='join' WHERE room_id=? AND user_id=?", [room, &Inbox::user_id(NET, id)]);
    }

    /// Someone's name and picture: a friend never talked to here has none stored yet.
    fn profile(&self, id: &str) -> (String, String) {
        let user = Inbox::user_id(NET, id);
        let known = |inbox: &Inbox| -> (String, String) {
            inbox.db().query_row("SELECT displayname, avatar FROM profile WHERE user_id=?", [&user], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or_default()
        };
        let found = known(&self.inbox);
        if !found.0.is_empty() {
            return found;
        }
        if let Some((_, friends)) = &*self.friend_list.lock().unwrap()
            && let Some(f) = friends.iter().find(|f| f.id == id)
        {
            self.inbox.set_profile(&user, &f.name, &f.avatar);
        }
        known(&self.inbox)
    }

    /// Renames a group, adds people to it or leaves it. Refused at an old conversation version,
    /// it is sent again once at the one the answer gives, as for a message (`update_messages`).
    pub(crate) async fn change_group(&self, portal: &str, change: wire::GroupChange<'_>) -> Result<(), String> {
        let (http, access) = self.session().await?;
        let _one = self.sending.lock().await;
        let mut version = self.version_of(&access.me, portal);
        for _ in 0..2 {
            let mut random = [0u8; 8];
            getrandom::getrandom(&mut random).map_err(|_| "No randomness for the Snapchat request.")?;
            let body = wire::change_group_request(&access.me, portal, version, u64::from_le_bytes(random).max(1), &change)?;
            let raw = transport::rpc(&http, &access, Endpoint::UpdateConversation, body).await.map_err(|e| e.to_string())?;
            let (new_version, ok) = wire::write_result(&raw, true)?;
            self.note_version(portal, new_version);
            if ok {
                return Ok(());
            }
            let fresh = self.version_of(&access.me, portal);
            if fresh == version {
                break;
            }
            version = fresh;
        }
        Err("Snapchat refused the change.".into())
    }

    pub async fn send_typing(&self, portal: &str, last_message_id: i64) -> Result<(), String> {
        let account = self.run.lock().unwrap().account.clone().ok_or("Snapchat is not connected.")?;
        let http = self.http().map_err(|e| e.to_string())?;
        let access = self.authorize(&http, &account.cookies).await.map_err(|e| e.to_string())?;
        if access.me != account.id {
            return Err(Error::Auth.to_string());
        }
        let body = wire::typing_request(&access.me, portal, last_message_id)?;
        let _ = transport::rpc(&http, &access, Endpoint::SendTyping, body).await;
        Ok(())
    }

    /// People shown without a name (a group's former member, a lookup that failed during the
    /// sync): their public names from Snapchat, as the chat list's lookup reads them. The chats
    /// they are in are drawn again (see `names.rs`).
    pub async fn fetch_names(&self, ids: &[String]) -> Result<usize, String> {
        let ids: Vec<&str> = ids.iter().map(String::as_str).filter(|id| wire::raw_id(id).is_ok()).collect();
        if ids.is_empty() {
            return Ok(0);
        }
        let account = self.run.lock().unwrap().account.clone().ok_or("Snapchat is not connected.")?;
        let http = self.http().map_err(|e| e.to_string())?;
        let access = self.authorize(&http, &account.cookies).await.map_err(|e| e.to_string())?;
        if access.me != account.id {
            return Err(Error::Auth.to_string());
        }
        let mut learned = vec![];
        // A few lookups at most, paced like the rest of the app's reads.
        for (n, batch) in ids.chunks(64).take(4).enumerate() {
            if n > 0 {
                tokio::time::sleep(crate::client_id::jitter(std::time::Duration::from_millis(2500), 0.4)).await;
            }
            let body = contacts::public_info_request(batch).map_err(str::to_string)?;
            let raw = transport::rpc(&http, &access, Endpoint::PublicNames, body).await.map_err(|e| e.to_string())?;
            for p in contacts::public_info_response(&raw, batch).unwrap_or_default() {
                let uid = Inbox::user_id(NET, &p.id);
                self.inbox.set_profile(&uid, &p.name, &p.avatar);
                learned.push(uid);
            }
        }
        self.inbox.names_learned(NET, &learned);
        Ok(learned.len())
    }

    /// Fetches a window of messages via `QueryMessageWindow` (from `start_msg_id` down,
    /// itself included: `i64::MAX` for the latest, or `oldest - 1`).
    pub async fn query_window(&self, portal: &str, start_msg_id: i64, count: u32) -> Result<usize, String> {
        if start_msg_id <= 0 {
            return Ok(0);
        }
        let account = self.run.lock().unwrap().account.clone().ok_or("Snapchat is not connected.")?;
        let http = self.http().map_err(|e| e.to_string())?;
        let access = self.authorize(&http, &account.cookies).await.map_err(|e| e.to_string())?;
        if access.me != account.id {
            return Err(Error::Auth.to_string());
        }
        let body = wire::query_window_request(portal, start_msg_id, count)?;
        let raw = transport::rpc(&http, &access, Endpoint::QueryMessageWindow, body)
            .await
            .map_err(|e| e.to_string())?;
        let page = self.read_page(&http, &access, Method::QueryMessageWindow, &raw).await.map_err(str::to_string)?;
        let unreadable: Vec<(String, i64, i64)> = page
            .messages
            .iter()
            .filter(|m| matches!(m.body, ChatBody::DeviceEncrypted))
            .map(|m| (m.conversation_id.clone(), m.id, m.created_at_ms))
            .collect();
        self.watch_key(&http, &access, &unreadable).await;
        let count = page.messages.len();
        let covered = coverage::window(start_msg_id, page.span, page.opaque_chats);
        if page.opaque_chats > 0 {
            log::warn!("snapchat window: {} message(s) could not be read", page.opaque_chats);
        }
        self.apply(&access.me, page, false).map_err(|e| e.to_string())?;
        if let (Some((lo, hi)), Some(room)) = (covered, room_of(&self.inbox, &access.me, portal)) {
            let mut c = covered_of(&self.inbox, &room);
            c.add(lo, hi);
            self.inbox.set_setting(&covered_key(&room), &json!(c).to_string());
        }
        fidelius::log_misses("chat window");
        if !unreadable.is_empty() {
            self.request_reencrypt(&http, &access, unreadable, &BTreeMap::new()).await;
        }
        Ok(count)
    }

    pub fn fetch_latest(self: &Arc<Self>, room: &str, portal: &str) {
        // Again when the chat is reopened after 10 minutes: messages still encrypted for the
        // phone are then asked for again (see `request_reencrypt`).
        static OPENED: std::sync::OnceLock<Mutex<HashMap<String, Instant>>> = std::sync::OnceLock::new();
        let due = OPENED.get_or_init(Default::default).lock().map(|mut s| {
            let due = s.get(room).is_none_or(|t| t.elapsed() >= Duration::from_secs(600));
            if due {
                s.insert(room.to_string(), Instant::now());
            }
            due
        }).unwrap_or(false);
        if !due {
            return;
        }
        let (me, room, portal) = (self.clone(), room.to_string(), portal.to_string());
        tokio::spawn(async move {
            match me.query_window(&portal, i64::MAX, 60).await {
                Ok(_) => {
                    me.fill_hole(&room, &portal).await;
                    me.reread_lines(&room, &portal).await;
                }
                Err(e) => {
                    log::warn!("snapchat fetch latest: {e}");
                    // Nothing was read: opening the chat again tries again, without the wait.
                    if let Some(s) = OPENED.get() {
                        s.lock().unwrap_or_else(|e| e.into_inner()).remove(&room);
                    }
                }
            }
        });
    }

    /// Asks again for the messages an earlier version could only show as a line ("Sticker"):
    /// `apply` puts what they are in their place. Each is asked for once, newest first.
    async fn reread_lines(&self, room: &str, portal: &str) {
        let key = format!("snap.reread1.{room}");
        for page in 0..HOLE_PAGES {
            let below = self.inbox.setting(&key).and_then(|v| v.parse().ok()).unwrap_or(i64::MAX);
            let Some((newest, next)) = lines_below(&self.inbox, room, below) else { break };
            if page > 0 {
                tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(1200), 0.3)).await;
            }
            if let Err(e) = self.query_window(portal, newest, 60).await {
                log::warn!("snapchat stickers again: {e}");
                break;
            }
            self.inbox.set_setting(&key, &next.to_string());
        }
    }

    /// Reads the messages between the chat's latest ones and the older ones already here that
    /// were never asked for (see `coverage.rs`): a few pages at a time, the rest when the chat
    /// is next opened.
    async fn fill_hole(&self, room: &str, portal: &str) {
        let mut found = 0;
        for page in 0..HOLE_PAGES {
            let Some(oldest) = crate::older::oldest_here(&self.inbox, room).and_then(|(id, _, _)| message_id(&id)) else { break };
            let Some(start) = covered_of(&self.inbox, room).hole_above(oldest) else { break };
            if page > 0 {
                tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(1200), 0.3)).await;
            }
            match self.query_window(portal, start, 60).await {
                Ok(n) => found += n,
                Err(e) => {
                    log::warn!("snapchat missing messages: {e}");
                    break;
                }
            }
            // Always further down, whatever was answered.
            if covered_of(&self.inbox, room).hole_above(oldest).is_some_and(|next| next >= start) {
                break;
            }
        }
        if found > 0 {
            log::info!("snapchat: {found} message(s) read between the latest and the older ones of a chat");
        }
    }

    pub fn want_older(self: &Arc<Self>, room: &str, portal: &str) {
        static GATE: std::sync::OnceLock<crate::older::Gate> = std::sync::OnceLock::new();
        let gate = GATE.get_or_init(|| crate::older::Gate::new(Duration::from_secs(4)));
        let oldest = crate::older::oldest_here(&self.inbox, room)
            .and_then(|(id, _, _)| message_id(&id))
            .unwrap_or(0);
        if oldest <= 1 {
            return;
        }
        // Past what was read and held nothing to show, else the same page would come again.
        let Some(start) = covered_of(&self.inbox, room).next_below(oldest - 1) else { return };
        let (me, portal) = (self.clone(), portal.to_string());
        gate.run(room, async move {
            if let Err(e) = me.query_window(&portal, start, 50).await {
                log::warn!("snapchat older messages: {e}");
            }
        });
    }

    fn state(&self, epoch: u64, state: &'static str) {
        let mut run = self.run.lock().unwrap();
        if run.epoch == epoch && run.state != state {
            run.state = state;
            drop(run);
            self.inbox.emit("bridge_state", "", "", NET, None);
        }
    }

    async fn poll(&self, account: Account, epoch: u64, verified: Option<Verified>) {
        let (http, mut auth, mut first) = match verified {
            Some(v) => (v.http, Some((Instant::now(), v.access)), Some(v.first)),
            None => match self.http() {
                Ok(http) => (http, None, None),
                Err(_) => {
                    self.state(epoch, "TRANSIENT_DISCONNECT");
                    return;
                }
            },
        };
        let key = format!("snap.sync.{}", account.id);
        let mut checkpoint: Checkpoint = self
            .inbox
            .setting(&key)
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        // A freshly verified login fetched a baseline, irrespective of the saved cursor.
        if first.is_some() {
            checkpoint = Checkpoint::default();
        } else {
            checkpoint = checkpoint.resume();
        }
        let mut backoff = crate::client_id::Backoff::new(Duration::from_secs(5), Duration::from_secs(300));
        let mut renewed_after_denial = false;
        let mut recovered_encrypted = false;
        let mut terms_read: Option<Instant> = None;
        // Older pages of the feed that failed in a row: the walk down to the oldest chats is
        // extra, and it never holds the live sync (nor the account's state) back.
        let mut walk_failures = 0u32;
        let mut stalled_at = Instant::now();
        // The web page's real-time channel: a change it announces is synced at once, and the
        // poll slows to a safety net while it proves reliable (snap/duplex.rs).
        let duplex = duplex::Duplex::new();
        let (inbox, me) = (self.inbox.clone(), account.id.clone());
        let seen: Arc<Mutex<HashMap<(String, String), u64>>> = Arc::default();
        let _listening = duplex.start(self.browser(), Box::new(move |p| show_presence(&inbox, &me, &seen, p)));
        loop {
            // The channel refused the authorization: renewed, unless just renewed.
            if duplex.take_refused() && auth.as_ref().is_some_and(|(t, _)| t.elapsed() > Duration::from_secs(300)) {
                auth = None;
            }
            let triggered = duplex.link().take_pending();
            if checkpoint.stalled.is_some() && stalled_at.elapsed() >= WALK_AGAIN {
                walk_failures = 0;
                checkpoint.walk_again();
            }
            let walking = checkpoint.oldest.is_some();
            let versions_before = checkpoint.versions.clone();
            let step = async {
                if auth
                    .as_ref()
                    .is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(3000))
                {
                    let access = self.authorize(&http, &account.cookies).await?;
                    if access.me != account.id {
                        return Err(Error::Auth);
                    }
                    auth = Some((Instant::now(), access));
                }
                let access = &auth.as_ref().unwrap().1;
                duplex.set_credentials(access);
                self.ensure_fidelius(&http, access).await;
                if !recovered_encrypted {
                    recovered_encrypted = true;
                    self.recheck_key(&http, access).await;
                    self.recover_encrypted_rooms(&http, access).await;
                }
                if terms_read.is_none_or(|t| t.elapsed() > Duration::from_secs(24 * 3600)) {
                    terms_read = Some(Instant::now());
                    self.check_terms(&http, access).await;
                }
                let page = match first.take() {
                    Some(p) => p,
                    None => feed(&http, access, &checkpoint).await?,
                };
                self.sync_page(epoch, &http, access, &key, &mut checkpoint, page).await
            }
            .await;
            let wakeable = step.is_ok();
            let wait = match step {
                Ok(more) => {
                    if walking {
                        walk_failures = 0;
                    }
                    self.state(epoch, "CONNECTED");
                    backoff.ok();
                    renewed_after_denial = false;
                    let mut link = duplex.link();
                    if !walking && let Some(change) = link.synced(triggered, checkpoint.versions != versions_before) {
                        log::info!("snapchat duplex: {change}");
                    }
                    crate::client_id::jitter(link.cadence(more), 0.2)
                }
                // Refused with a session that worked: a new authorization says whether it is over.
                Err(Error::Auth | Error::Refused) if auth.is_some() && !renewed_after_denial => {
                    auth = None;
                    renewed_after_denial = true;
                    continue;
                }
                Err(Error::Auth | Error::Verify) => {
                    self.state(epoch, "BAD_CREDENTIALS");
                    return;
                }
                // An older page refused: the live sync goes on (the next step reads the feed
                // itself); after three in a row the walk stops here, the chats read so far kept.
                // The wait Snapchat asked for, whatever was asked: not a failure of the walk.
                Err(Error::Limited(seconds)) => {
                    log::warn!("snapchat sync: rate limited, next try in {seconds} s at least");
                    self.state(epoch, "TRANSIENT_DISCONNECT");
                    backoff.fail_after(Some(Duration::from_secs(seconds)))
                }
                Err(err) if walking => {
                    walk_failures += 1;
                    log::warn!("snapchat feed: an older page failed ({err:?}), {walk_failures} in a row");
                    if walk_failures >= 3 {
                        log::warn!("snapchat feed: the walk to older chats stops here for now");
                        checkpoint.stall();
                        stalled_at = Instant::now();
                        let _ = self.inbox.db().execute(
                            "INSERT INTO setting(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                            params![key, json!(checkpoint).to_string()],
                        );
                    }
                    backoff.fail()
                }
                Err(err) => {
                    log::warn!("snapchat sync: {err:?}, trying again");
                    self.state(epoch, "TRANSIENT_DISCONNECT");
                    backoff.fail()
                }
            };
            duplex.sleep(wait, wakeable).await;
        }
    }

    async fn sync_page(
        &self,
        epoch: u64,
        http: &wreq::Client,
        access: &Access,
        key: &str,
        checkpoint: &mut Checkpoint,
        page: SyncPage,
    ) -> Result<bool, Error> {
        let me = &access.me;
        let baseline = checkpoint.cursor.is_none() || checkpoint.oldest.is_some() || page.reset_feed;
        let mut versions = if page.reset_feed {
            BTreeMap::new()
        } else {
            checkpoint.versions.clone()
        };
        let mut pending = if page.reset_feed {
            BTreeMap::new()
        } else {
            checkpoint.pending.clone()
        };
        let mut peers = BTreeSet::new();
        for c in &page.conversations {
            if c.deleted {
                versions.remove(&c.id);
                pending.remove(&c.id);
            } else if baseline || c.version.is_none() || c.version != versions.get(&c.id).copied() {
                peers.extend(c.participants.iter().filter(|id| *id != me).map(String::as_str));
                let peer = c
                    .participants
                    .iter()
                    .find(|id| *id != me && c.is_group == Some(false))
                    .cloned();
                let fails = pending.get(&c.id).map_or(0, |p| p.fails);
                pending.insert(
                    c.id.clone(),
                    PendingRoom {
                        peer,
                        version: c.version,
                        fails,
                    },
                );
            }
        }
        let mut deltas = Vec::new();
        let mut retry = BTreeMap::new();
        let rooms: Vec<_> = pending.iter().collect();
        let mut unreadable: Vec<(String, i64, i64)> = Vec::new();
        for batch in rooms.chunks(16) {
            let args: Vec<_> = batch
                .iter()
                .map(|(id, room)| {
                    (
                        id.as_str(),
                        room.peer.as_deref(),
                        versions.get(*id).copied().unwrap_or(0),
                    )
                })
                .collect();
            let delta = if let [(id, peer, from)] = args.as_slice()
                && !checkpoint.pending.contains_key(*id)
            {
                let body = wire::delta_request(me, id, *peer, *from).map_err(Error::Protocol)?;
                match transport::rpc(http, access, Endpoint::Delta, body).await {
                    // This chat is refused, not the account (its feed was just read).
                    Err(Error::Refused) => SyncPage { failed_rooms: vec![(id.to_string(), true)], ..Default::default() },
                    raw => self.read_page(http, access, Method::DeltaSync, &raw?).await.map_err(Error::Protocol)?,
                }
            } else {
                let body = wire::batch_delta_request(me, &args).map_err(Error::Protocol)?;
                let raw = transport::rpc(http, access, Endpoint::DeltaBatch, body).await?;
                let mut delta = self.read_page(http, access, Method::BatchDeltaSync, &raw).await.map_err(Error::Protocol)?;
                // A batch answered in part (a member missing, unreadable, or failed without
                // its chat named): the chats with no answer count as failed for this time,
                // instead of the whole sync stopping on them.
                let unanswered = unanswered_rooms(&delta, batch.iter().map(|(id, _)| id.as_str()));
                if !unanswered.is_empty() {
                    log::warn!("snapchat: {} chat(s) of a batch had no usable answer; tried again later", unanswered.len());
                    delta.failed_rooms.extend(unanswered.into_iter().map(|id| (id, true)));
                }
                delta
            };
            for m in &delta.messages {
                if matches!(m.body, ChatBody::DeviceEncrypted) {
                    unreadable.push((m.conversation_id.clone(), m.id, m.created_at_ms));
                }
            }
            for &(id, room) in batch {
                if let Some((_, retryable)) = delta.failed_rooms.iter().find(|(failed, _)| failed == id) {
                    match after_failure(room) {
                        Some(again) if *retryable => {
                            retry.insert(id.clone(), again);
                        }
                        Some(_) => {}
                        None => {
                            log::warn!("snapchat: a chat failed {ROOM_TRIES} times in a row; left until it changes");
                            if let Some(v) = room.version {
                                versions.insert(id.clone(), v);
                            }
                        }
                    }
                } else if let Some(v) = room.version {
                    versions.insert(id.clone(), v);
                }
            }
            deltas.push(delta);
        }
        // Profile lookup is optional; a missing display name must not discard a message.
        // Our own username too, once: the account's name in the app's settings.
        let my_key = format!("snap.username.{me}");
        if self.inbox.setting(&my_key).is_none() {
            peers.insert(me);
        }
        let peers: Vec<_> = peers.into_iter().collect();
        let mut profiles = Vec::new();
        for (n, batch) in peers.chunks(64).enumerate() {
            if n > 0 {
                tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(400), 0.3)).await;
            }
            let body = contacts::public_info_request(batch).map_err(Error::Protocol)?;
            match transport::rpc(http, access, Endpoint::PublicNames, body).await {
                Ok(bytes) => profiles.extend(contacts::public_info_response(&bytes, batch).unwrap_or_default()),
                Err(_) => break,
            }
        }
        if page.failed_entries > 0 {
            log::warn!("snapchat feed: {} chat(s) of the feed could not be read; skipped", page.failed_entries);
        }
        // An older page may come without a token of its own: the sync's stays.
        let cursor = page
            .sync_token
            .as_ref()
            .filter(|v| !v.is_empty())
            .cloned()
            .or_else(|| checkpoint.cursor.clone())
            .ok_or(Error::Protocol("Missing Snapchat sync cursor."))?;
        let asked_older = checkpoint.oldest.as_ref();
        let (oldest, walked) = feed_next(asked_older, checkpoint.walked, &page);
        // Counts only, and only while the walk goes on (each sync would repeat it otherwise).
        if asked_older.is_some() || oldest.is_some() || walked != checkpoint.walked {
            log::info!(
                "snapchat feed: {} page, {} chat(s), {} skipped, incomplete {}, marker given {}, {}",
                if asked_older.is_some() { "older" } else { "sync" },
                page.conversations.len(),
                page.failed_entries,
                page.incomplete,
                page.last_conversation.is_some(),
                match (&oldest, walked) {
                    (Some(_), _) => "older chats asked for next",
                    (None, true) => "walked down to the oldest chat",
                    (None, false) => "older chats not asked for yet",
                },
            );
        }
        let more = oldest.is_some();
        let next = Checkpoint {
            cursor: Some(cursor),
            versions,
            oldest,
            pending: retry,
            walked,
            // Walked again from the feed's start (a reset): that walk covers it.
            stalled: checkpoint.stalled.clone().filter(|_| !page.reset_feed),
        };
        {
            // Do not apply an old response after a pause, logout or switch of account.
            let run = self.run.lock().unwrap();
            if run.epoch != epoch {
                return Err(Error::Auth);
            }
            for p in profiles {
                if &p.id == me {
                    let shown = if p.username.is_empty() { &p.name } else { &p.username };
                    self.inbox.set_setting(&my_key, shown);
                    continue;
                }
                let uid = Inbox::user_id(NET, &p.id);
                self.inbox.set_profile(&uid, &p.name, &p.avatar);
            }
            self.apply(me, page, !baseline)?;
            for d in deltas {
                self.apply(me, d, !baseline)?;
            }
            self.inbox
                .db()
                .execute(
                    "INSERT INTO setting(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    params![key, json!(next).to_string()],
                )
                .map_err(database_error)?;
        }
        *checkpoint = next;
        fidelius::log_misses("sync");
        self.watch_key(http, access, &unreadable).await;
        // Asked for once the chats' versions are those this sync just read (and saved): before,
        // each request went at the version of the sync before, older than the new messages
        // themselves, and Snapchat refuses a write at an older version.
        if !unreadable.is_empty() {
            self.request_reencrypt(http, access, unreadable, &checkpoint.versions).await;
        }
        Ok(more)
    }

    /// A message that arrived encrypted is notified once it is readable (the app does not
    /// notify the placeholder: it may be a Snap, which the user may not want notified). Only a
    /// fresh one, from someone else, in a chat that is not muted (or that the user wants notified).
    fn notify_decrypted(&self, room: &str, remote_id: &str, mine: bool, live: bool, ts: i64) {
        if mine || !live || crate::inbox::now_ms() - ts > 15 * 60_000 {
            return;
        }
        let Some(event) = self.inbox.event_of(room, remote_id) else { return };
        // What Snapchat doesn't show (a status kept hidden) is never notified.
        let hidden = self.inbox.db().query_row("SELECT 1 FROM hidden WHERE event_id=?", [&event], |_| Ok(())).is_ok();
        if hidden {
            return;
        }
        if self.inbox.notifies(room) {
            self.inbox.emit("notify", room, &event, NET, None);
        }
    }

    fn apply(&self, me: &str, mut page: SyncPage, live: bool) -> Result<(), Error> {
        let mut rooms = HashMap::new();
        // How far each other person read (a message ID), told once the messages are here.
        let mut peers_read: Vec<(String, String, i64)> = Vec::new();
        for c in page.conversations {
            if c.deleted {
                self.inbox
                    .db()
                    .execute(
                        "UPDATE room SET kind='snapchat_removed',unread=0 WHERE network=? AND login_id=? AND portal_id=?",
                        params![NET, me, c.id],
                    )
                    .map_err(database_error)?;
                self.inbox.emit("room", "", "", NET, None);
                continue;
            }
            let mut title = c.title.unwrap_or_default();
            let mut dm_avatar = String::new();
            if c.is_group != Some(true)
                && let Some(peer) = c.participants.iter().find(|id| *id != me)
                    && let Some((dn, av)) = self
                        .inbox
                        .db()
                        .query_row(
                            "SELECT displayname, avatar FROM profile WHERE user_id=?",
                            [Inbox::user_id(NET, peer)],
                            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                        )
                        .optional()
                        .map_err(database_error)?
                    {
                        if title.is_empty() {
                            title = dn;
                        }
                        dm_avatar = av;
                    }
            let (room, _) = self.inbox.room_for(NET, me, &c.id, c.is_group != Some(true), &title);
            // Not stored: the sync's place isn't kept either, so it comes again.
            if room.is_empty() {
                return Err(Error::Protocol("The chat couldn't be saved."));
            }
            if !dm_avatar.is_empty() {
                self.inbox.set_room_field(&room, "avatar", &dm_avatar);
            }
            self.inbox
                .db()
                .execute(
                    "UPDATE room SET kind='chat' WHERE room_id=? AND kind='snapchat_removed'",
                    [&room],
                )
                .map_err(database_error)?;
            // Make feed-only rooms visible, without replacing a stored message's timestamp.
            if let Some(ts) = c.last_event_ms.filter(|t| *t > 0) {
                self.inbox
                    .db()
                    .execute(
                        "UPDATE room SET last_ts=? WHERE room_id=? AND last_event='' AND last_ts<?",
                        params![ts, room, ts],
                    )
                    .map_err(database_error)?;
            }
            for id in &c.participants {
                let uid = if id == me {
                    ME.to_owned()
                } else {
                    Inbox::user_id(NET, id)
                };
                self.inbox.set_member(&room, &uid, "", "");
            }
            // Persist per-conversation read watermarks so already-viewed Snaps are never shown as unopened.
            let wm_key = format!("snap.wm.{room}");
            let mut wm_obj: Value = self
                .inbox
                .setting(&wm_key)
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_else(|| json!({ "me": 0, "peer": 0 }));
            let mut my_wm = wm_obj["me"].as_i64().unwrap_or(0);
            let mut peer_wm = wm_obj["peer"].as_i64().unwrap_or(0);
            if let Some(mwm) = c.my_watermark {
                my_wm = my_wm.max(mwm);
            }
            for (uid, wm) in &c.watermarks {
                if uid == me {
                    my_wm = my_wm.max(*wm);
                } else {
                    peer_wm = peer_wm.max(*wm);
                    peers_read.push((c.id.clone(), uid.clone(), *wm));
                }
            }
            let my_wm_moved = my_wm > wm_obj["me"].as_i64().unwrap_or(0);
            if my_wm_moved || peer_wm > wm_obj["peer"].as_i64().unwrap_or(0) {
                wm_obj["me"] = json!(my_wm);
                wm_obj["peer"] = json!(peer_wm);
                self.inbox.set_setting(&wm_key, &wm_obj.to_string());
            }
            // The chat read on the phone (its read watermark moved): read here up to there,
            // even without a new message. Snaps keep their own opened state.
            if my_wm_moved {
                read_upto_message(&self.inbox, &room, my_wm);
            }
            rooms.insert(c.id, room);
        }
        for (portal, id) in &page.deleted_messages {
            self.inbox
                .db()
                .execute(
                    "INSERT OR IGNORE INTO snap_deleted(login_id,portal_id,remote_id) VALUES(?,?,?)",
                    params![me, portal, id],
                )
                .map_err(database_error)?;
        }
        page.messages.sort_by_key(|m| (m.created_at_ms, m.id));
        for (part, m) in page.messages.into_iter().flat_map(split_gallery) {
            // One message for Snapchat: its other photos are not notified or counted again.
            let live = live && part == 0;
            let deleted: bool = self
                .inbox
                .db()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM snap_deleted WHERE login_id=? AND portal_id=? AND remote_id=?)",
                    params![me, m.conversation_id, m.id],
                    |r| r.get(0),
                )
                .map_err(database_error)?;
            if deleted {
                continue;
            }
            let room = rooms
                .entry(m.conversation_id.clone())
                .or_insert_with(|| self.inbox.room_for(NET, me, &m.conversation_id, true, "").0)
                .clone();
            // A room created by the feed has no last event yet. Let its first real message own
            // the preview even when the feed timestamp also covers a newer non-text event. A
            // hidden one (a call, a member added) never becomes the last event: it leaves the
            // feed's time, else the chat had no time at all and was listed nowhere.
            if !matches!(m.body, ChatBody::Hidden(_)) {
                self.inbox
                    .db()
                    .execute(
                        "UPDATE room SET last_ts=0 WHERE room_id=? AND last_event='' AND last_ts>?",
                        params![room.as_str(), m.created_at_ms],
                    )
                    .map_err(database_error)?;
            }

            let remote_id = if part == 0 { m.id.to_string() } else { format!("{}#{part}", m.id) };
            // A message already here keeps its media address: each resync (deltas, the window
            // read when a chat opens) would otherwise add a media row per message.
            let known_url: Option<String> = self.inbox.event_of(&room, &remote_id).and_then(|ev| {
                self.inbox
                    .db()
                    .query_row("SELECT json_extract(content, '$.url') FROM event WHERE event_id=?", [&ev], |r| r.get::<_, Option<String>>(0))
                    .ok()
                    .flatten()
                    .filter(|u| !u.is_empty())
            });
            let mine = m.sender_id == me;
            let wm_obj: Value = self
                .inbox
                .setting(&format!("snap.wm.{room}"))
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_else(|| json!({ "me": 0, "peer": 0 }));
            let my_wm = wm_obj["me"].as_i64().unwrap_or(0);
            let peer_wm = wm_obj["peer"].as_i64().unwrap_or(0);
            let saved = !m.saved_by.is_empty();
            // Who kept it in the chat ("You saved…" / "<name> saved…" under it, as Snapchat says).
            let saved_me = m.saved_by.iter().any(|u| u == me);
            let saved_other = m.saved_by.iter().any(|u| u != me);
            // Each Snap carries who opened it (metadata field 4, with the time in field 2). The
            // conversation watermark only covers chats: unopened Snaps often sit below an opened
            // one, so it must never mark a Snap opened.
            // readTimestamp is the message's, not ours: in a group another member's view sets it.
            let one_to_one: bool = self.inbox.db().query_row("SELECT is_dm FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap_or(true);
            let me_opened = m.released_by.iter().any(|u| u == me) || m.read_by.iter().any(|u| u == me) || (one_to_one && !mine && m.read_at_ms > 0);
            let other_opened = m.released_by.iter().any(|u| u != me) || m.read_by.iter().any(|u| u != me) || (mine && m.read_at_ms > 0);
            let is_snap = matches!(m.body, ChatBody::Snap { .. });
            let me_released = me_opened || (!is_snap && my_wm > 0 && m.id <= my_wm);
            let other_released = other_opened || (!is_snap && peer_wm > 0 && m.id <= peer_wm);
            let me_read = me_released;

            let mut content = match m.body {
                ChatBody::Text(text) => json!({
                    "msgtype": "m.text",
                    "body": text,
                    "com.omnichat.snap": { "saved": saved, "saved_me": saved_me, "saved_other": saved_other },
                }),
                ChatBody::DeviceEncrypted | ChatBody::GroupEncrypted => json!({
                    "msgtype": "m.notice",
                    "body": "Encrypted message (open on Snapchat)",
                    "com.omnichat.snap": { "kind": "encrypted" },
                }),
                ChatBody::Snap {
                    content_id,
                    location_id,
                    key,
                    iv,
                    is_video,
                    has_audio,
                    duration_ms,
                    width,
                    height,
                    viewable,
                    save_policy,
                    timer_secs,
                } => {
                    let opened = if mine { other_released } else { me_released };
                    let kind = if is_video { "video" } else { "photo" };
                    let msgtype = if is_video { "m.video" } else { "m.image" };
                    let mime = if is_video { "video/mp4" } else { "image/jpeg" };
                    let name = if is_video { "snap.mp4" } else { "snap.jpg" };
                    let make_uri = || {
                        if let Some(u) = &known_url {
                            return u.clone();
                        }
                        self.inbox.media_later(
                            &room,
                            &json!({
                                "snap_bolt": content_id,
                                "loc": location_id,
                                "key": B64.encode(&key),
                                "iv": B64.encode(&iv),
                                "mime": mime,
                                "name": name,
                            }),
                        )
                    };
                    let non_ephemeral = saved || save_policy == 2;
                    if non_ephemeral && viewable && !content_id.is_empty() {
                        // A Snap saved in chat (or LIFETIME / non-ephemeral) is NOT view-once: show it inline permanently.
                        let mut info = json!({ "mimetype": mime });
                        if width > 0 && height > 0 {
                            info["w"] = json!(width);
                            info["h"] = json!(height);
                        }
                        if duration_ms > 0 {
                            info["duration"] = json!(duration_ms);
                        }
                        let mut c = json!({
                            "msgtype": msgtype,
                            "body": if is_video { "Video" } else { "Photo" },
                            "url": make_uri(),
                            "info": info,
                            "com.omnichat.snap": {
                                "kind": kind,
                                "has_audio": has_audio,
                                "saved": saved,
                                "saved_me": saved_me,
                                "saved_other": saved_other,
                                "viewable": true,
                                "opened": opened,
                                "duration_ms": duration_ms,
                                "save_policy": save_policy,
                            },
                        });
                        if let Some(t) = timer_secs {
                            c["com.omnichat.snap"]["timer_secs"] = json!(t);
                        }
                        c
                    } else {
                        let view_once = if mine {
                            "sent"
                        } else if opened {
                            "opened"
                        } else if viewable {
                            // 1 initial view + 1 Replay, just like Snapchat.
                            "replayed"
                        } else {
                            "phone_only"
                        };
                        let mut c = json!({
                            "msgtype": msgtype,
                            "body": "Snap",
                            "com.omnichat.view_once": view_once,
                            "com.omnichat.snap": {
                                "kind": kind,
                                "has_audio": has_audio,
                                "saved": saved,
                                "saved_me": saved_me,
                                "saved_other": saved_other,
                                "viewable": viewable && !opened,
                                "opened": opened,
                                "duration_ms": duration_ms,
                                "save_policy": save_policy,
                            },
                        });
                        if let Some(t) = timer_secs {
                            c["com.omnichat.snap"]["timer_secs"] = json!(t);
                        }
                        if viewable && !content_id.is_empty() {
                            c["url"] = json!(make_uri());
                            let mut info = json!({ "mimetype": mime });
                            if width > 0 && height > 0 {
                                info["w"] = json!(width);
                                info["h"] = json!(height);
                            }
                            if duration_ms > 0 {
                                info["duration"] = json!(duration_ms);
                            }
                            c["info"] = info;
                        }
                        c
                    }
                }
                ChatBody::Media {
                    content_id,
                    location_id,
                    key,
                    iv,
                    is_video,
                    width,
                    height,
                } => {
                    let mime = if is_video { "video/mp4" } else { "image/jpeg" };
                    let name = if is_video { "media.mp4" } else { "media.jpg" };
                    let uri = known_url.clone().unwrap_or_else(|| self.inbox.media_later(
                        &room,
                        &json!({
                            "snap_bolt": content_id,
                            "loc": location_id,
                            "key": B64.encode(&key),
                            "iv": B64.encode(&iv),
                            "mime": mime,
                            "name": name,
                        }),
                    ));
                    let mut info = json!({ "mimetype": mime });
                    if width > 0 && height > 0 {
                        info["w"] = json!(width);
                        info["h"] = json!(height);
                    }
                    json!({
                        "msgtype": if is_video { "m.video" } else { "m.image" },
                        "body": if is_video { "Video" } else { "Photo" },
                        "url": uri,
                        "info": info,
                        "com.omnichat.snap": { "saved": saved, "saved_me": saved_me, "saved_other": saved_other },
                    })
                }
                ChatBody::VoiceNote {
                    content_id,
                    location_id,
                    key,
                    iv,
                    duration_ms,
                } => {
                    let uri = known_url.clone().unwrap_or_else(|| self.inbox.media_later(
                        &room,
                        &json!({
                            "snap_bolt": content_id,
                            "loc": location_id,
                            "key": B64.encode(&key),
                            "iv": B64.encode(&iv),
                            "mime": "audio/mp4",
                            "name": "voice.m4a",
                        }),
                    ));
                    let mut info = json!({ "mimetype": "audio/mp4" });
                    if duration_ms > 0 {
                        info["duration"] = json!(duration_ms);
                    }
                    json!({
                        "msgtype": "m.audio",
                        "body": "Voice message",
                        "url": uri,
                        "info": info,
                        "org.matrix.msc3245.voice": {},
                        "com.omnichat.snap": { "saved": saved, "saved_me": saved_me, "saved_other": saved_other },
                    })
                }
                ChatBody::Sticker { content_id, location_id, key, iv, width, height } => {
                    let uri = known_url.clone().unwrap_or_else(|| self.inbox.media_later(
                        &room,
                        &json!({
                            "snap_bolt": content_id,
                            "loc": location_id,
                            "key": B64.encode(&key),
                            "iv": B64.encode(&iv),
                            "mime": "image/webp",
                            "name": "sticker.webp",
                        }),
                    ));
                    let mut c = json!({
                        "msgtype": "m.image",
                        "type": "m.sticker",
                        "body": "Sticker",
                        "url": uri,
                        "info": { "mimetype": "image/webp" },
                        "com.omnichat.snap": { "saved": saved, "saved_me": saved_me, "saved_other": saved_other },
                    });
                    if width > 0 && height > 0 {
                        c["info"]["w"] = json!(width);
                        c["info"]["h"] = json!(height);
                    }
                    c
                }
                // Split above, one message per photo.
                ChatBody::Gallery(_) => continue,
                ChatBody::Status(label) => json!({ "msgtype": "m.notice", "body": label }),
                // Kept, so it is stored once, but shown nowhere (see `inbox::HIDDEN`).
                ChatBody::Hidden(what) => json!({ "msgtype": "m.notice", "body": "", (crate::inbox::HIDDEN): format!("snapchat.{what}") }),
            };

            // Who else kept it ("Saved by <name>" in the message's menu), only when someone did.
            if saved_other
                && let Some(obj) = content.get_mut("com.omnichat.snap").and_then(Value::as_object_mut)
                && obj.contains_key("saved_other")
            {
                let others: Vec<String> = m.saved_by.iter().filter(|u| *u != me).map(|u| Inbox::user_id(NET, u)).collect();
                obj.insert("saved_by_others".into(), json!(others));
            }

            if let Some(qid) = m.quoted_message_id
                && let Some(target_ev) = self.inbox.event_of(&room, &qid.to_string()) {
                    content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": target_ev } });
                }

            let existed = self.inbox.event_of(&room, &remote_id).is_some();
            if existed {
                // Upgrade a previously encrypted placeholder as soon as native Fidelius EEL or
                // saved ClearTextEel decrypts it, or update Snap opened/saved state.
                let new_is_encrypted = content
                    .get("com.omnichat.snap")
                    .and_then(|s| s.get("kind"))
                    .and_then(Value::as_str)
                    == Some("encrypted");
                if let Some(mut new_snap) = content.get("com.omnichat.snap").cloned() {
                    let mut new_vo = content.get("com.omnichat.view_once").cloned();
                    // Opened once here and not replayed yet: Snapchat now says "opened", but the
                    // one replay stays available (the media is still cached here).
                    let opened_here: i64 = self
                        .inbox
                        .event_of(&room, &remote_id)
                        .and_then(|ev| self.inbox.setting(&format!("vo:{ev}")))
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    if replay_still_open(opened_here, new_vo.as_ref().and_then(Value::as_str)) {
                        new_vo = Some(json!("replayed"));
                        if let Some(obj) = new_snap.as_object_mut() {
                            obj.insert("opened".into(), json!(true));
                            obj.insert("can_replay".into(), json!(true));
                            obj.insert("viewable".into(), json!(true));
                        }
                    }
                    let new_url = content.get("url").cloned();
                    let full_replacement = content.clone();
                    let mut upgraded_encrypted = false;
                    self.inbox.update_content(&room, &remote_id, |c| {
                        let local = c.get("com.omnichat.snap").cloned().unwrap_or(Value::Null);
                        // Upgrade placeholder -> real decrypted message! (Stickers and kinds with
                        // no reader were a line of text in earlier versions.)
                        let old_line = c["msgtype"] == json!("m.notice") && full_replacement["msgtype"] != json!("m.notice");
                        if (old_line && local["kind"] != json!("encrypted")) || (local["kind"] == json!("encrypted") && !new_is_encrypted) {
                            *c = full_replacement;
                            upgraded_encrypted = true;
                            return true;
                        }
                        // Never downgrade a previously decrypted message back to encrypted.
                        if new_is_encrypted && local["kind"] != json!("encrypted") {
                            return false;
                        }
                        // Never backwards: a Snap opened (or used up) here stays so even if an
                        // older delta still lists it unopened — unless it is now saved/non-ephemeral!
                        let now_inline = new_vo.is_none();
                        if let Some(obj) = new_snap.as_object_mut()
                            && local["opened"] == json!(true) && !now_inline {
                                obj.insert("opened".into(), json!(true));
                                if let Some(v) = local.get("viewable") {
                                    obj.insert("viewable".into(), v.clone());
                                }
                                if local["can_replay"] == json!(true) && new_vo.as_ref().and_then(Value::as_str) != Some("opened") {
                                    obj.insert("can_replay".into(), json!(true));
                                }
                            }
                        if !now_inline && c.get("com.omnichat.view_once") == Some(&json!("opened")) && new_vo.is_some() {
                            new_vo = Some(json!("opened"));
                        }
                        if let Some(obj) = new_snap.as_object_mut()
                            && !obj.contains_key("timer_secs")
                            && let Some(t) = local.get("timer_secs")
                        {
                            obj.insert("timer_secs".into(), t.clone());
                        }
                        let url_missing = c.get("url").is_none() && new_url.is_some();
                        let changed = c.get("com.omnichat.snap") != Some(&new_snap)
                            || c.get("com.omnichat.view_once") != new_vo.as_ref()
                            || url_missing;
                        if changed {
                            c["com.omnichat.snap"] = new_snap;
                            if let Some(vo) = new_vo {
                                c["com.omnichat.view_once"] = vo;
                            } else if let Some(obj) = c.as_object_mut() {
                                obj.remove("com.omnichat.view_once");
                            }
                            if c.get("url").is_none()
                                && let Some(u) = new_url {
                                    c["url"] = u;
                                }
                        }
                        changed
                    });
                    if upgraded_encrypted {
                        self.inbox.emit("room", &room, "", NET, None);
                        self.notify_decrypted(&room, &remote_id, mine, live && !me_read, m.created_at_ms);
                    }
                } else if !new_is_encrypted {
                    // Upgrade an encrypted placeholder even when the decrypted body has no
                    // `com.omnichat.snap` object (e.g., ChatBody::Status).
                    let full_replacement = content.clone();
                    let mut upgraded_encrypted = false;
                    self.inbox.update_content(&room, &remote_id, |c| {
                        let local = c.get("com.omnichat.snap").cloned().unwrap_or(Value::Null);
                        if local["kind"] == json!("encrypted") {
                            *c = full_replacement;
                            upgraded_encrypted = true;
                            return true;
                        }
                        false
                    });
                    if upgraded_encrypted {
                        self.inbox.emit("room", &room, "", NET, None);
                        self.notify_decrypted(&room, &remote_id, mine, live && !me_read, m.created_at_ms);
                    }
                }
            } else {
                self.inbox.add_message(
                    NET,
                    NewMessage {
                        room: &room,
                        remote_id: &remote_id,
                        remote_sender: &m.sender_id,
                        mine,
                        ts: m.created_at_ms,
                        content,
                        status: "sent",
                        live: live && !me_read,
                    },
                );
                if self.inbox.event_of(&room, &remote_id).is_none() {
                    return Err(Error::Protocol("Could not store a Snapchat message."));
                }
            }

            // Record read / opened receipts so "Opened" status reflects reality.
            if me_read {
                self.inbox.read_elsewhere_upto(&room, m.created_at_ms);
            }
            for reader in m.read_by.iter().chain(m.released_by.iter()).filter(|r| *r != me) {
                self.inbox.receipt_forward(NET, &room, &Inbox::user_id(NET, reader), &remote_id, m.created_at_ms);
            }
            // One to one, a read time or watermark is the other person's even when they aren't named.
            if mine && one_to_one && other_released
                && let Some(peer) = peer_of(&self.inbox, &room) {
                    self.inbox.receipt_forward(NET, &room, &peer, &remote_id, m.created_at_ms);
                }

            // The message's reactions as Snapchat has them now: the new and changed ones, and
            // those taken back (the last one too) gone. A new one on a message already here was
            // made just now, however old the message: that is what its notification goes by.
            let here = reactions_here(&self.inbox, &room, &remote_id);
            let mut senders = Vec::with_capacity(m.reactions.len());
            for (who, emoji) in &m.reactions {
                let is_me = who == me;
                let sender = if is_me { ME.to_string() } else { Inbox::user_id(NET, who) };
                if here.get(&sender) != Some(emoji) {
                    let at = if live && existed { crate::inbox::now_ms() } else { m.created_at_ms };
                    self.inbox.react(NET, &room, &remote_id, if is_me { "" } else { who }, is_me, emoji, at);
                }
                senders.push(sender);
            }
            if here.keys().any(|s| !senders.contains(s)) {
                self.inbox.keep_reactions(&room, &remote_id, &senders);
            }
        }
        for (portal, uid, upto) in peers_read {
            let Some(room) = rooms.get(&portal) else { continue };
            if let Some((remote, ts)) = newest_upto(&self.inbox, room, upto) {
                self.inbox.receipt_forward(NET, room, &Inbox::user_id(NET, &uid), &remote, ts);
            }
        }
        for (portal, id) in page.deleted_messages {
            let room: Option<String> = self
                .inbox
                .db()
                .query_row(
                    "SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?",
                    params![NET, me, portal],
                    |r| r.get(0),
                )
                .optional()
                .map_err(database_error)?;
            if let Some(room) = room {
                // Use inbox.redact so Premium preserves deleted Snapchat messages in deleted_kept.
                for remote in stored_parts(&self.inbox, &room, id) {
                    self.inbox.redact(&room, &remote);
                }
            }
        }
        Ok(())
    }
}

fn stop_worker(run: &mut Run) {
    run.epoch = run.epoch.wrapping_add(1);
    if let Some(w) = run.worker.take() {
        w.abort();
    }
    run.state = "TRANSIENT_DISCONNECT";
}

pub struct Verified {
    account: Account,
    http: wreq::Client,
    access: Access,
    first: SyncPage,
}

impl Verified {
    /// The account the login is for.
    pub fn id(&self) -> &str {
        &self.account.id
    }
}

async fn feed(http: &wreq::Client, access: &Access, checkpoint: &Checkpoint) -> Result<SyncPage, Error> {
    if let Some((ts, id)) = &checkpoint.oldest {
        let cursor = checkpoint
            .cursor
            .as_deref()
            .ok_or(Error::Protocol("Missing Snapchat sync cursor."))?;
        let body = wire::query_request(&access.me, cursor, (*ts, id), 50).map_err(Error::Protocol)?;
        let raw = transport::rpc(http, access, Endpoint::OlderConversations, body).await?;
        return wire::decode_response_full(Method::QueryConversations, &raw, chat_text::decode_envelope)
            .map_err(Error::Protocol);
    }
    let versions = checkpoint.feed_versions();
    let body =
        wire::conversations_request(&access.me, checkpoint.cursor.as_deref(), &versions).map_err(Error::Protocol)?;
    let raw = transport::rpc(http, access, Endpoint::Feed, body).await?;
    wire::decode_response_full(Method::SyncConversations, &raw, chat_text::decode_envelope).map_err(Error::Protocol)
}

/// The Snapchat ID of a stored message. A message of several photos is stored as one message
/// per photo, the ones after the first as "<ID>#1", "<ID>#2"…: all are that Snapchat message.
pub(crate) fn message_id(remote: &str) -> Option<i64> {
    remote.split_once('#').map_or(remote, |(id, _)| id).parse().ok()
}

/// The stored messages of one Snapchat message: itself, then its other photos.
pub(crate) fn stored_parts(inbox: &Inbox, room: &str, id: i64) -> Vec<String> {
    let mut all = vec![id.to_string()];
    let db = inbox.db();
    if let Ok(mut st) = db.prepare("SELECT remote_id FROM rs_message WHERE room_id=? AND remote_id GLOB ?")
        && let Ok(rows) = st.query_map(params![room, format!("{id}#*")], |r| r.get::<_, String>(0))
    {
        all.extend(rows.flatten());
    }
    all
}

/// One message per photo of a message that holds several, with its place: the first carries
/// what is said about the whole message (its reactions, the message it answers).
fn split_gallery(m: wire::ChatMessage) -> Vec<(usize, wire::ChatMessage)> {
    let ChatBody::Gallery(bodies) = m.body else { return vec![(0, m)] };
    let part = |(n, body): (usize, ChatBody)| {
        let first = n == 0;
        let of_first = wire::ChatMessage {
            conversation_id: m.conversation_id.clone(),
            id: m.id,
            sender_id: m.sender_id.clone(),
            created_at_ms: m.created_at_ms,
            read_at_ms: m.read_at_ms,
            body,
            read_by: m.read_by.clone(),
            released_by: m.released_by.clone(),
            saved_by: m.saved_by.clone(),
            quoted_message_id: m.quoted_message_id.filter(|_| first),
            reactions: if first { m.reactions.clone() } else { vec![] },
        };
        (n, of_first)
    };
    bodies.into_iter().enumerate().map(part).collect()
}

/// Pages read at most to fill a hole when a chat opens.
const HOLE_PAGES: usize = 12;

/// "snap.covered." held ranges whose windows each missed a message (see `query_window_request`):
/// read again from the latest ones, those are found.
fn covered_key(room: &str) -> String {
    format!("snap.covered2.{room}")
}

fn covered_of(inbox: &Inbox, room: &str) -> coverage::Covered {
    inbox.setting(&covered_key(room)).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn room_of(inbox: &Inbox, me: &str, portal: &str) -> Option<String> {
    inbox
        .db()
        .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", params![NET, me, portal], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
}

/// The newest "Sticker" line below a message ID, and where to go on from once the 60 messages
/// from it down were read (a little less: some may have gone since).
fn lines_below(inbox: &Inbox, room: &str, below: i64) -> Option<(i64, i64)> {
    let newest: i64 = inbox
        .db()
        .query_row(
            "SELECT MAX(CAST(m.remote_id AS INTEGER)) FROM rs_message m JOIN event e ON e.event_id=m.event_id
              WHERE m.room_id=?1 AND m.remote_id GLOB '[0-9]*' AND CAST(m.remote_id AS INTEGER)<?2 AND e.redacted=0
                AND json_extract(e.content, '$.msgtype')='m.notice' AND json_extract(e.content, '$.body')='Sticker'",
            params![room, below],
            |r| r.get::<_, Option<i64>>(0),
        )
        .ok()
        .flatten()?;
    Some((newest, newest - 50))
}

/// The other person of a one-to-one chat.
fn peer_of(inbox: &Inbox, room: &str) -> Option<String> {
    inbox
        .db()
        .query_row("SELECT user_id FROM member WHERE room_id=? AND user_id!=? LIMIT 1", params![room, ME], |r| r.get(0))
        .optional()
        .ok()
        .flatten()
}

/// The other person of a chat, when it is known to be with one person only.
fn one_to_one_peer(inbox: &Inbox, me: &str, portal: &str) -> Option<[u8; 16]> {
    let room = room_of(inbox, me, portal).filter(|room| inbox.is_dm(room))?;
    let others: Vec<String> = {
        let db = inbox.db();
        let mut st = db.prepare("SELECT user_id FROM member WHERE room_id=? AND user_id!=?").ok()?;
        st.query_map(params![room, ME], |r| r.get(0)).ok()?.collect::<rusqlite::Result<_>>().ok()?
    };
    let [other] = others.as_slice() else { return None };
    let id = other.strip_prefix("@snapchat_")?.split(':').next()?;
    wire::raw_id(id).ok()
}

/// The reactions kept on a message: sender, emoji.
fn reactions_here(inbox: &Inbox, room: &str, remote_id: &str) -> HashMap<String, String> {
    let Some(target) = inbox.event_of(room, remote_id) else { return HashMap::new() };
    let db = inbox.db();
    let Ok(mut st) = db.prepare_cached("SELECT sender, key FROM reaction WHERE target=?") else { return HashMap::new() };
    st.query_map([target], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
}

/// The newest message at or below a read watermark (its ID and time).
fn newest_upto(inbox: &Inbox, room: &str, watermark: i64) -> Option<(String, i64)> {
    inbox
        .db()
        .query_row(
            "SELECT m.remote_id, e.ts FROM rs_message m JOIN event e ON e.event_id=m.event_id
              WHERE m.room_id=?1 AND m.remote_id GLOB '[0-9]*' AND CAST(m.remote_id AS INTEGER)<=?2
              ORDER BY e.ts DESC LIMIT 1",
            params![room, watermark],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten()
}

/// Shows that someone has a chat open or types in it. Snapchat renews it while it lasts: without
/// news it is over after a while (`seen` numbers each person's news, to know the last).
fn show_presence(inbox: &Arc<Inbox>, me: &str, seen: &Arc<Mutex<HashMap<(String, String), u64>>>, p: presence::Presence) {
    if p.user == me.to_ascii_lowercase() {
        return;
    }
    let Some(room) = room_of(inbox, me, &p.conversation) else { return };
    let dm = inbox.db().query_row("SELECT is_dm FROM room WHERE room_id=?", [&room], |r| r.get::<_, bool>(0)).unwrap_or(false);
    let (timeout, kind) = match p.typing {
        presence::Typing::No => (0, "text"),
        presence::Typing::Text => (presence::EXPIRES_MS, "text"),
        presence::Typing::VoiceNote => (presence::EXPIRES_MS, "recording_media"),
    };
    inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": Inbox::user_id(NET, &p.user), "timeout_ms": timeout, "type": kind })));
    if !dm {
        return;
    }
    let who = (room.clone(), p.user);
    let turn = {
        let mut seen = seen.lock().unwrap_or_else(|e| e.into_inner());
        let n = seen.entry(who.clone()).or_default();
        *n += 1;
        *n
    };
    inbox.set_presence(&room, p.here, 0);
    if p.here {
        let (inbox, seen) = (inbox.clone(), seen.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(presence::EXPIRES_MS)).await;
            if seen.lock().unwrap_or_else(|e| e.into_inner()).get(&who) == Some(&turn) {
                inbox.set_presence(&room, false, 0);
            }
        });
    }
}

/// The user's read watermark (a message ID) moved on another device: the chat is read here up
/// to the newest message at or below it.
fn read_upto_message(inbox: &Inbox, room: &str, watermark: i64) {
    let ts: Option<i64> = inbox
        .db()
        .query_row(
            "SELECT MAX(e.ts) FROM rs_message m JOIN event e ON e.event_id=m.event_id
              WHERE m.room_id=?1 AND m.remote_id GLOB '[0-9]*' AND CAST(m.remote_id AS INTEGER)<=?2",
            params![room, watermark],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    if let Some(ts) = ts {
        inbox.read_elsewhere_upto(room, ts);
    }
}

impl crate::accounts::Account for Arc<Snap> {
    fn slot(&self) -> u32 {
        self.slot
    }
    fn login_id(&self) -> Option<String> {
        self.account().map(|(id, _)| id)
    }
    fn is_paired(&self) -> bool {
        self.account().is_some()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn web_identity_is_not_reclaimed_by_a_sync() {
        assert!(super::registration_needed(0, false));
        assert!(!super::registration_needed(0, true));
        assert!(!super::registration_needed(1, false));
        assert!(!super::registration_needed(1, true));
        assert!(super::historical_message(99, 100));
        for at in [-1, 0, 100, 101] {
            assert!(!super::historical_message(at, 100));
        }
    }
    fn feed_page(chats: &[(&str, i64)], incomplete: bool, marker: Option<(i64, &str)>) -> super::wire::SyncPage {
        let mut page = super::wire::SyncPage::default();
        for (id, ts) in chats {
            page.conversations.push(super::wire::Conversation { id: (*id).into(), last_event_ms: Some(*ts), ..Default::default() });
        }
        page.incomplete = incomplete;
        page.last_conversation = marker.map(|(t, id)| (t, id.to_string()));
        page
    }

    /// Snapchat's sync gives the newest chats only, "complete" as a sync: the older ones must
    /// still be asked for, from the oldest of that first page, down to the last older page.
    #[test]
    fn the_feed_is_walked_down_to_its_oldest_chat_after_a_complete_first_page() {
        use super::feed_next;
        let a = "aaaaaaaa-0000-4000-8000-000000000001";
        let b = "aaaaaaaa-0000-4000-8000-000000000002";
        let c = "aaaaaaaa-0000-4000-8000-000000000003";
        // First page, complete, no marker given: the walk starts from its oldest chat.
        let first = feed_page(&[(a, 300), (b, 100), (c, 200)], false, None);
        assert_eq!(feed_next(None, false, &first), (Some((100, b.into())), false));
        // The marker Snapchat gives wins over the one worked out.
        let given = feed_page(&[(a, 300)], false, Some((250, c)));
        assert_eq!(feed_next(None, false, &given), (Some((250, c.into())), false));
        // An older page with more after it: on from its marker, or its oldest chat.
        let prev = (100, b.to_string());
        assert_eq!(feed_next(Some(&prev), false, &feed_page(&[(c, 90), (a, 50)], true, None)), (Some((50, a.into())), false));
        // Snapchat says there are no more: done.
        assert_eq!(feed_next(Some(&prev), false, &feed_page(&[(c, 90)], false, None)), (None, true));
        // An empty page or a marker that doesn't move back ends the walk instead of asking the
        // same page again forever (which stopped the whole sync before).
        assert_eq!(feed_next(Some(&prev), false, &feed_page(&[], true, None)), (None, true));
        assert_eq!(feed_next(Some(&prev), false, &feed_page(&[], true, Some((100, b)))), (None, true));
        assert_eq!(feed_next(Some(&prev), false, &feed_page(&[], true, Some((150, c)))), (None, true));
        // Walked already: a complete sync asks nothing more; a reset walks again.
        assert_eq!(feed_next(None, true, &first), (None, true));
        let mut reset = first;
        reset.reset_feed = true;
        assert_eq!(feed_next(None, true, &reset), (Some((100, b.into())), false));
        // An empty feed has nothing older.
        assert_eq!(feed_next(None, false, &feed_page(&[], false, None)), (None, true));
        // An incomplete sync page is paged on as before, walked or not.
        assert_eq!(feed_next(None, true, &feed_page(&[(a, 300)], true, Some((300, a)))), (Some((300, a.into())), true));
    }

    /// A checkpoint saved by an earlier version (no `walked`) reads the feed again from its first
    /// page, as at login (no versions sent), keeping the chats' versions for their deltas.
    #[test]
    fn an_earlier_checkpoint_reads_the_feed_again_once() {
        let room = "aaaaaaaa-0000-4000-8000-000000000001";
        let saved = format!(r#"{{"cursor":[1,2,3],"versions":{{"{room}":7}}}}"#);
        let old: super::Checkpoint = serde_json::from_str(&saved).unwrap();
        assert!(!old.walked);
        assert_eq!(old.feed_versions(), [(room, 7)]);
        let resumed = old.resume();
        assert!(resumed.cursor.is_none());
        assert_eq!(resumed.versions.get(room), Some(&7));
        assert!(resumed.feed_versions().is_empty());
        // Walked, or in the middle of the walk: left as it is.
        let walked = super::Checkpoint { cursor: Some(vec![1]), walked: true, ..Default::default() }.resume();
        assert!(walked.cursor.is_some());
        // Interrupted, a walk isn't done: it goes on from where it was at the next start.
        let mut cut = super::Checkpoint { cursor: Some(vec![1]), oldest: Some((5, room.into())), ..Default::default() };
        cut.stall();
        assert!(cut.oldest.is_none() && cut.walked);
        let saved: super::Checkpoint = serde_json::from_str(&serde_json::to_string(&cut).unwrap()).unwrap();
        let again = saved.resume();
        assert_eq!((again.oldest, again.stalled), (Some((5, room.into())), None));
        let paging = super::Checkpoint { cursor: Some(vec![1]), oldest: Some((5, room.into())), ..Default::default() }.resume();
        assert!(paging.cursor.is_some());
    }

    /// Re-encryption goes at the version given (the one the sync just read), per chat, ten
    /// messages at most per request, each message only when due.
    #[test]
    fn re_encryption_is_asked_at_the_version_given() {
        let mut asked = std::collections::HashMap::new();
        let pending: Vec<(String, i64)> = (1..=12).rev().map(|n| ("a".to_string(), n)).chain([("b".to_string(), 4), ("a".to_string(), 3)]).collect();
        let plan = super::reencrypt_plan(pending, &mut asked, 0, |p| if p == "a" { 41 } else { 9 });
        assert_eq!(plan.len(), 2);
        assert_eq!((plan[0].0.as_str(), plan[0].1), ("a", 41));
        assert_eq!(plan[0].2, [(1..=10).collect::<Vec<i64>>(), vec![11, 12]]);
        assert_eq!((plan[1].0.as_str(), plan[1].1, plan[1].2.clone()), ("b", 9, vec![vec![4]]));
        // Asked a moment ago: not again yet.
        assert!(super::reencrypt_plan(vec![("b".into(), 4)], &mut asked, 1000, |_| 1).is_empty());
    }

    #[test]
    fn a_message_is_asked_for_again_three_times_at_most_ten_minutes_apart() {
        use super::reencrypt_due;
        let min = 60 * 1000;
        assert!(reencrypt_due(None, 0));
        assert!(!reencrypt_due(Some((0, 1)), 9 * min));
        assert!(reencrypt_due(Some((0, 1)), 10 * min));
        assert!(reencrypt_due(Some((0, 2)), 10 * min));
        // The third ask was the last, however long ago.
        assert!(!reencrypt_due(Some((0, 3)), 1000 * min));
    }

    #[test]
    fn the_key_is_in_doubt_after_late_unreadable_messages_in_two_chats() {
        use super::{key_maybe_gone, sent_after_key};
        let min = 60 * 1000;
        // Sent before the key, or while senders still learn it: not a sign.
        assert!(!sent_after_key(10 * min, 0));
        assert!(!sent_after_key(20 * min, 1));
        assert!(!sent_after_key(30 * min, 1));
        assert!(sent_after_key(31 * min + 2, 1));
        let late = |v: &[(&str, i64)]| v.iter().map(|(c, m)| (c.to_string(), *m)).collect::<std::collections::BTreeSet<_>>();
        // One chat alone (a person whose Snapchat doesn't encrypt for web keys): never.
        assert!(!key_maybe_gone(&late(&[("a", 1), ("a", 2), ("a", 3), ("a", 4)])));
        assert!(!key_maybe_gone(&late(&[("a", 1), ("b", 2)])));
        assert!(key_maybe_gone(&late(&[("a", 1), ("a", 2), ("b", 3)])));
    }

    #[test]
    fn a_failing_chat_is_tried_a_few_times_then_left() {
        let room = super::PendingRoom { peer: None, version: Some(3), fails: 0 };
        let mut r = room.clone();
        for _ in 1..super::ROOM_TRIES {
            r = super::after_failure(&r).expect("tried again");
        }
        assert_eq!(r.fails, super::ROOM_TRIES - 1);
        assert!(super::after_failure(&r).is_none(), "left after the last try");
        // A batch's chats that its answer doesn't mention count as failed.
        let mut page = super::wire::SyncPage::default();
        page.conversations.push(super::wire::Conversation { id: "a".into(), ..Default::default() });
        page.failed_rooms.push(("b".into(), true));
        assert_eq!(super::unanswered_rooms(&page, ["a", "b", "c"].into_iter()), ["c".to_string()]);
    }

    use super::*;
    use crate::inbox::ChangeListener;

    struct Silent;
    impl ChangeListener for Silent {
        fn on_change(&self, _: String) {}
    }
    /// One key per installation and account: logged out and in again, the account finds its own.
    #[test]
    fn an_account_logged_in_again_keeps_its_key() {
        let dir = std::env::temp_dir().join(format!("mosaik-snap-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let open = || Snap::new(Arc::new(Inbox::in_memory(Arc::new(Silent)).unwrap()), dir.clone(), 0);
        let (ana, bob) = ("aabbccdd-0000-4000-8000-000000000002", "aabbccdd-0000-4000-8000-000000000003");
        let enter = |snap: &Snap, who: &str| {
            snap.take_kept_key(who);
            snap.run.lock().unwrap().account = Some(Account { id: who.into(), cookies: String::new() });
        };
        let key = |snap: &Snap| {
            let id = snap.fidelius_snapshot().unwrap();
            (*id.primary_key_id(), id.registered_at_ms)
        };
        let snap = open();
        enter(&snap, ana);
        snap.registered(snap.fidelius_snapshot().unwrap(), 5);
        snap.fidelius_snapshot().unwrap().groups.lock().unwrap().current.insert([1; 16], 1);
        let hers = key(&snap);
        // Terms she still had to accept: not the next account's to answer for.
        snap.inbox.set_setting(&snap.terms_setting(), r#"{"version":7,"text":"x"}"#);
        assert!(snap.terms_wanted());
        snap.logout(ana).unwrap();
        assert!(!snap.terms_wanted());
        assert!(!dir.join("snapchat-fidelius.json").exists());

        // Someone else: a key of their own, not registered yet.
        enter(&snap, bob);
        assert_ne!(key(&snap).0, hers.0);
        assert_eq!(key(&snap).1, 0);
        snap.logout(bob).unwrap();
        // Her again, after a restart too: the same key, already registered.
        let snap = open();
        enter(&snap, ana);
        assert_eq!(key(&snap), hers);
        assert!(snap.fidelius_snapshot().unwrap().groups.lock().unwrap().current.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn a_chat_opened_here_is_the_one_snapchat_will_name() {
        let b = test_bridge();
        let (me, ana) = ("aabbccdd-0000-4000-8000-000000000001", "aabbccdd-0000-4000-8000-000000000002");
        assert!(b.open_dm(ana).is_err(), "no account");
        b.run.lock().unwrap().account = Some(Account { id: me.into(), cookies: String::new() });
        let friend = contacts::PublicName { id: ana.into(), name: "Ana".into(), avatar: String::new(), username: "ana.b".into() };
        *b.friend_list.lock().unwrap() = Some((Instant::now(), vec![friend]));
        let room = b.open_dm(ana).unwrap();
        assert_eq!(b.open_dm(ana).unwrap(), room);
        let portal = one_to_one_id(me, ana).unwrap();
        assert_eq!(one_to_one_peer(&b.inbox, me, &portal), wire::raw_id(ana).ok(), "encrypted for this person");
        let name: String = b.inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(name, "Ana");
        assert!(b.open_dm(me).is_err() && b.open_dm("ana").is_err());
    }
    fn test_bridge() -> Arc<Snap> {
        Snap::new(
            Arc::new(Inbox::in_memory(Arc::new(Silent)).unwrap()),
            PathBuf::from("/dev/null"),
            0,
        )
    }

    /// Each account names its own browser, kept under its own setting: the first one keeps
    /// "snap.browser", slot n uses "snap#n.browser".
    #[test]
    fn paused_snap_blocks_direct_requests_without_forgetting_the_account() {
        let inbox = Arc::new(Inbox::in_memory(Arc::new(Silent)).unwrap());
        // A slot of its own: the browser of a slot is cached for every test.
        let snap = Snap::new(inbox.clone(), PathBuf::from("/dev/null"), 9);
        inbox.set_setting("paused", r#"["telegram","snapchat"]"#);
        assert!(snap.http().is_err());
        inbox.set_setting("paused", r#"["telegram"]"#);
        assert!(!snap.paused());
    }

    #[test]
    fn each_account_keeps_its_own_browser() {
        use crate::client_id::{Browser, CHROME_MAJOR, Platform, known_browser};
        assert_eq!(transport::browser_key(0), "snap.browser");
        assert_eq!(transport::browser_key(7), "snap#7.browser");
        let inbox = Arc::new(Inbox::in_memory(Arc::new(Silent)).unwrap());
        let saved = format!("windows/{}", CHROME_MAJOR + 3);
        inbox.set_setting("snap#7.browser", &saved);
        let seventh = Snap::new(inbox.clone(), PathBuf::from("/dev/null"), 7);
        assert_eq!(seventh.browser().encode(), saved);
        // A new account gets one of its own, saved with it, and not the other's.
        let eighth = Snap::new(inbox.clone(), PathBuf::from("/dev/null"), 8);
        assert_eq!(eighth.browser(), Browser::current(Platform::Linux));
        assert_eq!(inbox.setting("snap#8.browser"), Some(eighth.browser().encode()));
        assert_ne!(seventh.browser(), eighth.browser());
        // The first account reads the key it always had.
        let first = Snap::new(inbox.clone(), PathBuf::from("/dev/null"), 0);
        assert_eq!(first.browser(), known_browser("snap.browser", Platform::Linux));
        // What the messaging service is told follows the account's browser.
        assert_ne!(
            crate::client_id::snapchat_client_ua(seventh.browser()),
            crate::client_id::snapchat_client_ua(eighth.browser())
        );
        // The stand-in for accounts no longer here keeps nothing.
        let gone = Snap::new(inbox.clone(), PathBuf::from("/dev/null"), u32::MAX);
        assert_eq!(gone.browser(), Browser::current(Platform::Linux));
        assert_eq!(inbox.setting(&transport::browser_key(u32::MAX)), None);
    }

    /// Messages are encrypted for devices only when asked, in a chat known to be with one person.
    #[test]
    fn only_one_to_one_chats_are_encrypted_and_only_when_asked() {
        const ANA: &str = "aabbccdd-0000-4000-8000-000000000002";
        let b = test_bridge();
        assert_eq!(b.encrypts_sends(), ENCRYPT_SENDS);
        for (said, on) in [("1", true), ("0", false)] {
            b.inbox.set_setting("snap.encrypt_sends", said);
            assert_eq!(b.encrypts_sends(), on);
            assert!(!b.encrypts_group_sends(), "groups have their own switch");
        }
        let peer = |portal: &str, dm: bool, others: &[&str]| {
            let (room, _) = b.inbox.room_for(NET, "me", portal, dm, "");
            for id in others {
                b.inbox.set_member(&room, &Inbox::user_id(NET, id), "", "");
            }
            b.inbox.set_member(&room, ME, "", "");
            one_to_one_peer(&b.inbox, "me", portal)
        };
        assert_eq!(peer("one", true, &[ANA]), wire::raw_id(ANA).ok());
        assert_eq!(peer("group", false, &[ANA]), None);
        assert_eq!(peer("two", true, &[ANA, "aabbccdd-0000-4000-8000-000000000003"]), None);
        assert_eq!(peer("unknown", true, &[]), None);
        assert_eq!(one_to_one_peer(&b.inbox, "me", "not here"), None);
    }

    /// The chat read on the phone: its read watermark (a message ID) reads the chat here up to
    /// the newest message at or below it.
    #[test]
    fn a_watermark_from_the_phone_reads_the_chat_up_to_there() {
        let inbox = Inbox::in_memory(Arc::new(Silent)).unwrap();
        let (room, _) = inbox.room_for(NET, "me", "conv", true, "A");
        for (id, ts) in [("301", 100), ("302", 200), ("303", 300)] {
            inbox.add_message(
                NET,
                crate::inbox::NewMessage { room: &room, remote_id: id, remote_sender: "peer", mine: false, ts, content: json!({ "msgtype": "m.text", "body": "x" }), status: "", live: true },
            );
        }
        let state = || inbox.db().query_row("SELECT unread, read_upto_ts FROM room WHERE room_id=?", [&room], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).unwrap();
        assert_eq!(state().0, 3);
        read_upto_message(&inbox, &room, 302);
        assert_eq!(state(), (1, 200));
        // A watermark below every message known here reads nothing.
        read_upto_message(&inbox, &room, 5);
        assert_eq!(state(), (1, 200));
        read_upto_message(&inbox, &room, 9_999);
        assert_eq!(state(), (0, 300));
    }

    #[test]
    fn texts_stay_in_their_account_and_tombstones_remove_the_body() {
        let bridge = test_bridge();
        let page = || SyncPage {
            messages: vec![wire::ChatMessage {
                conversation_id: "group".into(),
                sender_id: "sender".into(),
                id: 301,
                created_at_ms: 10,
                read_at_ms: 0,
                body: ChatBody::Text("bonjour".into()),
                read_by: vec![],
                released_by: vec![],
                saved_by: vec![],
                quoted_message_id: None,
                reactions: vec![],
            }],
            ..Default::default()
        };
        bridge
            .inbox
            .db()
            .execute_batch(
                "CREATE TRIGGER fail_snap_write BEFORE INSERT ON event BEGIN SELECT RAISE(ABORT, 'test'); END;",
            )
            .unwrap();
        assert!(bridge.apply("first", page(), true).is_err());
        assert_eq!(
            bridge
                .inbox
                .db()
                .query_row("SELECT count(*) FROM rs_message", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        bridge.inbox.db().execute_batch("DROP TRIGGER fail_snap_write").unwrap();
        bridge.apply("first", page(), true).unwrap();
        bridge.apply("first", page(), true).unwrap();
        bridge.apply("second", page(), false).unwrap();
        bridge
            .apply(
                "first",
                SyncPage {
                    deleted_messages: vec![("group".into(), 301)],
                    ..Default::default()
                },
                true,
            )
            .unwrap();
        bridge.apply("first", page(), true).unwrap();
        bridge
            .apply(
                "third",
                SyncPage {
                    deleted_messages: vec![("group".into(), 301)],
                    ..Default::default()
                },
                false,
            )
            .unwrap();
        bridge.apply("third", page(), false).unwrap();
        let db = bridge.inbox.db();
        let rows: Vec<(String, String, bool)> = db
            .prepare("SELECT login_id,content,redacted FROM room JOIN event USING (room_id) ORDER BY login_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], ("first".to_owned(), "{}".to_owned(), true));
        assert!(rows[1].1.contains("bonjour") && !rows[1].2);
    }

    fn message(id: i64, sender: &str, body: ChatBody) -> wire::ChatMessage {
        wire::ChatMessage {
            conversation_id: "c".into(),
            sender_id: sender.into(),
            id,
            created_at_ms: id * 1000,
            read_at_ms: 0,
            body,
            read_by: vec![],
            released_by: vec![],
            saved_by: vec![],
            quoted_message_id: None,
            reactions: vec![],
        }
    }

    fn with(messages: Vec<wire::ChatMessage>, watermarks: Vec<(String, i64)>) -> SyncPage {
        let c = wire::Conversation { id: "c".into(), participants: vec!["me".into(), "ana".into()], is_group: Some(false), watermarks, ..Default::default() };
        SyncPage { conversations: vec![c], messages, ..Default::default() }
    }

    fn read_by_ana(b: &Snap, room: &str) -> Option<i64> {
        b.inbox
            .db()
            .query_row("SELECT e.ts FROM receipt r JOIN event e ON e.event_id=r.event_id WHERE r.room_id=? AND r.user_id=?", params![room, Inbox::user_id(NET, "ana")], |r| r.get(0))
            .optional()
            .unwrap()
    }

    /// Two photos sent as one message: two photos here, one message for Snapchat.
    #[test]
    fn a_message_of_several_photos_shows_them_all() {
        let b = test_bridge();
        let photo = |id: &str| ChatBody::Media { content_id: id.into(), location_id: 0, key: vec![1; 32], iv: vec![2; 16], is_video: false, width: 9, height: 16 };
        let page = |saved: bool| {
            let mut m = message(20, "ana", ChatBody::Gallery(vec![photo("one"), photo("two")]));
            m.reactions = vec![("ana".into(), "🔥".into())];
            m.saved_by = if saved { vec!["me".into()] } else { vec![] };
            with(vec![m], vec![])
        };
        b.apply("me", page(false), true).unwrap();
        b.apply("me", page(true), true).unwrap(); // again: no copy, both saved
        let room = room_of(&b.inbox, "me", "c").unwrap();
        let rows = || -> Vec<(String, String, bool, bool)> {
            let db = b.inbox.db();
            let mut st = db
                .prepare("SELECT m.remote_id, COALESCE(json_extract(s.source, '$.snap_bolt'), ''), COALESCE(json_extract(e.content, '$.\"com.omnichat.snap\".saved_me'), 0), e.redacted
                          FROM rs_message m JOIN event e ON e.event_id=m.event_id LEFT JOIN rs_media s ON s.uri=json_extract(e.content, '$.url')
                          WHERE m.room_id=? AND e.type='m.room.message' ORDER BY e.rowid")
                .unwrap();
            st.query_map([&room], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(rows(), [("20".to_string(), "one".to_string(), true, false), ("20#1".to_string(), "two".to_string(), true, false)]);
        assert_eq!(reactions_here(&b.inbox, &room, "20").len(), 1);
        assert!(reactions_here(&b.inbox, &room, "20#1").is_empty());
        let unread: i64 = b.inbox.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(unread, 1, "one message, counted once");
        assert_eq!((message_id("20"), message_id("20#1"), message_id("pending-x")), (Some(20), Some(20), None));
        // Deleted on Snapchat: every photo goes.
        b.apply("me", SyncPage { deleted_messages: vec![("c".into(), 20)], ..Default::default() }, true).unwrap();
        assert!(rows().iter().all(|r| r.3));
    }

    /// "Seen" under our texts: Snapchat gives how far the other person read, not each message.
    #[test]
    fn a_text_is_seen_once_the_other_persons_watermark_reaches_it() {
        let b = test_bridge();
        let mine = |id| message(id, "me", ChatBody::Text("salut".into()));
        b.apply("me", with(vec![mine(10), mine(11)], vec![("ana".into(), 10)]), true).unwrap();
        let room = room_of(&b.inbox, "me", "c").unwrap();
        assert_eq!(read_by_ana(&b, &room), Some(10_000), "11 isn't read yet");
        // The watermark moves alone, with no new message.
        b.apply("me", with(vec![], vec![("ana".into(), 11)]), true).unwrap();
        assert_eq!(read_by_ana(&b, &room), Some(11_000));
        // Older messages read again from Snapchat (scrolling up) never take it back.
        let mut old = mine(3);
        old.read_by = vec!["ana".into()];
        b.apply("me", with(vec![old], vec![]), false).unwrap();
        assert_eq!(read_by_ana(&b, &room), Some(11_000));
    }

    #[test]
    fn reactions_come_change_and_go() {
        let b = test_bridge();
        let reacted = |r: &[(&str, &str)]| {
            let mut m = message(5, "me", ChatBody::Text("salut".into()));
            m.reactions = r.iter().map(|(w, e)| (w.to_string(), e.to_string())).collect();
            with(vec![m], vec![])
        };
        b.apply("me", reacted(&[]), true).unwrap();
        let room = room_of(&b.inbox, "me", "c").unwrap();
        let ana = Inbox::user_id(NET, "ana");
        b.apply("me", reacted(&[("ana", "🦄"), ("me", "🔥")]), true).unwrap();
        let here = reactions_here(&b.inbox, &room, "5");
        assert_eq!((here.get(&ana).map(String::as_str), here.get(ME).map(String::as_str)), (Some("🦄"), Some("🔥")));
        b.apply("me", reacted(&[("ana", "😘")]), true).unwrap();
        let here = reactions_here(&b.inbox, &room, "5");
        assert_eq!((here.len(), here.get(&ana).map(String::as_str)), (1, Some("😘")));
        // The last one taken back.
        b.apply("me", reacted(&[]), true).unwrap();
        assert!(reactions_here(&b.inbox, &room, "5").is_empty());
    }

    /// "Sticker" written by an earlier version becomes the sticker when Snapchat gives it again.
    #[test]
    fn a_line_of_an_earlier_version_becomes_the_sticker() {
        let b = test_bridge();
        b.apply("me", with(vec![message(5, "ana", ChatBody::Status("Sticker".into()))], vec![]), false).unwrap();
        let url = "https://cf-st.sc-cdn.net/3d/render/1-2-v1.webp?scale=1&ua=2";
        let sticker = ChatBody::Sticker { content_id: url.into(), location_id: 0, key: vec![], iv: vec![], width: 0, height: 0 };
        b.apply("me", with(vec![message(5, "ana", sticker)], vec![]), false).unwrap();
        let content: String = b.inbox.db().query_row("SELECT content FROM event", [], |r| r.get(0)).unwrap();
        assert!(content.contains("m.sticker") && content.contains("\"url\""), "{content}");
        // The lines left are asked for again, newest first, each once.
        let line = |id| message(id, "ana", ChatBody::Status("Sticker".into()));
        b.apply("me", with(vec![line(6), line(300)], vec![]), false).unwrap();
        let room = room_of(&b.inbox, "me", "c").unwrap();
        assert_eq!(lines_below(&b.inbox, &room, i64::MAX), Some((300, 250)));
        assert_eq!(lines_below(&b.inbox, &room, 250), Some((6, -44)));
        assert_eq!(lines_below(&b.inbox, &room, -44), None, "5 is a sticker now");
    }

    #[tokio::test]
    async fn presence_shows_who_is_here_and_types() {
        let b = test_bridge();
        b.apply("me", with(vec![message(1, "ana", ChatBody::Text("salut".into()))], vec![]), false).unwrap();
        let room = room_of(&b.inbox, "me", "c").unwrap();
        let seen = Arc::default();
        let p = |here| presence::Presence { conversation: "c".into(), user: "ana".into(), here, typing: presence::Typing::No };
        show_presence(&b.inbox, "me", &seen, p(true));
        assert_eq!(b.inbox.presence(&room)["online"], json!(true));
        // Our own session elsewhere says nothing of the other person.
        show_presence(&b.inbox, "ME", &seen, presence::Presence { user: "me".into(), ..p(false) });
        assert_eq!(b.inbox.presence(&room)["online"], json!(true));
        show_presence(&b.inbox, "me", &seen, p(false));
        assert_eq!(b.inbox.presence(&room)["online"], json!(false));
    }

    /// A received Snap watched here: open, close, a sync that says "opened", then its replay.
    /// The replay must stay offered after that sync and be sent as a replay (field 13), once.
    #[test]
    fn a_snap_opened_here_keeps_its_one_replay_across_a_sync() {
        use crate::engine_wa::view_once_allowed;
        let bridge = test_bridge();
        let snap = |read_by: Vec<String>, saved_by: Vec<String>| SyncPage {
            messages: vec![wire::ChatMessage {
                conversation_id: "chat".into(),
                sender_id: "friend".into(),
                id: 501,
                created_at_ms: 10,
                read_at_ms: 0,
                body: ChatBody::Snap {
                    content_id: "content".into(),
                    location_id: 1,
                    key: vec![1; 32],
                    iv: vec![2; 16],
                    is_video: false,
                    has_audio: false,
                    duration_ms: 0,
                    width: 0,
                    height: 0,
                    viewable: true,
                    save_policy: 1,
                    timer_secs: Some(5),
                },
                read_by,
                released_by: vec![],
                saved_by,
                quoted_message_id: None,
                reactions: vec![],
            }],
            ..Default::default()
        };
        let state = |bridge: &Snap| -> (String, Value) {
            let (ev, content): (String, String) = bridge
                .inbox
                .db()
                .query_row("SELECT event_id, content FROM event WHERE type='m.room.message'", [], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            (ev, serde_json::from_str(&content).unwrap())
        };
        bridge.apply("me", snap(vec![], vec![]), true).unwrap();
        let (ev, c) = state(&bridge);
        let vo = c["com.omnichat.view_once"].as_str();
        assert_eq!(vo, Some("replayed"));
        assert_eq!(view_once_allowed(vo, false), 2);
        // First view: Snapchat is told it was opened.
        assert_eq!(view_update(0), Some(UpdateKind::Read));
        bridge.inbox.set_setting(&format!("vo:{ev}"), "1");
        // Snapchat's sync now lists it as opened by me: the replay is still offered here.
        bridge.apply("me", snap(vec!["me".into()], vec![]), true).unwrap();
        let (_, c) = state(&bridge);
        let vo = c["com.omnichat.view_once"].as_str();
        assert_eq!(vo, Some("replayed"));
        assert_eq!(c["com.omnichat.snap"]["can_replay"], json!(true));
        assert_eq!(c["com.omnichat.snap"]["opened"], json!(true));
        assert_eq!(view_once_allowed(vo, false), 2);
        // Second view: sent as the replay, never as a second open.
        assert_eq!(view_update(1), Some(UpdateKind::Replay));
        bridge.inbox.set_setting(&format!("vo:{ev}"), "2");
        // Replay used: the next sync leaves it opened, nothing more is sent.
        bridge.apply("me", snap(vec!["me".into()], vec![]), true).unwrap();
        let (_, c) = state(&bridge);
        assert_eq!(c["com.omnichat.view_once"].as_str(), Some("opened"));
        assert_eq!(view_update(2), None);
        assert!(!replay_still_open(0, Some("opened")));
        assert!(!replay_still_open(1, Some("replayed")));
    }

    /// A chat of the feed whose only messages are hidden (a call, a member added) keeps the
    /// feed's time: it used to be put back to none, and a chat without a time is listed nowhere.
    #[test]
    fn a_chat_with_only_hidden_messages_keeps_its_feed_time() {
        let bridge = test_bridge();
        let msg = |id: i64, ts: i64, body: ChatBody| wire::ChatMessage {
            conversation_id: "calls".into(),
            sender_id: "friend".into(),
            id,
            created_at_ms: ts,
            read_at_ms: 0,
            body,
            read_by: vec![],
            released_by: vec![],
            saved_by: vec![],
            quoted_message_id: None,
            reactions: vec![],
        };
        let page = |messages| SyncPage {
            conversations: vec![wire::Conversation { id: "calls".into(), participants: vec!["me".into(), "friend".into()], is_group: Some(false), last_event_ms: Some(5_000), ..Default::default() }],
            messages,
            ..Default::default()
        };
        let last_ts = |bridge: &Snap| -> i64 { bridge.inbox.db().query_row("SELECT last_ts FROM room WHERE portal_id='calls'", [], |r| r.get(0)).unwrap() };
        bridge.apply("me", page(vec![msg(701, 4_000, ChatBody::Hidden("call"))]), true).unwrap();
        assert_eq!(last_ts(&bridge), 5_000);
        // Its first real message owns the chat's time, as before.
        bridge.apply("me", page(vec![msg(702, 4_500, ChatBody::Text("salut".into()))]), true).unwrap();
        assert_eq!(last_ts(&bridge), 4_500);
    }

    /// Who kept a message in the chat comes from the sync (metadata field 6), per person.
    #[test]
    fn saved_by_is_per_person() {
        let bridge = test_bridge();
        let text = |saved_by: Vec<String>| SyncPage {
            messages: vec![wire::ChatMessage {
                conversation_id: "chat".into(),
                sender_id: "friend".into(),
                id: 601,
                created_at_ms: 10,
                read_at_ms: 0,
                body: ChatBody::Text("Test Mosaik".into()),
                read_by: vec![],
                released_by: vec![],
                saved_by,
                quoted_message_id: None,
                reactions: vec![],
            }],
            ..Default::default()
        };
        let saved = |bridge: &Snap| -> Value {
            let c: String = bridge.inbox.db().query_row("SELECT content FROM event WHERE type='m.room.message'", [], |r| r.get(0)).unwrap();
            serde_json::from_str::<Value>(&c).unwrap()["com.omnichat.snap"].clone()
        };
        bridge.apply("me", text(vec![]), true).unwrap();
        assert_eq!(saved(&bridge), json!({ "saved": false, "saved_me": false, "saved_other": false }));
        bridge.apply("me", text(vec!["friend".into()]), true).unwrap();
        let friend = Inbox::user_id(NET, "friend");
        assert_eq!(saved(&bridge), json!({ "saved": true, "saved_me": false, "saved_other": true, "saved_by_others": [friend] }));
        bridge.apply("me", text(vec!["friend".into(), "me".into()]), true).unwrap();
        assert_eq!(saved(&bridge), json!({ "saved": true, "saved_me": true, "saved_other": true, "saved_by_others": [friend] }));
        // Unsaved by both: plain again.
        bridge.apply("me", text(vec![]), true).unwrap();
        assert_eq!(saved(&bridge), json!({ "saved": false, "saved_me": false, "saved_other": false }));
        assert_eq!(saved_after(&json!({ "saved_other": true }), false), json!({ "saved": true, "saved_me": false, "saved_other": true }));
        assert_eq!(saved_after(&json!({}), true), json!({ "saved": true, "saved_me": true, "saved_other": false }));
    }

    /// Supply private lab recordings explicitly. The database exists only in memory.
    #[test]
    #[ignore = "requires a local Snapchat sync recording"]
    fn capture_replay_into_inbox() {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        use serde_json::Value;
        let path = PathBuf::from(std::env::var_os("SNAP_REPLAY_DIR").expect("SNAP_REPLAY_DIR"));
        let snap = test_bridge();
        let mut seen = std::collections::BTreeSet::new();
        let mut responses = 0;
        for (log, dir) in [("calls.jsonl", "bodies"), ("calls-1.jsonl", "bodies-1")] {
            let mut last = BTreeMap::new();
            for line in std::fs::read_to_string(path.join(log)).unwrap().lines() {
                let row: Value = serde_json::from_str(line).unwrap();
                if let Some(n) = row["n"].as_u64() {
                    last.insert(n, row);
                }
            }
            for (n, row) in last {
                if row["status"] != 200 || row["method"] != "POST" {
                    continue;
                }
                let Some(name) = row["url"].as_str().and_then(|url| {
                    url.strip_prefix("https://web.snapchat.com/messagingcoreservice.MessagingCoreService/")
                }) else {
                    continue;
                };
                let method = match name {
                    "DeltaSync" => Method::DeltaSync,
                    "BatchDeltaSync" => Method::BatchDeltaSync,
                    "SyncConversations" => Method::SyncConversations,
                    _ => continue,
                };
                let Ok(body) = std::fs::read_to_string(path.join(dir).join(format!("{n:05}.b64"))) else {
                    continue;
                };
                let raw = STANDARD.decode(body.trim()).unwrap();
                let page = wire::decode_response_full(method, &raw, chat_text::decode_envelope).unwrap();
                seen.extend(page.messages.iter().map(|m| (m.conversation_id.clone(), m.id)));
                snap.apply("test-account", page, false).unwrap();
                responses += 1;
            }
        }
        let db = snap.inbox.db();
        let stored: i64 = db
            .query_row("SELECT COUNT(*) FROM event WHERE type='m.room.message'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(!seen.is_empty());
        assert_eq!(seen.len() as i64, stored);
        println!("{responses} successful sync responses, {stored} unique messages in the inbox");
    }
}
