// A chat's own settings. Each of the app's settings that makes sense for one chat (its
// notifications, the parts of ghost mode, keeping deleted messages, keeping photos, videos and
// Snaps, Snapchat's save in chat) can follow the app's setting, or be turned on or off for that
// chat; the chat's choice wins. The choices live in the inbox database (`chat_setting`), so a
// paired computer reads the same ones. Plan checks stay here: a Plus or Premium setting is never
// on without its plan, whatever the chat says.
//
// Turning keeping on in a chat also goes back over what the chat already holds: the chat keeper,
// a background thread, walks its messages in the order they were stored, one at a time, with a
// pause after each one that reaches a network. It downloads the photos, videos and Snaps that
// can still be had, and saves in the Snapchat chat what can still be saved (first asking
// Snapchat for the chat's older pages). Its place is the order of arrival, not the time sent: a
// page of older messages fetched later, or a message delivered late, is still walked. It never
// opens a Snap: a Snap not opened yet is downloaded without telling anyone (as Premium's
// discreet saves do) or, for the save in chat, come back to once it is opened (here or on the
// phone). Messages still encrypted for the phone, still being sent, or whose save failed are
// come back to as well; a save Snapchat refuses is tried again a few times, hours apart, before
// it counts as refused. A timed Snap stays on the phone's Snapchat, as before.
//
// A Snapchat chat the app's setting covers is followed from a place on (new messages first),
// then gone back over, newest first, for what it held before that place: Snapchat still keeps
// some of it (messages not viewed yet, viewed lately, or saved by someone else), and those are
// saved too. What Snapchat no longer has is passed over quietly, never tried again.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use rusqlite::params;
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::inbox::{EVENTS_SEEN, Inbox, ME, now_ms};

type R<T> = Result<T, EngineError>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Tier {
    Free,
    Plus,
    Premium,
}

impl Tier {
    fn name(self) -> &'static str {
        match self {
            Tier::Free => "free",
            Tier::Plus => "plus",
            Tier::Premium => "premium",
        }
    }
}

/// The settings a chat can have its own choice for, in the order the app lists them, and the
/// plan each one needs.
pub(crate) const KEYS: [(&str, Tier); 7] = [
    ("notify", Tier::Free),
    ("ghost_read", Tier::Plus),
    ("ghost_typing", Tier::Plus),
    ("ghost_view_once", Tier::Premium),
    ("keep_deleted", Tier::Premium),
    ("keep_media", Tier::Premium),
    ("snap_save", Tier::Plus),
];

/// The settings whose turning on sends the chat keeper over the chat's history.
const KEEPING: [&str; 3] = ["keep_media", "keep_deleted", "snap_save"];

pub(crate) fn tier_of(key: &str) -> Option<Tier> {
    KEYS.iter().find(|(k, _)| *k == key).map(|(_, t)| *t)
}

/// Whether a setting means something in a chat of this network.
pub(crate) fn applies(key: &str, network: &str) -> bool {
    match key {
        // Discord and Slack tell no one what is read; SMS has no receipts nor typing.
        "ghost_read" => !matches!(network, "sms" | "discord" | "slack"),
        "ghost_typing" | "keep_deleted" => network != "sms",
        "ghost_view_once" => matches!(network, "snapchat" | "whatsapp" | "telegram" | "signal" | "instagram"),
        "snap_save" => network == "snapchat",
        _ => true,
    }
}

/// A chat's setting: the chat's own choice wins over the app's, and a Plus or Premium setting
/// is off without its plan.
pub(crate) fn resolve(tier: Tier, plus: bool, premium: bool, chat: Option<bool>, app: bool) -> bool {
    let allowed = match tier {
        Tier::Free => true,
        Tier::Plus => plus,
        Tier::Premium => premium,
    };
    allowed && chat.unwrap_or(app)
}

/// What keeping a chat's photos, videos and Snaps does with one message.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MediaStep {
    /// Nothing to keep (text, a file, a sticker, something sent as view once).
    Nothing,
    /// Already on this device.
    Here,
    /// To download (its media URI).
    Fetch(String),
    /// A timed Snap: only the phone's Snapchat ever receives it.
    PhoneOnly,
    /// Gone before it could be kept (opened view once or Snap, deleted).
    Gone,
}

pub(crate) fn media_step(content: &Value, redacted: bool, have_file: bool) -> MediaStep {
    if redacted {
        return MediaStep::Nothing;
    }
    let msgtype = content["msgtype"].as_str().unwrap_or_default();
    if content["type"].as_str() == Some("m.sticker") || !matches!(msgtype, "m.image" | "m.video") {
        return MediaStep::Nothing;
    }
    let vo = content["com.omnichat.view_once"].as_str();
    if vo == Some("phone_only") {
        return MediaStep::PhoneOnly;
    }
    if vo == Some("sent") {
        return MediaStep::Nothing;
    }
    let url = content["url"].as_str().unwrap_or_default();
    if url.is_empty() {
        return if vo.is_some() || content.get("com.omnichat.snap").is_some() { MediaStep::Gone } else { MediaStep::Nothing };
    }
    if have_file {
        return MediaStep::Here;
    }
    // Opened view once media and Snaps whose time is up can no longer be fetched.
    if vo == Some("opened") || content["com.omnichat.snap"]["viewable"].as_bool() == Some(false) {
        return MediaStep::Gone;
    }
    MediaStep::Fetch(url.to_string())
}

/// What Snapchat's save in chat does with one message.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SaveStep {
    Skip,
    Save,
    /// A Snap not opened yet: saved once it is opened (saving never opens it).
    Unopened,
    /// Still encrypted for the phone: looked at again once Snapchat sends it readable.
    Encrypted,
}

/// The app's choice of what is saved in Snapchat chats (`snap_auto_save` setting).
pub(crate) fn snap_save_options(v: &Value) -> Value {
    let b = |k: &str, d: bool| v[k].as_bool().unwrap_or(d);
    json!({
        "on": b("on", false), "text": b("text", true), "photos": b("photos", true), "videos": b("videos", true),
        "audio": b("audio", true), "snaps": b("snaps", false), "mine": b("mine", true), "older": b("on", false) && b("older", false),
    })
}

pub(crate) fn save_step(content: &Value, mine: bool, redacted: bool, opts: &Value) -> SaveStep {
    let meta = &content["com.omnichat.snap"];
    let msgtype = content["msgtype"].as_str().unwrap_or_default();
    if !redacted && meta["kind"].as_str() == Some("encrypted") {
        return SaveStep::Encrypted;
    }
    if redacted || meta["saved_me"].as_bool() == Some(true) || msgtype == "m.notice" || msgtype.is_empty() {
        return SaveStep::Skip;
    }
    if mine && opts["mine"].as_bool() != Some(true) {
        return SaveStep::Skip;
    }
    let kind = meta["kind"].as_str().unwrap_or_default();
    let is_snap = matches!(kind, "photo" | "video") || content.get("com.omnichat.view_once").is_some();
    let on = |k: &str| opts[k].as_bool() == Some(true);
    if is_snap {
        if !on("snaps") {
            return SaveStep::Skip;
        }
        return if !mine && meta["opened"].as_bool() != Some(true) { SaveStep::Unopened } else { SaveStep::Save };
    }
    let allowed = match msgtype {
        "m.text" => on("text"),
        "m.image" => on("photos"),
        "m.video" => on("videos"),
        "m.audio" => on("audio"),
        _ => false,
    };
    if allowed { SaveStep::Save } else { SaveStep::Skip }
}

/// Older versions kept a chat's ghost mode as one switch (`ghost.room.<room>`): it becomes the
/// chat's own choice for each part it covered.
pub(crate) fn migrate(inbox: &Inbox) {
    let db = inbox.db();
    let _ = db.execute_batch(&format!(
        "INSERT OR IGNORE INTO chat_setting (room_id, key, value, ts)
           SELECT substr(s.key, 12), k.column1, 1, {now} FROM setting s,
             (VALUES ('ghost_read'), ('ghost_typing'), ('ghost_view_once')) k
           WHERE s.key LIKE 'ghost.room.%' AND s.value = '1';
         DELETE FROM setting WHERE key LIKE 'ghost.room.%';",
        now = now_ms()
    ));
}

// ---- The chat keeper's thread ----

static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn wake() {
    *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    WAKE.1.notify_all();
}

/// A message came or changed (inbox.rs): the keeper looks now, not at its next two-second look,
/// so a message is saved within a second of arriving.
pub(crate) fn nudge() {
    wake();
}

/// Pause after being woken before looking: a burst of messages (a chat's sync) is looked at in
/// one go rather than one look per message.
const SETTLE: Duration = Duration::from_millis(300);

/// Waits until woken or `timeout`; true when woken.
fn wait(timeout: Duration) -> bool {
    let guard = WAKE.0.lock().unwrap_or_else(|e| e.into_inner());
    let (mut woken, _) = WAKE.1.wait_timeout_while(guard, timeout, |w| !*w).unwrap_or_else(|e| e.into_inner());
    std::mem::replace(&mut *woken, false)
}

/// How often the keeper's thread looks whether something new came (a cheap check), and after
/// how many looks with nothing new it goes over its chats anyway (a pause may be over).
const LOOK_EVERY: Duration = Duration::from_secs(2);
const LOOKS_PER_ROUND: u32 = 30;

/// Set while a chat waits for its Snapchat account: the keeper looks again as soon as the
/// number of connected Snapchat accounts changes, not at its next round a minute later.
static WAITING_FOR_SNAPCHAT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Where the next step starts among the keeper's chats: each chat gets its turn, so a long
/// history gone over in one chat no longer holds back the new messages of the others.
static NEXT_ROOM: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Starts the chat keeper. It looks at its chats when woken (a setting turned on, a message
/// come or changed), within seconds of new messages or of a change to one it waits for (a Snap opened, a message now
/// readable), when a Snapchat account it waits for connects, and once a minute otherwise; it
/// holds the engine only while it works.
pub(crate) fn spawn_keeper(engine: &Arc<Engine>) {
    if cfg!(test) {
        return;
    }
    let weak = Arc::downgrade(engine);
    let _ = std::thread::Builder::new().name("chat-keeper".into()).spawn(move || {
        let mut seen = u64::MAX;
        let mut idle = 0u32;
        let mut connected = usize::MAX;
        loop {
            let woken = wait(LOOK_EVERY);
            if woken {
                std::thread::sleep(SETTLE);
                // The burst's own nudges are covered by this look.
                *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = false;
            }
            let now_seen = EVENTS_SEEN.load(Ordering::Relaxed);
            let mut changed = crate::inbox::take_changed();
            let now_connected = if WAITING_FOR_SNAPCHAT.load(Ordering::Relaxed) {
                let Some(e) = weak.upgrade() else { return };
                e.snap_connected()
            } else {
                connected
            };
            idle += 1;
            // Nothing new: still looks once a minute (a pause may be over).
            if !woken && now_seen == seen && changed.is_empty() && now_connected == connected && idle < LOOKS_PER_ROUND {
                continue;
            }
            idle = 0;
            seen = now_seen;
            loop {
                let Some(e) = weak.upgrade() else { return };
                changed.extend(crate::inbox::take_changed());
                let pause = e.keeper_tick_with(&changed);
                connected = e.snap_connected();
                drop(e);
                match pause {
                    Some(d) => std::thread::sleep(d),
                    None => break,
                }
            }
        }
    });
}

/// The keeper's place and counts in one chat (`keeper.<room>` setting).
fn keeper_key(room: &str) -> String {
    format!("keeper.{room}")
}

/// Set when the user takes a message out of the Snapchat chat's saves: the keeper never saves
/// it again on its own.
pub(crate) fn unsaved_key(event_id: &str) -> String {
    format!("keeper.unsaved.{event_id}")
}

/// Where the keeper was in the whole inbox when the app's save in chat was turned on
/// (`{seq, ts}`): where a chat it first sees afterwards starts.
const APP_SINCE: &str = "snap_auto_save.since";

/// Held while a chat's keeper state is read, compared and written.
static STORING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Marks the messages of a chat's list that changed in place and wait for a change (a Snap
/// not opened yet, a message still encrypted or still being sent): looked at at the next step
/// instead of the list's next round. Failures and refusals keep their own time. Returns how
/// many were marked.
fn mark_due(st: &mut Value, changed: &std::collections::HashSet<String>) -> usize {
    if changed.is_empty() {
        return 0;
    }
    let mut n = 0;
    for it in st["later"].as_array_mut().into_iter().flatten() {
        let waits = matches!(it["why"].as_str(), Some("unopened" | "encrypted" | "pending"));
        if waits && it["due"] != json!(true) && it["e"].as_str().is_some_and(|e| changed.contains(e)) {
            it["due"] = json!(true);
            n += 1;
        }
    }
    n
}

/// A chat named in the log without its name: the end of its ID.
fn short(room: &str) -> &str {
    let id = room.trim_start_matches('!');
    let id = id.split(':').next().unwrap_or(id);
    &id[..id.len().min(8)]
}

/// Messages handled in a row without reaching a network, before the keeper lets others run.
const LOCAL_BATCH: usize = 200;
/// Pause after a download or a save: short (0.25 s and up to 0.45 s more), and never the same,
/// so the requests don't come at a machine's even beat.
const PACE: Duration = Duration::from_millis(250);
const PACE_JITTER_MS: u64 = 450;

fn pace() -> Duration {
    let mut b = [0u8; 2];
    let _ = getrandom::getrandom(&mut b);
    PACE + Duration::from_millis(u64::from(u16::from_le_bytes(b)) % (PACE_JITTER_MS + 1))
}

/// A download or save error saying the message's media is gone for good (expired, deleted, not
/// found), not that the network is down: such an error proves the network answered.
pub(crate) fn permanent_error(err: &str) -> bool {
    let e = err.to_lowercase();
    if e.contains("log in") || e.contains("login") || e.contains("session") || e.contains("not connected") {
        return false;
    }
    ["404", "410", "not found", "expired", "no longer available", "gone", "too large"].iter().any(|k| e.contains(k))
}

/// What a failed download or save says about the message.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// Gone for good (expired, deleted, no network ID): passed over.
    Gone,
    /// Snapchat answered and said no to this message: tried again a few times, spaced out
    /// (`REFUSED_RETRIES`), then passed over; the network works.
    Refused,
    /// No answer (network down, not connected, timeout): tried again later.
    Transient,
}

pub(crate) fn failure_kind(err: &str) -> Failure {
    let e = err.to_lowercase();
    if permanent_error(err) || e.contains("invalid snapchat message id") {
        Failure::Gone
    } else if e.contains("snapchat refused") {
        Failure::Refused
    } else {
        Failure::Transient
    }
}

/// Failures in a row taken for a network that is down: the keeper waits a while.
const FAIL_STREAK: i64 = 5;
const FAIL_WAIT_MS: i64 = 10 * 60_000;
/// Messages the keeper comes back to (a Snap not opened yet, a message still encrypted for the
/// phone, one still being sent, one whose download or save failed): at most this many per chat,
/// looked at again every two minutes.
const LATER_MAX: usize = 300;
const LATER_EVERY_MS: i64 = 2 * 60_000;
/// A failing message is given up after this many failures, counted only when other messages
/// went through in between (a network down never makes the keeper give up).
const LATER_TRIES: i64 = 5;
/// A Snap not opened in 31 days has expired on Snapchat; an encrypted one is not coming back.
const LATER_KEEP_MS: i64 = 31 * 24 * 3600_000;
/// A save Snapchat refused is tried again this many times, after about 10 min, 1 h and 4 h
/// (a quarter more or less each time), before it counts as refused.
const REFUSED_RETRIES: i64 = 3;
const REFUSED_WAIT_MS: [i64; 3] = [10 * 60_000, 60 * 60_000, 4 * 3600_000];

/// Wait before the next try of a save refused `n` times already (0: the first refusal).
fn refused_wait(n: i64) -> i64 {
    let base = REFUSED_WAIT_MS[(n.max(0) as usize).min(REFUSED_WAIT_MS.len() - 1)];
    let mut b = [0u8; 2];
    let _ = getrandom::getrandom(&mut b);
    // From 3/4 to 5/4 of the base.
    let r = i64::from(u16::from_le_bytes(b)) % 1001;
    base * 3 / 4 + base / 2 * r / 1000
}

/// Pages of older messages (50 each) asked of Snapchat before going over a chat's history.
const BACK_PAGES: i64 = 40;
/// Version of the keeper's state: 2 walks by order of arrival (the event's rowid); 3 also goes
/// back over what a chat followed from a place on held before it (`bk`), newest first.
const STATE_V: i64 = 3;
/// Saves refused in a row going back over a chat's older messages, after which the older ones
/// are taken as deleted by Snapchat (viewed and not saved): from there only those someone else
/// saved, which Snapchat keeps, are tried.
const BACK_MISSES: i64 = 8;

/// Where going back over a chat's older messages starts: every message the walk from `seq`
/// on leaves (stored up to `seq`, or older than the walk's floor), from the newest.
fn back_start(seq: i64) -> Value {
    json!({ "seq": seq })
}

/// Whether Snapchat may still hold a message the keeper goes back to: one someone else saved
/// (kept until they unsave it), else one young enough (an unread chat goes after 30 days, a
/// read one sooner), until saves going back were refused many times in a row.
fn may_hold(bk: &Value, content: &Value, ts: i64, now: i64) -> bool {
    if content["com.omnichat.snap"]["saved_other"].as_bool() == Some(true) {
        return true;
    }
    bk["deep"] != json!(true) && ts >= now - LATER_KEEP_MS
}

/// A save going back that Snapchat could not make: the message is passed over (counted apart,
/// never as lost nor refused), and after `BACK_MISSES` in a row the older ones are taken as gone.
fn back_missed(st: &mut Value, room: &str) {
    let bk = &mut st["bk"];
    bk["gone"] = json!(bk["gone"].as_i64().unwrap_or(0) + 1);
    let misses = bk["misses"].as_i64().unwrap_or(0) + 1;
    bk["misses"] = json!(misses);
    if misses >= BACK_MISSES && bk["deep"] != json!(true) {
        bk["deep"] = json!(true);
        log::info!("chat keeper {}: {misses} older messages in a row no longer on Snapchat; only those saved by others are tried further back", short(room));
    }
}

/// What kind of message was saved, for the log (never what it says).
fn save_shape(content: &Value) -> &'static str {
    let kind = content["com.omnichat.snap"]["kind"].as_str().unwrap_or_default();
    if matches!(kind, "photo" | "video") || content.get("com.omnichat.view_once").is_some() {
        return if kind == "video" { "video Snap" } else { "photo Snap" };
    }
    match content["msgtype"].as_str().unwrap_or_default() {
        "m.text" => "text",
        "m.image" => "photo",
        "m.video" => "video",
        "m.audio" => "voice note",
        _ => "message",
    }
}

/// What the keeper did with one message.
#[derive(Debug, PartialEq, Eq)]
enum One {
    /// Done, without reaching a network.
    Local,
    /// Done, and a network was reached.
    Reached,
    /// To look at again later (why), a network reached or not.
    Later(&'static str, bool),
    /// The network didn't answer: to try again (true: the download failed, not the save).
    Failed(bool),
    /// Snapchat refused the save: tried again later, a few times (`refused_again`).
    Refused,
}

/// The keeper's state of an older version, walking by time: from now on it walks by order of
/// arrival, so messages stored after it went by (older pages, late deliveries) are not missed.
/// A chat that asked for its history is gone over again once (what is already saved or on the
/// phone is passed over), as older versions could leave messages behind.
///
/// Version 3: a chat followed from a place on (the app's setting) also goes back over what it
/// held before, newest first, so a chat already followed gets its older messages done once.
fn upgrade_state(st: &mut Value) {
    let v = st["v"].as_i64().unwrap_or(1);
    if v >= STATE_V {
        return;
    }
    if v < 2 {
        upgrade_v1(st);
    }
    if st["from"] != json!("chat") && !st["bk"].is_object() {
        st["bk"] = back_start(st["seq"].as_i64().unwrap_or(0));
    }
    st["v"] = json!(STATE_V);
}

/// Version 1 (walking by time) to 2 (by order of arrival).
fn upgrade_v1(st: &mut Value) {
    let pending = st["pending_gone"].as_i64().unwrap_or(0);
    st["gone"] = json!(st["gone"].as_i64().unwrap_or(0) + pending);
    if st["from"] == json!("chat") {
        st["seq"] = json!(0);
        st["floor"] = Value::Null;
        st["here"] = json!(0);
        st["finished"] = json!(false);
    } else {
        // Only what came from the keeper's place on.
        st["seq"] = json!(0);
        st["floor"] = json!(st["c_ts"].as_i64().unwrap_or(0));
    }
    if let Some(o) = st.as_object_mut() {
        for k in ["c_ts", "c_id", "s_ts", "s_id", "pending_gone", "unopened"] {
            o.remove(k);
        }
    }
}

/// Puts a message on the keeper's list to come back to. False when the list is full.
fn later_add(st: &mut Value, event_id: &str, ts: i64, why: &str) -> bool {
    if !st["later"].is_array() {
        st["later"] = json!([]);
    }
    let ok = st["ok"].as_i64().unwrap_or(0);
    let list = st["later"].as_array_mut().expect("array");
    if let Some(it) = list.iter_mut().find(|it| it["e"] == json!(event_id)) {
        it["why"] = json!(why);
        return true;
    }
    if list.len() >= LATER_MAX {
        // Full: a message waiting for something that may never come (a Snap nobody opens, a
        // message never readable here) makes room for a newer one of the same kind, the oldest
        // first, rather than the newer one being passed over unsaved.
        if !matches!(why, "unopened" | "encrypted" | "pending") {
            return false;
        }
        let oldest = list
            .iter()
            .enumerate()
            .filter(|(_, it)| matches!(it["why"].as_str(), Some("unopened" | "encrypted")) && it["ts"].as_i64().unwrap_or(0) < ts)
            .min_by_key(|(_, it)| it["ts"].as_i64().unwrap_or(0))
            .map(|(i, _)| i);
        let Some(i) = oldest else { return false };
        list.remove(i);
        st["gone"] = json!(st["gone"].as_i64().unwrap_or(0) + 1);
        let list = st["later"].as_array_mut().expect("array");
        list.push(json!({ "e": event_id, "ts": ts, "why": why, "n": 0, "ok": ok }));
        return true;
    }
    list.push(json!({ "e": event_id, "ts": ts, "why": why, "n": 0, "ok": ok }));
    true
}

/// A message on the list failed again: true when it is given up. Failures count only when
/// something else went through since the last one (`ok` grows at each success).
fn later_failed(it: &mut Value, ok: i64) -> bool {
    if ok > it["ok"].as_i64().unwrap_or(0) {
        it["n"] = json!(it["n"].as_i64().unwrap_or(0) + 1);
        it["ok"] = json!(ok);
    }
    it["n"].as_i64().unwrap_or(0) >= LATER_TRIES
}

/// The message on the list failed in its download (done again when it is retried).
fn later_mark_download(st: &mut Value, event_id: &str) {
    if let Some(it) = st["later"].as_array_mut().and_then(|l| l.iter_mut().find(|it| it["e"] == json!(event_id))) {
        it["m"] = json!(true);
    }
}

/// A message on the list whose save Snapchat refused once more: true when it is to be tried
/// again (at `it["at"]`), false once its tries are over (then it counts as refused).
fn refused_again(it: &mut Value, now: i64) -> bool {
    let n = it["r"].as_i64().unwrap_or(0);
    if n >= REFUSED_RETRIES {
        return false;
    }
    it["why"] = json!("refused");
    it["r"] = json!(n + 1);
    it["at"] = json!(now + refused_wait(n));
    true
}

fn later_remove(st: &mut Value, event_id: &str) {
    if let Some(l) = st["later"].as_array_mut() {
        l.retain(|it| it["e"] != json!(event_id));
    }
}

fn later_count(st: &Value, why: &str) -> usize {
    st["later"].as_array().map(|l| l.iter().filter(|it| it["why"] == json!(why)).count()).unwrap_or(0)
}

impl Engine {
    fn plan_allows(&self, tier: Tier) -> bool {
        match tier {
            Tier::Free => true,
            Tier::Plus => crate::premium::plus(&self.dir),
            Tier::Premium => crate::premium::premium(&self.dir),
        }
    }

    /// The app's own setting for `key`, that a chat without a choice follows.
    fn app_setting(&self, key: &str) -> bool {
        match key {
            "ghost_read" => self.ghost_flag("read"),
            "ghost_typing" => self.ghost_flag("typing"),
            "ghost_view_once" => self.ghost_flag("view_once"),
            // Deleted messages are kept whenever the plan has it; media are fetched when shown.
            "keep_deleted" | "notify" => true,
            "snap_save" => self.snap_save_opts()["on"].as_bool() == Some(true),
            _ => false,
        }
    }

    pub(crate) fn snap_save_opts(&self) -> Value {
        snap_save_options(&self.inbox.setting("snap_auto_save").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({})))
    }

    /// Whether `key` is on in this chat: its own choice, else the app's, and never without the
    /// plan. Saving in Snapchat chats writes to Snapchat, where the others see it: turned off for
    /// the app, no chat does it (a chat can only leave it out).
    pub(crate) fn chat_on(&self, room_id: &str, key: &str) -> bool {
        let Some(tier) = tier_of(key) else { return false };
        if key == "snap_save" && !self.app_setting(key) {
            return false;
        }
        resolve(tier, crate::premium::plus(&self.dir), crate::premium::premium(&self.dir), self.inbox.chat_choice(room_id, key), self.app_setting(key))
    }

    fn set_choice(&self, room_id: &str, key: &str, value: Option<bool>) -> R<()> {
        let db = self.inbox.db();
        match value {
            Some(v) => db.execute(
                "INSERT INTO chat_setting (room_id, key, value, ts) VALUES (?1,?2,?3,?4)
                 ON CONFLICT (room_id, key) DO UPDATE SET value=excluded.value, ts=excluded.ts",
                params![room_id, key, v as i64, now_ms()],
            )?,
            None => db.execute("DELETE FROM chat_setting WHERE room_id=? AND key=?", params![room_id, key])?,
        };
        Ok(())
    }

    /// What the keeper does in this chat now: (fetch media, save in the Snapchat chat).
    fn keeper_tasks(&self, room_id: &str) -> (bool, bool) {
        // Deleted messages: their photos and videos are fetched ahead only when the chat asks
        // for it (the app's setting keeps what is deleted, not every file of every chat).
        let media = self.chat_on(room_id, "keep_media") || (self.inbox.chat_choice(room_id, "keep_deleted") == Some(true) && self.chat_on(room_id, "keep_deleted"));
        // Saving in chat is Snapchat's only (the app's setting must not reach other chats).
        let snapchat = self.inbox.portal(room_id).is_some_and(|(n, _, _)| n == "snapchat");
        (media, snapchat && self.chat_on(room_id, "snap_save"))
    }

    /// Starts the keeper over a chat's whole history (a keeping setting was turned on there).
    fn keeper_restart(&self, room_id: &str) {
        let _one = STORING.lock().unwrap_or_else(|e| e.into_inner());
        // Never the same start twice, even turned off and on within a millisecond.
        let last = self.keeper_state(room_id).and_then(|s| s["started"].as_i64()).unwrap_or(0);
        let state = json!({ "v": STATE_V, "seq": 0, "floor": null, "started": now_ms().max(last + 1), "from": "chat" });
        self.inbox.set_setting(&keeper_key(room_id), &state.to_string());
        log::info!("chat keeper {}: going over the whole history", short(room_id));
        wake();
    }

    /// The chats the keeper has work in: those that turned a keeping setting on, and every
    /// Snapchat chat when the app saves in chat.
    fn keeper_rooms(&self) -> Vec<String> {
        let db = self.inbox.db();
        let mut rooms: Vec<String> = db
            .prepare("SELECT DISTINCT room_id FROM chat_setting WHERE value=1 AND key IN ('keep_media','keep_deleted','snap_save')")
            .and_then(|mut st| st.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect()))
            .unwrap_or_default();
        drop(db);
        if self.app_setting("snap_save") && crate::premium::plus(&self.dir) {
            let db = self.inbox.db();
            let more: Vec<String> = db
                .prepare("SELECT room_id FROM room WHERE network='snapchat' AND kind='chat'")
                .and_then(|mut st| st.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect()))
                .unwrap_or_default();
            rooms.extend(more.into_iter().filter(|r| !rooms.contains(r)).collect::<Vec<_>>());
        }
        rooms
    }

    fn keeper_state(&self, room_id: &str) -> Option<Value> {
        self.inbox.setting(&keeper_key(room_id)).and_then(|s| serde_json::from_str(&s).ok())
    }

    /// Whether the Snapchat account of this chat (not the first one: each chat has its own)
    /// is connected, so a save can go through.
    fn snap_ready(&self, room: &str) -> bool {
        #[cfg(test)]
        if tests::SNAPCHAT.with(|s| s.borrow().is_some()) {
            return true;
        }
        self.snap_of(room).account().is_some_and(|(_, state)| state == "CONNECTED")
    }

    /// Saves one message in its Snapchat chat (in tests, Snapchat's answer is the test's).
    fn keeper_save(&self, room: &str, event_id: &str) -> R<()> {
        #[cfg(test)]
        if let Some(answer) = tests::SNAPCHAT.with(|s| s.borrow().as_ref().map(|f| f(event_id))) {
            return answer.map_err(EngineError::msg);
        }
        self.snap_save_message(room.to_string(), event_id.to_string(), true)
    }

    /// The newest event of the inbox, in order of arrival.
    fn max_rowid(&self) -> i64 {
        self.inbox.db().query_row("SELECT COALESCE(MAX(rowid), 0) FROM event", [], |r| r.get(0)).unwrap_or(0)
    }

    /// One step of the keeper: some messages of one chat. Returns how long to wait before the
    /// next step, or `None` when no chat has anything left.
    pub(crate) fn keeper_tick(&self) -> Option<Duration> {
        self.keeper_tick_with(&std::collections::HashSet::new())
    }

    /// How many Snapchat accounts are connected now (the keeper looks again when it changes).
    pub(crate) fn snap_connected(&self) -> usize {
        self.snap.all().iter().filter(|s| s.account().is_some_and(|(_, state)| state == "CONNECTED")).count()
    }

    /// Where a chat the app's setting covers starts, when the keeper first sees it: where the
    /// keeper was in the whole inbox when the setting was turned on (or when this version first
    /// ran). A chat that starts with a message received after that (a new conversation) has
    /// that message saved too: it used to start after it, as "from now" was the moment the
    /// keeper first saw the chat, its first message already in.
    fn app_since(&self) -> (i64, i64) {
        let mark = self.inbox.setting(APP_SINCE).and_then(|s| serde_json::from_str::<Value>(&s).ok());
        if let Some(m) = mark
            && let (Some(seq), Some(ts)) = (m["seq"].as_i64(), m["ts"].as_i64())
        {
            return (seq, ts);
        }
        let (seq, ts) = (self.max_rowid(), now_ms());
        self.inbox.set_setting(APP_SINCE, &json!({ "seq": seq, "ts": ts }).to_string());
        (seq, ts)
    }

    /// The keeper's state for a chat from now on (its place at the newest message), then back
    /// over what it holds.
    fn state_from_now(&self, room: &str) -> Value {
        let (ts, _) = self.latest_event(room);
        let seq = self.max_rowid();
        json!({ "v": STATE_V, "seq": seq, "floor": ts, "started": now_ms(), "from": "app", "finished": true, "bk": back_start(seq) })
    }

    /// As `keeper_tick`, `changed` the messages changed in place since the keeper last looked:
    /// those on a chat's list (a Snap waiting for its opening, a message waiting to be
    /// readable) are looked at now.
    pub(crate) fn keeper_tick_with(&self, changed: &std::collections::HashSet<String>) -> Option<Duration> {
        let now = now_ms();
        let rooms = self.keeper_rooms();
        let count = rooms.len();
        let first = NEXT_ROOM.load(Ordering::Relaxed) % count.max(1);
        let mut waiting = false;
        let opts = self.snap_save_opts();
        // New messages and those to come back to first, in every chat; only then the older
        // messages of the chats that go back over them (`bk`), newest first.
        for back in [false, true] {
            for k in 0..count {
                let i = (first + k) % count;
                let room = &rooms[i];
                let (media, save) = self.keeper_tasks(room);
                if !media && !save {
                    continue;
                }
                let Some((network, _, portal)) = self.inbox.portal(room) else { continue };
                let mut st = match self.keeper_state(room) {
                    Some(s) => s,
                    // A chat the app's setting covers, first seen: what came since the setting
                    // was turned on, then back over what it held before.
                    None => {
                        let (seq, floor) = self.app_since();
                        log::info!("chat keeper {}: covered by the app's setting, from when it was turned on, then back", short(room));
                        json!({ "v": STATE_V, "seq": seq, "floor": floor, "started": now, "from": "app", "finished": false, "bk": back_start(seq) })
                    }
                };
                if st["v"].as_i64() != Some(STATE_V) {
                    upgrade_state(&mut st);
                    log::info!("chat keeper {}: state upgraded ({})", short(room), st["from"].as_str().unwrap_or("?"));
                    self.keeper_store(room, &st, false);
                }
                if st["pause_until"].as_i64().unwrap_or(0) > now {
                    continue;
                }
                // Saving waits for this chat's own Snapchat account to be connected: walking on
                // without it would pass its messages by unsaved.
                if save && !self.snap_ready(room) {
                    waiting = true;
                    if st["waiting"] != json!("snapchat") {
                        st["waiting"] = json!("snapchat");
                        log::info!("chat keeper {}: waiting for its Snapchat account", short(room));
                        self.keeper_store(room, &st, true);
                    }
                    continue;
                }
                if let Some(o) = st.as_object_mut() {
                    o.remove("waiting");
                }
                if !back {
                    let due = mark_due(&mut st, changed);
                    if due > 0 {
                        log::info!("chat keeper {}: {due} waiting message(s) changed, looked at now", short(room));
                    }
                }
                let room = room.as_str();
                let step = if back { self.keeper_backlog(room, &network, &mut st, save, &opts) } else { self.keeper_walk(room, &network, &portal, &mut st, media, save) };
                match step {
                    Walk::Idle => {
                        // Gone over once its older messages are too (the second pass).
                        if (back || !st["bk"].is_object()) && st["finished"] != json!(true) {
                            st["finished"] = json!(true);
                            log::info!(
                                "chat keeper {}: gone over (kept {}, here {}, saved {}, gone {}, refused {}, to come back to {}; older: saved {}, no longer on Snapchat {})",
                                short(&room),
                                st["kept"].as_i64().unwrap_or(0),
                                st["here"].as_i64().unwrap_or(0),
                                st["saved"].as_i64().unwrap_or(0),
                                st["gone"].as_i64().unwrap_or(0),
                                st["refused"].as_i64().unwrap_or(0),
                                st["later"].as_array().map_or(0, Vec::len),
                                st["bk"]["saved"].as_i64().unwrap_or(0),
                                st["bk"]["gone"].as_i64().unwrap_or(0),
                            );
                        }
                        // Stored even when idle: a "waiting" that ended, the list's next look.
                        if self.keeper_state(room).as_ref() != Some(&st) {
                            self.keeper_store(room, &st, true);
                        }
                    }
                    Walk::Local => {
                        self.keeper_store(room, &st, true);
                        NEXT_ROOM.store(i + 1, Ordering::Relaxed);
                        return Some(Duration::ZERO);
                    }
                    Walk::Network => {
                        self.keeper_store(room, &st, true);
                        NEXT_ROOM.store(i + 1, Ordering::Relaxed);
                        return Some(pace());
                    }
                }
            }
        }
        WAITING_FOR_SNAPCHAT.store(waiting, Ordering::Relaxed);
        None
    }

    fn keeper_store(&self, room: &str, st: &Value, tell: bool) {
        // Compared and written as one step (`keeper_restart` may run on another thread).
        let one = STORING.lock().unwrap_or_else(|e| e.into_inner());
        // Started over meanwhile (keeping turned on again in the chat while a step ran): the
        // new start stays, this step's place is dropped.
        if self.keeper_state(room).is_some_and(|cur| cur["started"] != st["started"]) {
            log::info!("chat keeper {}: started over during a step", short(room));
            return;
        }
        self.inbox.set_setting(&keeper_key(room), &st.to_string());
        drop(one);
        if tell {
            self.inbox.emit("chat_keeper", room, "", "", None);
        }
    }

    fn latest_event(&self, room: &str) -> (i64, String) {
        self.inbox
            .db()
            .query_row(
                "SELECT ts, event_id FROM event WHERE room_id=? AND state_key IS NULL ORDER BY ts DESC, event_id DESC LIMIT 1",
                [room],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, String::new()))
    }

    /// Walks the chat from the keeper's place, in order of arrival (so older pages fetched
    /// later, messages delivered late, are walked too): handles messages until one reaches a
    /// network. Then the messages it comes back to.
    fn keeper_walk(&self, room: &str, network: &str, portal: &str, st: &mut Value, media: bool, save: bool) -> Walk {
        // Snapchat keeps more than the phone holds: the older pages first, for a chat that
        // asked for its history.
        if save && network == "snapchat" && st["from"] == json!("chat") && st["back"] != json!("done") {
            return self.keeper_back(room, portal, st);
        }
        let seq = st["seq"].as_i64().unwrap_or(0);
        let floor = st["floor"].as_i64().unwrap_or(i64::MIN);
        let rows: Vec<(i64, String, i64, String, String, bool)> = {
            let db = self.inbox.db();
            db.prepare(
                "SELECT rowid, event_id, ts, sender, content, redacted FROM event
                 WHERE room_id=?1 AND state_key IS NULL AND rowid > ?2 AND ts >= ?3
                 ORDER BY rowid LIMIT ?4",
            )
            .and_then(|mut q| {
                q.query_map(params![room, seq, floor, LOCAL_BATCH as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
                    .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default()
        };
        let opts = self.snap_save_opts();
        if !rows.is_empty() {
            st["finished"] = json!(false);
            for (rowid, event_id, ts, sender, content, redacted) in rows {
                let content: Value = serde_json::from_str(&content).unwrap_or(json!({}));
                let one = self.keeper_one(room, network, st, &event_id, &sender, &content, redacted, media, save, &opts);
                let (advance, stop) = self.settle(room, st, &event_id, ts, one);
                if advance {
                    st["seq"] = json!(rowid);
                }
                if let Some(w) = stop {
                    return w;
                }
            }
            return Walk::Local;
        }
        let round = st["later_at"].as_i64().unwrap_or(0) <= now_ms();
        let due = st["later"].as_array().is_some_and(|l| l.iter().any(|it| it["due"] == json!(true)));
        if st["later"].as_array().is_some_and(|l| !l.is_empty()) && (round || due) {
            return self.keeper_later(room, network, st, media, save, &opts);
        }
        Walk::Idle
    }

    /// One page of the chat's older messages from Snapchat, before the walk.
    fn keeper_back(&self, room: &str, portal: &str, st: &mut Value) -> Walk {
        let pages = st["back"].as_i64().unwrap_or(0);
        let oldest = || crate::older::oldest_here(&self.inbox, room).and_then(|(id, _, _)| crate::snap::message_id(&id)).unwrap_or(0);
        let before = oldest();
        if pages >= BACK_PAGES || before <= 1 {
            st["back"] = json!("done");
            log::info!("chat keeper {}: older messages: {pages} pages asked, walking", short(room));
            return Walk::Local;
        }
        st["finished"] = json!(false);
        let snap = self.snap_of(room);
        let p = portal.to_string();
        match self.rt.block_on(async move { snap.query_window(&p, before - 1, 50).await }) {
            Ok(n) => {
                st["back"] = json!(pages + 1);
                st["back_got"] = json!(st["back_got"].as_i64().unwrap_or(0) + n as i64);
                if n == 0 || oldest() >= before {
                    st["back"] = json!("done");
                    log::info!("chat keeper {}: start of the chat reached after {} pages, walking", short(room), pages + 1);
                }
            }
            Err(e) => {
                let errs = st["back_err"].as_i64().unwrap_or(0) + 1;
                st["back_err"] = json!(errs);
                log::warn!("chat keeper {}: older messages: {e}", short(room));
                if errs >= 3 {
                    // Not to hold the history back: it walks what is here (pages fetched
                    // later by scrolling up are walked too).
                    st["back"] = json!("done");
                } else {
                    st["pause_until"] = json!(now_ms() + 60_000);
                }
            }
        }
        Walk::Network
    }

    /// Goes back over the messages a chat held before the keeper's place (`bk`), newest first,
    /// once its new messages and those to come back to are done, and saves those Snapchat may
    /// still hold. A save Snapchat can no longer make (a message it deleted once viewed) is
    /// passed over quietly: never tried again, never counted as lost, refused or failed, and the
    /// keeper never pauses for it. A message the user took out of the saves stays out.
    fn keeper_backlog(&self, room: &str, network: &str, st: &mut Value, save: bool, opts: &Value) -> Walk {
        if !save || network != "snapchat" || !st["bk"].is_object() || opts["older"] != true {
            return Walk::Idle;
        }
        let bk_seq = st["bk"]["seq"].as_i64().unwrap_or(0);
        let floor = st["floor"].as_i64().unwrap_or(i64::MIN);
        let at_ts = st["bk"]["ts"].as_i64().unwrap_or(i64::MAX);
        let at_row = st["bk"]["row"].as_i64().unwrap_or(i64::MAX);
        let rows: Vec<(i64, String, i64, String, String, bool)> = {
            let db = self.inbox.db();
            db.prepare(
                "SELECT rowid, event_id, ts, sender, content, redacted FROM event
                 WHERE room_id=?1 AND state_key IS NULL AND (rowid <= ?2 OR ts < ?3) AND (ts < ?4 OR (ts = ?4 AND rowid < ?5))
                 ORDER BY ts DESC, rowid DESC LIMIT ?6",
            )
            .and_then(|mut q| {
                q.query_map(params![room, bk_seq, floor, at_ts, at_row, LOCAL_BATCH as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
                    .map(|rows| rows.flatten().collect())
            })
            .unwrap_or_default()
        };
        if rows.is_empty() {
            return Walk::Idle;
        }
        if st["bk"]["ts"].is_null() {
            log::info!("chat keeper {}: going back over its older messages, newest first", short(room));
        }
        st["finished"] = json!(false);
        let now = now_ms();
        let n = |st: &Value, k: &str| st[k].as_i64().unwrap_or(0);
        for (rowid, event_id, ts, sender, content, redacted) in rows {
            let content: Value = serde_json::from_str(&content).unwrap_or(json!({}));
            let (advance, stop) = if !may_hold(&st["bk"], &content, ts, now) {
                (true, None)
            } else {
                let (gone, saved) = (n(st, "gone"), n(st, "saved"));
                let one = self.keeper_one(room, network, st, &event_id, &sender, &content, redacted, false, true, opts);
                // Not on Snapchat any more (its answer said so): passed over, as a refusal.
                let lost = n(st, "gone") > gone;
                if n(st, "saved") > saved {
                    st["bk"]["saved"] = json!(n(&st["bk"], "saved") + 1);
                    st["bk"]["misses"] = json!(0);
                }
                let out = match one {
                    One::Refused => {
                        // Snapchat answered: the network works.
                        st["streak"] = json!(0);
                        st["ok"] = json!(n(st, "ok") + 1);
                        back_missed(st, room);
                        (true, Some(Walk::Network))
                    }
                    other => {
                        if lost {
                            back_missed(st, room);
                        }
                        let result = self.settle(room, st, &event_id, ts, other);
                        // A later retry must respect withdrawal of the history option too.
                        if let Some(entry) = st["later"].as_array_mut().and_then(|l| l.iter_mut().find(|x| x["e"] == event_id)) {
                            entry["older"] = json!(true);
                        }
                        result
                    }
                };
                // What is no longer on Snapchat going back is counted apart (`bk.gone`).
                let more = n(st, "gone") - gone;
                if more > 0 {
                    st["gone"] = json!(gone);
                    if !lost {
                        st["bk"]["gone"] = json!(n(&st["bk"], "gone") + more);
                    }
                }
                out
            };
            if advance {
                st["bk"]["ts"] = json!(ts);
                st["bk"]["row"] = json!(rowid);
            }
            if let Some(w) = stop {
                return w;
            }
        }
        Walk::Local
    }

    /// Keeps the media and saves in chat one message, as the chat asks.
    #[allow(clippy::too_many_arguments)]
    fn keeper_one(&self, room: &str, network: &str, st: &mut Value, event_id: &str, sender: &str, content: &Value, redacted: bool, media: bool, save: bool, opts: &Value) -> One {
        let bump = |st: &mut Value, k: &str| st[k] = json!(st[k].as_i64().unwrap_or(0) + 1);
        let mut reached = false;
        if media {
            let have = content["url"].as_str().is_some_and(|u| self.inbox.media_file(u).is_some());
            match media_step(content, redacted, have) {
                MediaStep::Nothing => {}
                MediaStep::Here => {
                    bump(st, "here");
                    self.mark_kept_here(room, event_id, content);
                }
                MediaStep::PhoneOnly => bump(st, "phone_only"),
                MediaStep::Gone => bump(st, "gone"),
                MediaStep::Fetch(uri) => {
                    reached = true;
                    match self.media_path(uri) {
                        Ok(_) => {
                            bump(st, "kept");
                            self.mark_kept_here(room, event_id, content);
                        }
                        Err(e) => match failure_kind(&e.to_string()) {
                            Failure::Transient => {
                                log::info!("chat keeper {}: download failed: {e}", short(room));
                                return One::Failed(true);
                            }
                            _ => bump(st, "gone"),
                        },
                    }
                }
            }
        }
        if save && network == "snapchat" {
            let mine = sender == ME;
            match save_step(content, mine, redacted, opts) {
                SaveStep::Skip => {}
                SaveStep::Encrypted => return One::Later("encrypted", reached),
                SaveStep::Unopened => return One::Later("unopened", reached),
                SaveStep::Save => {
                    let remote = self.inbox.remote_of(event_id).map(|r| r.1).unwrap_or_default();
                    let numeric = remote.parse::<i64>().is_ok_and(|n| n > 0);
                    if self.inbox.setting(&unsaved_key(event_id)).is_some() {
                        // Taken out of the saves by the user: left so.
                    } else if remote.contains('#') {
                        // Another photo of a message saved whole with its first one.
                    } else if !numeric {
                        // Still being sent: no Snapchat ID yet.
                        return if mine { One::Later("pending", reached) } else { One::Local };
                    } else {
                        reached = true;
                        let started = std::time::Instant::now();
                        match self.keeper_save(room, event_id) {
                            Ok(()) => {
                                bump(st, "saved");
                                log::info!("chat keeper {}: saved a {} in {} ms", short(room), save_shape(content), started.elapsed().as_millis());
                            }
                            Err(e) => match failure_kind(&e.to_string()) {
                                Failure::Gone => bump(st, "gone"),
                                Failure::Refused => {
                                    log::info!("chat keeper {}: a save refused by Snapchat", short(room));
                                    return One::Refused;
                                }
                                Failure::Transient => {
                                    log::info!("chat keeper {}: save failed: {e}", short(room));
                                    return One::Failed(false);
                                }
                            },
                        }
                    }
                }
            }
        }
        if reached { One::Reached } else { One::Local }
    }

    /// What follows one message of the walk: (move past it, stop here with this step).
    fn settle(&self, room: &str, st: &mut Value, event_id: &str, ts: i64, one: One) -> (bool, Option<Walk>) {
        match one {
            One::Local => (true, None),
            One::Reached => {
                st["streak"] = json!(0);
                st["ok"] = json!(st["ok"].as_i64().unwrap_or(0) + 1);
                (true, Some(Walk::Network))
            }
            One::Later(why, reached) => {
                // A Snap not opened in 31 days has expired on Snapchat: waiting for it would
                // only take a place on the list (a chat's history is full of them).
                if ts < now_ms() - LATER_KEEP_MS {
                    st["gone"] = json!(st["gone"].as_i64().unwrap_or(0) + 1);
                    return (true, reached.then_some(Walk::Network));
                }
                if !later_add(st, event_id, ts, why) {
                    log::warn!("chat keeper {}: too many messages to come back to, one {why} passed", short(room));
                }
                (true, reached.then_some(Walk::Network))
            }
            One::Refused => {
                // Snapchat answered: the network works.
                st["streak"] = json!(0);
                st["ok"] = json!(st["ok"].as_i64().unwrap_or(0) + 1);
                let again = later_add(st, event_id, ts, "refused")
                    && st["later"]
                        .as_array_mut()
                        .and_then(|l| l.iter_mut().find(|it| it["e"] == json!(event_id)))
                        .is_some_and(|it| refused_again(it, now_ms()));
                if !again {
                    later_remove(st, event_id);
                    st["refused"] = json!(st["refused"].as_i64().unwrap_or(0) + 1);
                }
                (true, Some(Walk::Network))
            }
            One::Failed(download) => {
                let added = later_add(st, event_id, ts, "failed");
                if download {
                    later_mark_download(st, event_id);
                }
                let streak = st["streak"].as_i64().unwrap_or(0) + 1;
                st["streak"] = json!(streak);
                if streak >= FAIL_STREAK || !added {
                    // Rather the network than the messages: a while later (they are on the
                    // list, tried again then).
                    st["streak"] = json!(0);
                    st["pause_until"] = json!(now_ms() + FAIL_WAIT_MS);
                    log::info!("chat keeper {}: {streak} failures in a row, pausing 10 min", short(room));
                }
                (added, Some(Walk::Network))
            }
        }
    }

    /// Goes over the messages to come back to: a Snap opened since, a message now readable,
    /// one sent since, a failure to try again.
    fn keeper_later(&self, room: &str, network: &str, st: &mut Value, media: bool, save: bool, opts: &Value) -> Walk {
        let now = now_ms();
        let mut items: Vec<Value> = st["later"].as_array().cloned().unwrap_or_default();
        // Between two rounds, only the messages that changed (`mark_due`).
        let only_due = st["later_at"].as_i64().unwrap_or(0) > now;
        let mut i = if only_due { 0 } else { (st["li"].as_u64().unwrap_or(0) as usize).min(items.len()) };
        let mut step = Walk::Idle;
        while i < items.len() {
            if items[i]["older"] == true && opts["older"] != true {
                items.remove(i);
                continue;
            }
            let due = items[i].as_object_mut().and_then(|o| o.remove("due")).is_some();
            if only_due && !due {
                i += 1;
                continue;
            }
            // A refused save waits for its own time.
            if items[i]["at"].as_i64().unwrap_or(0) > now {
                i += 1;
                continue;
            }
            let id = items[i]["e"].as_str().unwrap_or_default().to_string();
            // A Snap just opened here: the opening saves it itself, once Snapchat took the
            // opening (saving first would be refused); the next round checks it was.
            if only_due && items[i]["why"] == json!("unopened") && self.inbox.setting(&format!("vo:{id}")).is_some() {
                i += 1;
                continue;
            }
            let row: Option<(i64, String, String, bool)> = self
                .inbox
                .db()
                .query_row("SELECT ts, sender, content, redacted FROM event WHERE event_id=?", [&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .ok();
            let Some((ts, sender, content, redacted)) = row else {
                items.remove(i);
                continue;
            };
            let content: Value = serde_json::from_str(&content).unwrap_or(json!({}));
            // The download is done again only when it is what failed: otherwise the file is
            // here already (and counted).
            let download = media && items[i]["m"] == json!(true);
            match self.keeper_one(room, network, st, &id, &sender, &content, redacted, download, save, opts) {
                One::Local => {
                    items.remove(i);
                }
                One::Reached => {
                    items.remove(i);
                    st["streak"] = json!(0);
                    st["ok"] = json!(st["ok"].as_i64().unwrap_or(0) + 1);
                    step = Walk::Network;
                    break;
                }
                One::Later(why, reached) => {
                    if ts < now - LATER_KEEP_MS {
                        items.remove(i);
                        st["gone"] = json!(st["gone"].as_i64().unwrap_or(0) + 1);
                    } else {
                        items[i]["why"] = json!(why);
                        i += 1;
                    }
                    if reached {
                        step = Walk::Network;
                        break;
                    }
                }
                One::Refused => {
                    st["streak"] = json!(0);
                    st["ok"] = json!(st["ok"].as_i64().unwrap_or(0) + 1);
                    if refused_again(&mut items[i], now) {
                        i += 1;
                    } else {
                        items.remove(i);
                        st["refused"] = json!(st["refused"].as_i64().unwrap_or(0) + 1);
                        log::info!("chat keeper {}: a save refused {} times, passed over", short(room), REFUSED_RETRIES + 1);
                    }
                    step = Walk::Network;
                    break;
                }
                One::Failed(download) => {
                    items[i]["m"] = json!(download);
                    let ok = st["ok"].as_i64().unwrap_or(0);
                    if later_failed(&mut items[i], ok) {
                        items.remove(i);
                        st["failed"] = json!(st["failed"].as_i64().unwrap_or(0) + 1);
                        log::info!("chat keeper {}: a message given up after {LATER_TRIES} failures", short(room));
                    } else {
                        i += 1;
                    }
                    let streak = st["streak"].as_i64().unwrap_or(0) + 1;
                    st["streak"] = json!(streak);
                    if streak >= FAIL_STREAK {
                        st["streak"] = json!(0);
                        st["pause_until"] = json!(now + FAIL_WAIT_MS);
                        log::info!("chat keeper {}: {streak} failures in a row, pausing 10 min", short(room));
                    }
                    step = Walk::Network;
                    break;
                }
            }
        }
        st["later"] = json!(items);
        if only_due {
            // The round keeps its place and its time.
        } else if matches!(step, Walk::Idle) {
            st["li"] = json!(0);
            st["later_at"] = json!(now + LATER_EVERY_MS);
        } else {
            st["li"] = json!(i);
        }
        step
    }

    /// The keeper's progress in a chat, for the app: how far it is and what it found.
    fn keeper_progress(&self, room_id: &str) -> Value {
        let Some(mut st) = self.keeper_state(room_id) else { return Value::Null };
        upgrade_state(&mut st);
        let (media, save) = self.keeper_tasks(room_id);
        let seq = st["seq"].as_i64().unwrap_or(0);
        let floor = st["floor"].as_i64().unwrap_or(i64::MIN);
        // Going back over the older messages: those it went past are done.
        let back = save && st["bk"].is_object() && self.snap_save_opts()["older"] == true;
        let (bk_seq, at_ts, at_row) = (st["bk"]["seq"].as_i64().unwrap_or(0), st["bk"]["ts"].as_i64().unwrap_or(i64::MAX), st["bk"]["row"].as_i64().unwrap_or(i64::MAX));
        let (done, total): (i64, i64) = self
            .inbox
            .db()
            .query_row(
                "SELECT COALESCE(SUM(CASE WHEN ?4 AND (rowid <= ?5 OR ts < ?3) THEN (ts > ?6 OR (ts = ?6 AND rowid >= ?7))
                                          ELSE (rowid <= ?2 OR ts < ?3) END), 0), COUNT(*)
                 FROM event WHERE room_id=?1 AND state_key IS NULL",
                params![room_id, seq, floor, back, bk_seq, at_ts, at_row],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let n = |k: &str| st[k].as_i64().unwrap_or(0);
        let fetching = save && st["from"] == json!("chat") && st["back"] != json!("done");
        json!({
            "active": media || save,
            "running": (media || save) && st["finished"] != json!(true),
            "history": st["from"] == json!("chat"),
            "done": done, "total": total,
            "fetching_older": fetching,
            "kept": n("kept"), "here": n("here"), "saved": n("saved"),
            "older_saved": st["bk"]["saved"].as_i64().unwrap_or(0), "older_gone": st["bk"]["gone"].as_i64().unwrap_or(0),
            "gone": n("gone") + n("refused") + n("failed"), "phone_only": n("phone_only"),
            "unopened": later_count(&st, "unopened"),
            "retrying": later_count(&st, "failed") + later_count(&st, "refused"),
            "paused_until": n("pause_until"),
            "waiting": st["waiting"].clone(),
        })
    }

    /// Whether a Snap opened here is then saved in the chat (a chat that saves in chat, Snaps
    /// included): it could not be before, as saving never opens a Snap.
    pub(crate) fn saves_after_open(&self, room_id: &str) -> bool {
        self.chat_on(room_id, "snap_save") && self.snap_save_opts()["snaps"].as_bool() == Some(true)
    }

    /// A view once photo or video, or a Snap, whose file this chat keeps: once its views are
    /// over it can still be shown here (`com.omnichat.kept_here`).
    pub(crate) fn mark_kept_here(&self, room_id: &str, event_id: &str, content: &Value) {
        if content.get("com.omnichat.view_once").is_none() || content["com.omnichat.kept_here"].as_bool() == Some(true) {
            return;
        }
        if let Some((_, remote, _)) = self.inbox.remote_of(event_id) {
            self.inbox.update_content(room_id, &remote, |c| {
                c["com.omnichat.kept_here"] = json!(true);
                true
            });
        }
    }

    /// Whether this chat keeps its photos, videos and Snaps (a view once file stays after its
    /// last opening).
    pub(crate) fn keeps_media(&self, room_id: &str) -> bool {
        self.chat_on(room_id, "keep_media")
    }
}

enum Walk {
    /// Nothing after the keeper's place.
    Idle,
    /// Messages handled here only.
    Local,
    /// A message reached a network: pause before the next.
    Network,
}

#[uniffi::export]
impl Engine {
    /// The chat's own settings: for each one that means something there, its choice
    /// ("default", "on", "off"), the app's setting it follows by default, whether it is on, the
    /// plan it needs; and the keeper's progress over the chat's history.
    pub fn chat_settings(&self, room_id: String) -> R<String> {
        let (network, _, _) = self.portal(&room_id)?;
        let items: Vec<Value> = KEYS
            .iter()
            .filter(|(k, _)| applies(k, &network))
            .map(|(k, tier)| {
                let choice = match self.inbox.chat_choice(&room_id, k) {
                    None => "default",
                    Some(true) => "on",
                    Some(false) => "off",
                };
                json!({
                    "key": k, "tier": tier.name(), "choice": choice, "app": self.app_setting(k) && self.plan_allows(*tier),
                    "on": self.chat_on(&room_id, k), "allowed": self.plan_allows(*tier),
                })
            })
            .collect();
        let plan = if crate::premium::premium(&self.dir) { "premium" } else if crate::premium::plus(&self.dir) { "plus" } else { "free" };
        Ok(json!({ "room_id": room_id, "network": network, "plan": plan, "items": items, "keeper": self.keeper_progress(&room_id) }).to_string())
    }

    /// Whether the chat keeper is going over a chat's history now (not waiting for its
    /// account, not paused): the app keeps the phone awake only then, so the keeper goes on with
    /// the screen off. Its progress changes come as "chat_keeper" events.
    pub fn keeper_busy(&self) -> bool {
        let now = now_ms();
        self.keeper_rooms().iter().any(|room| {
            let (media, save) = self.keeper_tasks(room);
            (media || save)
                && self.keeper_state(room).is_some_and(|st| {
                    st["from"] == json!("chat")
                        && st["finished"] != json!(true)
                        && st["waiting"].is_null()
                        && st["pause_until"].as_i64().unwrap_or(0) <= now
                })
        })
    }

    /// Sets a chat's own choice for one setting: "default" (follows the app's), "on" or "off".
    /// Turning on what needs a plan the user has not is refused. Turning keeping on goes back
    /// over the chat's history in the background (`chat_settings` tells how far).
    pub fn set_chat_setting(&self, room_id: String, key: String, choice: String) -> R<()> {
        let Some(tier) = tier_of(&key) else { return Err(EngineError::msg("unknown setting")) };
        let (network, _, _) = self.portal(&room_id)?;
        if !applies(&key, &network) {
            return Err(EngineError::msg("not in this chat"));
        }
        let value = match choice.as_str() {
            "default" => None,
            "on" => Some(true),
            "off" => Some(false),
            _ => return Err(EngineError::msg("unknown choice")),
        };
        let was = self.chat_on(&room_id, &key);
        if value == Some(true) && !self.plan_allows(tier) {
            return Err(EngineError::msg("premium feature"));
        }
        if value == Some(true) && key == "snap_save" && !self.app_setting(&key) {
            return Err(EngineError::msg("Turn on saving in chat in Mosaik's Snapchat settings first."));
        }
        self.set_choice(&room_id, &key, value)?;
        let now_on = self.chat_on(&room_id, &key);
        if KEEPING.contains(&key.as_str()) {
            if value == Some(true) {
                // Asked in this chat: its whole history, even if it was on already (by the app).
                self.keeper_restart(&room_id);
            } else if now_on && !was {
                // On through the app's setting: from now on only (not from when the app's
                // setting was turned on: the chat had it off since).
                let st = self.state_from_now(&room_id);
                self.inbox.set_setting(&keeper_key(&room_id), &st.to_string());
                wake();
            }
        }
        self.inbox.emit("room", &room_id, "", "", None);
        self.inbox.emit("chat_keeper", &room_id, "", "", None);
        Ok(())
    }

    /// What is saved in Snapchat chats by the app's setting (Plus): {on, text, photos, videos,
    /// audio, snaps, mine, older}.
    pub fn snap_auto_save(&self) -> String {
        let mut o = self.snap_save_opts();
        if !crate::premium::plus(&self.dir) {
            o["on"] = json!(false);
        }
        o.to_string()
    }

    pub fn set_snap_auto_save(&self, settings_json: String) -> R<()> {
        let v: Value = serde_json::from_str(&settings_json).map_err(|e| EngineError::msg(e.to_string()))?;
        // Kept as the app has it: without Plus it does nothing (`chat_on` checks the plan).
        let opts = snap_save_options(&v);
        let was_on = self.snap_save_opts()["on"].as_bool() == Some(true);
        self.inbox.set_setting("snap_auto_save", &opts.to_string());
        if !was_on && opts["on"].as_bool() == Some(true) {
            // From now on first: the chats it covered before start again from here, and the
            // chats first seen later start here; each then goes back over what it held before
            // (what came while it was off included), newest first.
            let seq = self.max_rowid();
            self.inbox.set_setting(APP_SINCE, &json!({ "seq": seq, "ts": now_ms() }).to_string());
            let dropped = self
                .inbox
                .db()
                .execute("DELETE FROM setting WHERE key LIKE 'keeper.!%' AND json_extract(value, '$.from') = 'app'", [])
                .unwrap_or(0);
            log::info!("chat keeper: Snapchat save in chat turned on ({dropped} chat(s) start again from now)");
        }
        wake();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::{ChangeListener, NewMessage};

    thread_local! {
        /// Snapchat as this test has it: connected, answering each save of the keeper (by event).
        pub(super) static SNAPCHAT: std::cell::RefCell<Option<Box<dyn Fn(&str) -> Result<(), String>>>> = const { std::cell::RefCell::new(None) };
    }

    /// Runs `f` with a connected Snapchat that answers the keeper's saves with `answer`; returns
    /// the events it was asked to save, in order.
    fn with_snapchat(answer: impl Fn(&str) -> Result<(), String> + 'static, f: impl FnOnce()) -> Vec<String> {
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
        let log = asked.clone();
        SNAPCHAT.with(|s| {
            *s.borrow_mut() = Some(Box::new(move |e: &str| {
                log.borrow_mut().push(e.to_string());
                answer(e)
            }))
        });
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
        SNAPCHAT.with(|s| *s.borrow_mut() = None);
        if let Err(p) = out {
            std::panic::resume_unwind(p);
        }
        asked.borrow().clone()
    }

    struct Sink(Mutex<Vec<String>>);
    impl ChangeListener for Sink {
        fn on_change(&self, change_json: String) {
            self.0.lock().unwrap().push(change_json);
        }
    }

    /// Expired or deleted media are passed over as gone; a network down is not.
    #[test]
    fn expired_media_is_not_a_network_failure() {
        assert!(permanent_error("Download media not found/expired with status: 404"));
        assert!(permanent_error("HTTP status client error (410 Gone) for url (https://x)"));
        assert!(permanent_error("media not found"));
        assert!(!permanent_error("error sending request: connection refused"));
        assert!(!permanent_error("operation timed out"));
        assert!(!permanent_error("The login has expired: go back and log in again."));
        for _ in 0..50 {
            let p = pace();
            assert!(p >= Duration::from_millis(250) && p <= Duration::from_millis(700));
        }
    }

    #[test]
    fn the_chat_choice_wins_and_the_plan_stays() {
        // Follows the app's setting until the chat chooses.
        assert!(resolve(Tier::Plus, true, false, None, true));
        assert!(!resolve(Tier::Plus, true, false, None, false));
        // The chat's choice wins both ways.
        assert!(resolve(Tier::Plus, true, false, Some(true), false));
        assert!(!resolve(Tier::Plus, true, false, Some(false), true));
        // Never without the plan, whatever the chat or the app says.
        assert!(!resolve(Tier::Premium, true, false, Some(true), true));
        assert!(!resolve(Tier::Plus, false, false, Some(true), true));
        // Free settings need no plan.
        assert!(resolve(Tier::Free, false, false, Some(true), false));
        assert!(!resolve(Tier::Free, false, false, Some(false), true));
    }

    #[test]
    fn settings_only_where_they_mean_something() {
        assert!(applies("snap_save", "snapchat") && !applies("snap_save", "whatsapp"));
        assert!(!applies("ghost_read", "discord") && applies("ghost_typing", "discord"));
        assert!(!applies("ghost_view_once", "messenger") && applies("ghost_view_once", "whatsapp"));
        assert!(applies("notify", "sms") && !applies("keep_deleted", "sms"));
    }

    #[test]
    fn what_keeping_media_does_with_each_message() {
        let photo = json!({ "msgtype": "m.image", "url": "mxc://omni.local/a" });
        assert_eq!(media_step(&photo, false, false), MediaStep::Fetch("mxc://omni.local/a".into()));
        assert_eq!(media_step(&photo, false, true), MediaStep::Here);
        assert_eq!(media_step(&photo, true, false), MediaStep::Nothing);
        assert_eq!(media_step(&json!({ "msgtype": "m.text", "body": "hi" }), false, false), MediaStep::Nothing);
        assert_eq!(media_step(&json!({ "msgtype": "m.image", "type": "m.sticker", "url": "mxc://x/s" }), false, false), MediaStep::Nothing);
        // A Snap still to open is downloaded (never opened); a timed one stays on the phone.
        let snap = json!({ "msgtype": "m.image", "url": "mxc://omni.local/s", "com.omnichat.view_once": "replayed", "com.omnichat.snap": { "kind": "photo", "viewable": true } });
        assert_eq!(media_step(&snap, false, false), MediaStep::Fetch("mxc://omni.local/s".into()));
        let timed = json!({ "msgtype": "m.image", "com.omnichat.view_once": "phone_only", "com.omnichat.snap": { "kind": "photo" } });
        assert_eq!(media_step(&timed, false, false), MediaStep::PhoneOnly);
        // Opened before keeping was on, and its file gone: lost.
        let opened = json!({ "msgtype": "m.image", "url": "mxc://omni.local/o", "com.omnichat.view_once": "opened" });
        assert_eq!(media_step(&opened, false, false), MediaStep::Gone);
        assert_eq!(media_step(&opened, false, true), MediaStep::Here);
        // What the user sent as view once is not theirs to keep here.
        assert_eq!(media_step(&json!({ "msgtype": "m.image", "url": "mxc://x/v", "com.omnichat.view_once": "sent" }), false, false), MediaStep::Nothing);
    }

    #[test]
    fn what_saving_in_the_snapchat_chat_does() {
        let opts = snap_save_options(&json!({ "on": true }));
        let text = json!({ "msgtype": "m.text", "body": "salut", "com.omnichat.snap": {} });
        assert_eq!(save_step(&text, false, false, &opts), SaveStep::Save);
        assert_eq!(save_step(&text, false, true, &opts), SaveStep::Skip, "deleted");
        let saved = json!({ "msgtype": "m.text", "body": "x", "com.omnichat.snap": { "saved_me": true } });
        assert_eq!(save_step(&saved, false, false, &opts), SaveStep::Skip, "already saved");
        // Snaps: off by default (the sender is told); on, a Snap not opened yet waits.
        let snap = json!({ "msgtype": "m.image", "com.omnichat.view_once": "replayed", "com.omnichat.snap": { "kind": "photo" } });
        assert_eq!(save_step(&snap, false, false, &opts), SaveStep::Skip);
        let with_snaps = snap_save_options(&json!({ "on": true, "snaps": true }));
        assert_eq!(save_step(&snap, false, false, &with_snaps), SaveStep::Unopened);
        let opened = json!({ "msgtype": "m.image", "com.omnichat.view_once": "replayed", "com.omnichat.snap": { "kind": "photo", "opened": true } });
        assert_eq!(save_step(&opened, false, false, &with_snaps), SaveStep::Save);
        let no_mine = snap_save_options(&json!({ "on": true, "mine": false }));
        assert_eq!(save_step(&text, true, false, &no_mine), SaveStep::Skip);
    }

    fn engine(tag: &str) -> (Arc<Engine>, std::path::PathBuf, Arc<Sink>) {
        let dir = std::env::temp_dir().join(format!("omnicore-chat-{tag}-{}", crate::engine::session_id()));
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        (Engine::open(dir.to_string_lossy().into(), sink.clone()).unwrap(), dir, sink)
    }

    fn msg(e: &Engine, room: &str, id: &str, ts: i64, content: Value) {
        e.inbox
            .add_message("whatsapp", NewMessage { room, remote_id: id, remote_sender: "33622222222@s.whatsapp.net", mine: false, ts, content, status: "", live: true })
            .unwrap();
    }

    #[test]
    fn a_chat_overrides_the_app_both_ways() {
        let (e, dir, _) = engine("ghost");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Alice");
        // App's ghost mode off: the chat follows it, then turns it on for itself.
        e.set_ghost(json!({ "read": false }).to_string()).unwrap();
        assert!(!e.ghost_in(&room, "read"));
        e.set_chat_setting(room.clone(), "ghost_read".into(), "on".into()).unwrap();
        assert!(e.ghost_in(&room, "read"));
        assert!(!e.ghost_in(&room, "typing"), "only that part");
        // App's ghost mode on: a chat can turn it off for itself, or follow it again.
        e.set_ghost(json!({ "read": true, "typing": true }).to_string()).unwrap();
        e.set_chat_setting(room.clone(), "ghost_read".into(), "off".into()).unwrap();
        assert!(!e.ghost_in(&room, "read"));
        assert!(e.ghost_in(&room, "typing"));
        e.set_chat_setting(room.clone(), "ghost_read".into(), "default".into()).unwrap();
        assert!(e.ghost_in(&room, "read"));
        let s: Value = serde_json::from_str(&e.chat_settings(room.clone()).unwrap()).unwrap();
        let read = s["items"].as_array().unwrap().iter().find(|i| i["key"] == "ghost_read").unwrap();
        assert_eq!((read["choice"].as_str(), read["app"].as_bool(), read["on"].as_bool()), (Some("default"), Some(true), Some(true)));
        assert!(s["items"].as_array().unwrap().iter().all(|i| i["key"] != "snap_save"), "Snapchat's only");
        assert!(e.set_chat_setting(room.clone(), "snap_save".into(), "on".into()).is_err());
        assert!(e.set_chat_setting(room.clone(), "nope".into(), "on".into()).is_err());
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_old_chat_ghost_switch_carries_over() {
        let (e, dir, _) = engine("migrate");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33644444444@s.whatsapp.net", true, "Dan");
        e.inbox.set_setting(&format!("ghost.room.{room}"), "1");
        migrate(&e.inbox);
        assert_eq!(e.inbox.chat_choice(&room, "ghost_read"), Some(true));
        assert_eq!(e.inbox.chat_choice(&room, "ghost_view_once"), Some(true));
        assert!(e.inbox.setting(&format!("ghost.room.{room}")).is_none());
        assert!(e.room_ghost(room.clone()));
        e.set_room_ghost(room.clone(), false).unwrap();
        assert_eq!(e.inbox.chat_choice(&room, "ghost_read"), None);
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleted_messages_and_notifications_per_chat() {
        let (e, dir, sink) = engine("deleted");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Alice");
        msg(&e, &room, "A1", 1000, json!({ "msgtype": "m.text", "body": "avant" }));
        // Received before the chat chose: still kept when deleted later (the history is covered).
        e.set_chat_setting(room.clone(), "keep_deleted".into(), "on".into()).unwrap();
        e.inbox.redact(&room, "A1");
        let tl: Value = serde_json::from_str(&e.timeline(room.clone(), 0, 0).unwrap()).unwrap();
        assert_eq!(tl[0]["kept"]["body"], "avant");
        // Off in this chat: not shown, and what is deleted from now on is not kept.
        e.set_chat_setting(room.clone(), "keep_deleted".into(), "off".into()).unwrap();
        let tl: Value = serde_json::from_str(&e.timeline(room.clone(), 0, 0).unwrap()).unwrap();
        assert!(tl[0].get("kept").is_none());
        msg(&e, &room, "A2", 2000, json!({ "msgtype": "m.text", "body": "après" }));
        e.inbox.redact(&room, "A2");
        e.set_chat_setting(room.clone(), "keep_deleted".into(), "default".into()).unwrap();
        let tl: Value = serde_json::from_str(&e.timeline(room.clone(), 0, 0).unwrap()).unwrap();
        let by_ts = |ts: i64| tl.as_array().unwrap().iter().find(|m| m["ts"] == ts).unwrap().clone();
        assert_eq!(by_ts(1000)["kept"]["body"], "avant", "kept before the chat said no: shown again");
        assert!(by_ts(2000).get("kept").is_none(), "deleted while the chat said no: lost");

        // Notifications: off never notifies; on notifies even in a muted chat.
        let notified = |s: &Sink| s.0.lock().unwrap().iter().filter(|c| c.contains("\"notify\"")).count();
        let now = now_ms();
        e.set_chat_setting(room.clone(), "notify".into(), "off".into()).unwrap();
        let before = notified(&sink);
        msg(&e, &room, "A3", now, json!({ "msgtype": "m.text", "body": "chut" }));
        assert_eq!(notified(&sink), before);
        e.set_muted(room.clone(), -1).unwrap();
        e.set_chat_setting(room.clone(), "notify".into(), "on".into()).unwrap();
        msg(&e, &room, "A4", now + 1, json!({ "msgtype": "m.text", "body": "là" }));
        assert_eq!(notified(&sink), before + 1);
        e.set_chat_setting(room.clone(), "notify".into(), "default".into()).unwrap();
        msg(&e, &room, "A5", now + 2, json!({ "msgtype": "m.text", "body": "muet" }));
        assert_eq!(notified(&sink), before + 1, "muted again");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kept_view_once_stays_after_its_views() {
        let (e, dir, _) = engine("viewonce");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Alice");
        let (uri, _) = e.inbox.save_media("", b"plain green", "image/jpeg", "green.jpg").unwrap();
        msg(&e, &room, "V1", 1000, json!({ "msgtype": "m.image", "url": uri, "body": "photo", "com.omnichat.view_once": "viewed" }));
        let ev = e.inbox.event_of(&room, "V1").unwrap();
        e.set_ghost(json!({}).to_string()).unwrap();
        e.set_chat_setting(room.clone(), "keep_media".into(), "on".into()).unwrap();
        // Opened once here: its view is over, its file stays, and it shows again telling no one.
        e.inbox.set_setting(&format!("vo:{ev}"), "1");
        e.view_once_closed(room.clone(), ev.clone()).unwrap();
        assert!(e.inbox.media_file(&uri).is_some());
        let c = e.event_content(&room, &ev).unwrap();
        assert_eq!(c["com.omnichat.kept_here"], true);
        e.inbox.update_content(&room, "V1", |c| {
            c["com.omnichat.view_once"] = json!("opened");
            true
        });
        let again: Value = serde_json::from_str(&e.view_once_open(room.clone(), ev.clone()).unwrap()).unwrap();
        assert_eq!(again["kept"], true);
        // Not kept in this chat: the file goes after the last view, as before.
        e.set_chat_setting(room.clone(), "keep_media".into(), "default".into()).unwrap();
        e.view_once_closed(room.clone(), ev.clone()).unwrap();
        assert!(e.inbox.media_file(&uri).is_none());
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keeping_goes_back_over_the_history() {
        let (e, dir, _) = engine("keeper");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Alice");
        let (uri, _) = e.inbox.save_media("", b"plain blue", "image/jpeg", "blue.jpg").unwrap();
        msg(&e, &room, "M1", 1000, json!({ "msgtype": "m.image", "url": uri, "body": "blue.jpg" }));
        msg(&e, &room, "M2", 2000, json!({ "msgtype": "m.text", "body": "hello" }));
        msg(&e, &room, "M3", 3000, json!({ "msgtype": "m.image", "com.omnichat.view_once": "phone_only", "body": "Snap" }));
        msg(&e, &room, "M4", 4000, json!({ "msgtype": "m.video", "url": "mxc://omni.local/gone", "com.omnichat.view_once": "opened", "body": "v" }));
        // Off: the keeper has nothing to do.
        assert!(e.keeper_tick().is_none());
        assert!(!e.keeper_busy());
        e.set_chat_setting(room.clone(), "keep_media".into(), "on".into()).unwrap();
        // The history to go over keeps the phone awake, until it is gone over.
        assert!(e.keeper_busy());
        let mut steps = 0;
        while e.keeper_tick().is_some() {
            steps += 1;
            assert!(steps < 20);
        }
        assert!(!e.keeper_busy());
        let s: Value = serde_json::from_str(&e.chat_settings(room.clone()).unwrap()).unwrap();
        let k = &s["keeper"];
        assert_eq!((k["running"].as_bool(), k["history"].as_bool()), (Some(false), Some(true)));
        assert_eq!((k["done"].as_i64(), k["total"].as_i64()), (Some(4), Some(4)));
        assert_eq!((k["here"].as_i64(), k["phone_only"].as_i64(), k["gone"].as_i64(), k["kept"].as_i64()), (Some(1), Some(1), Some(1), Some(0)));
        // What comes next is handled too, from where it stopped.
        msg(&e, &room, "M5", 5000, json!({ "msgtype": "m.text", "body": "encore" }));
        assert!(e.keeper_tick().is_some());
        assert!(e.keeper_tick().is_none());
        let s: Value = serde_json::from_str(&e.chat_settings(room.clone()).unwrap()).unwrap();
        assert_eq!((s["keeper"]["done"].as_i64(), s["keeper"]["total"].as_i64()), (Some(5), Some(5)));
        // Turned off: stopped there.
        e.set_chat_setting(room.clone(), "keep_media".into(), "default".into()).unwrap();
        let s: Value = serde_json::from_str(&e.chat_settings(room.clone()).unwrap()).unwrap();
        assert_eq!(s["keeper"]["active"].as_bool(), Some(false));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Older pages fetched after the keeper went by (scrolled up, asked of the network) and
    /// messages delivered late are walked too: its place is the order of arrival.
    #[test]
    fn messages_stored_after_the_keeper_went_by_are_walked() {
        let (e, dir, _) = engine("late");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Alice");
        let (uri, _) = e.inbox.save_media("", b"plain red", "image/jpeg", "red.jpg").unwrap();
        msg(&e, &room, "N1", 5000, json!({ "msgtype": "m.image", "url": uri, "body": "red.jpg" }));
        e.set_chat_setting(room.clone(), "keep_media".into(), "on".into()).unwrap();
        while e.keeper_tick().is_some() {}
        // An older page arrives, then a message sent earlier but delivered late.
        let (uri2, _) = e.inbox.save_media("", b"plain olive", "image/jpeg", "olive.jpg").unwrap();
        msg(&e, &room, "O1", 1000, json!({ "msgtype": "m.image", "url": uri2, "body": "olive.jpg" }));
        msg(&e, &room, "O2", 4000, json!({ "msgtype": "m.text", "body": "late" }));
        let mut steps = 0;
        while e.keeper_tick().is_some() {
            steps += 1;
            assert!(steps < 20);
        }
        let s: Value = serde_json::from_str(&e.chat_settings(room.clone()).unwrap()).unwrap();
        let k = &s["keeper"];
        assert_eq!(k["here"].as_i64(), Some(2), "the older photo was walked");
        assert_eq!((k["done"].as_i64(), k["total"].as_i64(), k["running"].as_bool()), (Some(3), Some(3), Some(false)));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat covered by the app's setting keeps only what comes from its place on: an older
    /// page stored later is left alone, a new message is not.
    #[test]
    fn from_now_on_leaves_older_pages_alone() {
        let (e, dir, _) = engine("floor");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Alice");
        let (uri, _) = e.inbox.save_media("", b"plain teal", "image/jpeg", "teal.jpg").unwrap();
        msg(&e, &room, "F1", 3000, json!({ "msgtype": "m.image", "url": uri, "body": "teal.jpg" }));
        e.set_chat_setting(room.clone(), "keep_media".into(), "on".into()).unwrap();
        let st = json!({ "v": STATE_V, "seq": e.max_rowid(), "floor": 3000, "from": "app", "finished": true });
        e.inbox.set_setting(&keeper_key(&room), &st.to_string());
        msg(&e, &room, "F0", 1000, json!({ "msgtype": "m.image", "url": uri, "body": "teal.jpg" }));
        msg(&e, &room, "F2", 4000, json!({ "msgtype": "m.image", "url": uri, "body": "teal.jpg" }));
        while e.keeper_tick().is_some() {}
        let k = e.keeper_state(&room).unwrap();
        assert_eq!(k["here"].as_i64(), Some(1), "only the new one");
        let p = e.keeper_progress(&room);
        assert_eq!((p["done"].as_i64(), p["total"].as_i64()), (Some(3), Some(3)));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Saving waits for the chat's own Snapchat account: without it the keeper does not walk
    /// on (it used to pass the messages by when photos were kept too).
    #[test]
    fn saving_waits_for_the_chats_snapchat_account() {
        let (e, dir, _) = engine("snapwait");
        let (room, _) = e.inbox.room_for("snapchat", "", "11111111-2222-3333-4444-555555555555", true, "Bob");
        e.inbox
            .add_message("snapchat", NewMessage { room: &room, remote_id: "7", remote_sender: "bob", mine: false, ts: 1000, content: json!({ "msgtype": "m.text", "body": "x", "com.omnichat.snap": {} }), status: "", live: true })
            .unwrap();
        e.set_chat_setting(room.clone(), "keep_media".into(), "on".into()).unwrap();
        // Off for the app: no chat saves, whatever its own choice says.
        assert!(e.set_chat_setting(room.clone(), "snap_save".into(), "on".into()).is_err());
        e.set_choice(&room, "snap_save", Some(true)).unwrap();
        assert!(!e.chat_on(&room, "snap_save") && !e.keeper_tasks(&room).1);
        e.set_snap_auto_save(json!({ "on": true }).to_string()).unwrap();
        e.set_chat_setting(room.clone(), "snap_save".into(), "on".into()).unwrap();
        assert!(e.keeper_tick().is_none());
        let k = e.keeper_state(&room).unwrap();
        assert_eq!(k["waiting"], "snapchat");
        assert_eq!(k["seq"].as_i64(), Some(0), "nothing passed by");
        let p = e.keeper_progress(&room);
        assert_eq!(p["waiting"], "snapchat");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat that saves in chat no longer makes other chats wait for Snapchat.
    #[test]
    fn saving_in_chat_is_snapchat_only() {
        let (e, dir, _) = engine("snaponly");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Alice");
        e.set_snap_auto_save(json!({ "on": true }).to_string()).unwrap();
        assert_eq!(e.keeper_tasks(&room), (false, false));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn older_keeper_states_carry_over() {
        // A chat that asked for its history: gone over again, by order of arrival.
        let mut st = json!({ "c_ts": 5000, "c_id": "$x", "from": "chat", "finished": true, "gone": 1, "pending_gone": 2, "here": 4, "unopened": 3 });
        upgrade_state(&mut st);
        assert_eq!((st["v"].as_i64(), st["seq"].as_i64(), st["floor"].is_null()), (Some(STATE_V), Some(0), true));
        assert_eq!((st["gone"].as_i64(), st["here"].as_i64(), st["finished"].as_bool()), (Some(3), Some(0), Some(false)));
        assert!(st.get("c_ts").is_none() && st.get("unopened").is_none());
        // From now on: from its place on only.
        let mut st = json!({ "c_ts": 5000, "c_id": "$x", "from": "app", "finished": true });
        upgrade_state(&mut st);
        assert_eq!((st["seq"].as_i64(), st["floor"].as_i64(), st["finished"].as_bool()), (Some(0), Some(5000), Some(true)));
        // Then back over what it held before (older than its floor), newest first.
        assert_eq!(st["bk"], json!({ "seq": 0 }));
        let again = st.clone();
        upgrade_state(&mut st);
        assert_eq!(st, again);
        // A chat followed from a place on by version 2: back over what came before its place.
        let mut st = json!({ "v": 2, "seq": 42, "floor": 7000, "from": "app", "finished": true, "saved": 3, "later": [] });
        upgrade_state(&mut st);
        assert_eq!((st["v"].as_i64(), st["seq"].as_i64(), st["floor"].as_i64(), st["saved"].as_i64()), (Some(STATE_V), Some(42), Some(7000), Some(3)));
        assert_eq!(st["bk"], json!({ "seq": 42 }));
        // A chat that asked for its whole history walks it already.
        let mut st = json!({ "v": 2, "seq": 9, "floor": null, "from": "chat" });
        upgrade_state(&mut st);
        assert!(st.get("bk").is_none());
    }

    #[test]
    fn failures_are_told_apart() {
        assert_eq!(failure_kind("Snapchat refused the change."), Failure::Refused);
        assert_eq!(failure_kind("Invalid Snapchat message ID."), Failure::Gone);
        assert_eq!(failure_kind("Message not found."), Failure::Gone);
        assert_eq!(failure_kind("Snapchat is not connected."), Failure::Transient);
        assert_eq!(failure_kind("error sending request: connection refused"), Failure::Transient);
        assert_eq!(failure_kind("operation timed out"), Failure::Transient);
    }

    #[test]
    fn the_list_to_come_back_to() {
        let mut st = json!({ "ok": 3 });
        assert!(later_add(&mut st, "$a", 1000, "unopened"));
        assert!(later_add(&mut st, "$a", 1000, "failed"), "once");
        assert_eq!(st["later"].as_array().unwrap().len(), 1);
        assert_eq!((later_count(&st, "failed"), later_count(&st, "unopened")), (1, 0));
        // Failing again with nothing gone through since: a network down, never given up.
        let mut it = st["later"][0].clone();
        for _ in 0..20 {
            assert!(!later_failed(&mut it, 3));
        }
        // Failing while others go through: given up after a few.
        let given_up = (4..20).position(|ok| later_failed(&mut it, ok)).unwrap();
        assert_eq!(given_up as i64 + 1, LATER_TRIES);
        // Full: refused, the walk holds.
        for i in 0..LATER_MAX {
            later_add(&mut st, &format!("$m{i}"), 1, "encrypted");
        }
        assert!(!later_add(&mut st, "$z", 1, "failed"));
        assert_eq!(short("!AbCdEfGhIjKl:omni.local"), "AbCdEfGh");
    }

    /// A step that ran while keeping was turned on again does not put the old place back.
    #[test]
    fn a_restart_during_a_step_is_kept() {
        let (e, dir, _) = engine("restart");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Alice");
        let old = json!({ "v": STATE_V, "seq": 99, "floor": null, "started": 1, "from": "chat" });
        e.inbox.set_setting(&keeper_key(&room), &old.to_string());
        let mut step = old.clone();
        e.inbox.set_setting(&keeper_key(&room), &json!({ "v": STATE_V, "seq": 0, "floor": null, "started": 2, "from": "chat" }).to_string());
        step["seq"] = json!(120);
        e.keeper_store(&room, &step, false);
        assert_eq!(e.keeper_state(&room).unwrap()["seq"].as_i64(), Some(0));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A save Snapchat refused: tried again after about 10 min, 1 h and 4 h, then counted as
    /// refused; meanwhile it is among those to try again later.
    #[test]
    fn a_refused_save_is_tried_again_spaced_out() {
        let (e, dir, _) = engine("refused");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33633333333@s.whatsapp.net", true, "Bob");
        let mut st = json!({ "v": STATE_V, "seq": 0, "floor": null, "started": 1, "from": "chat", "ok": 0 });
        let t0 = now_ms();
        let (advance, stop) = e.settle(&room, &mut st, "$a", 1, One::Refused);
        assert!(advance && matches!(stop, Some(Walk::Network)));
        let it = st["later"][0].clone();
        assert_eq!((it["why"].as_str(), it["r"].as_i64()), (Some("refused"), Some(1)));
        let wait = it["at"].as_i64().unwrap() - t0;
        assert!((7 * 60_000..=13 * 60_000).contains(&wait), "{wait}");
        assert_eq!((st["refused"].as_i64(), st["ok"].as_i64(), st["streak"].as_i64()), (None, Some(1), Some(0)));
        // Shown with those to try again later.
        e.inbox.set_setting(&keeper_key(&room), &st.to_string());
        assert_eq!(e.keeper_progress(&room)["retrying"].as_i64(), Some(1));
        assert_eq!(e.keeper_progress(&room)["gone"].as_i64(), Some(0));
        // Not tried before its time (the event is not even here: it would be dropped).
        st["later_at"] = json!(0);
        let opts = e.snap_save_opts();
        assert!(matches!(e.keeper_later(&room, "whatsapp", &mut st, false, true, &opts), Walk::Idle));
        assert_eq!(st["later"].as_array().unwrap().len(), 1);
        // The next waits: about 1 h, then 4 h; the fourth refusal is the last.
        let mut it = it;
        assert!(refused_again(&mut it, 0));
        assert!((45 * 60_000..=75 * 60_000).contains(&it["at"].as_i64().unwrap()));
        assert!(refused_again(&mut it, 0));
        assert!((3 * 3600_000..=5 * 3600_000).contains(&it["at"].as_i64().unwrap()));
        assert_eq!(it["r"].as_i64(), Some(REFUSED_RETRIES));
        assert!(!refused_again(&mut it, 0));
        // Refused once more after its tries: counted as refused, off the list.
        st["later"][0]["r"] = json!(REFUSED_RETRIES);
        e.settle(&room, &mut st, "$a", 1, One::Refused);
        assert_eq!((st["later"].as_array().unwrap().len(), st["refused"].as_i64()), (0, Some(1)));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a plan unlocks is checked here, not only by the app: without the plan the engine
    /// refuses it or leaves it out, and free features keep working.
    #[test]
    fn paid_features_are_checked_by_the_engine() {
        use crate::premium::with_tier;
        let (e, dir, _) = engine("plans");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33644444444@s.whatsapp.net", true, "Carol");
        let later = now_ms() + 3_600_000;
        let seen = |id: &str| e.inbox.db().query_row("SELECT COUNT(*) FROM status_seen WHERE event_id=?", [id], |r| r.get::<_, i64>(0)).unwrap();
        with_tier("", || {
            assert!(e.activity_stats(7, String::new()).is_err(), "statistics");
            assert!(e.schedule_message(room.clone(), "hi".into(), String::new(), String::new(), later).is_err(), "scheduled");
            assert!(e.reminder_add(room.clone(), "Carol".into(), "x".into(), later).is_err(), "reminders");
            assert!(e.media_export("/nonexistent".into(), "a.jpg".into()).is_err(), "save to gallery");
            assert!(e.set_ghost(r#"{"read":true}"#.into()).is_err(), "ghost mode");
            assert_eq!(e.ghost().unwrap(), "{}");
            assert!(e.set_chat_setting(room.clone(), "keep_media".into(), "on".into()).is_err(), "keeping media");
            assert!(e.set_room_ghost(room.clone(), true).is_err());
            e.set_snap_auto_save(r#"{"on":true}"#.into()).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&e.snap_auto_save()).unwrap()["on"].as_bool(), Some(false), "Snapchat auto-save");
            // A status watched "unseen" without ghost mode: watched as usual.
            e.mark_status_seen(room.clone(), "$status1".into(), false).unwrap();
            assert_eq!(seen("$status1"), 1);
            // Free features still work.
            e.set_chat_setting(room.clone(), "notify".into(), "off".into()).unwrap();
            assert!(e.chat_settings(room.clone()).is_ok());
        });
        with_tier("plus", || {
            assert!(e.set_ghost(r#"{"read":true}"#.into()).is_ok());
            assert!(e.set_ghost(r#"{"stories":true}"#.into()).is_err(), "stories unseen are Premium");
            assert!(e.activity_stats(7, String::new()).is_err());
            assert!(e.schedule_message(room.clone(), "hi".into(), String::new(), String::new(), later).is_ok());
            e.mark_status_seen(room.clone(), "$status2".into(), false).unwrap();
            assert_eq!(seen("$status2"), 1);
        });
        with_tier("premium", || {
            assert!(e.activity_stats(7, String::new()).is_ok());
            e.mark_status_seen(room.clone(), "$status3".into(), false).unwrap();
            assert_eq!(seen("$status3"), 0, "unseen with Premium");
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_download_is_marked_to_be_done_again() {
        let mut st = json!({});
        later_add(&mut st, "$a", 1, "failed");
        later_add(&mut st, "$b", 1, "failed");
        later_mark_download(&mut st, "$b");
        assert_eq!((st["later"][0]["m"].as_bool(), st["later"][1]["m"].as_bool()), (None, Some(true)));
    }

    #[test]
    fn encrypted_messages_are_come_back_to() {
        let opts = snap_save_options(&json!({ "on": true }));
        let enc = json!({ "msgtype": "m.notice", "body": "Encrypted message", "com.omnichat.snap": { "kind": "encrypted" } });
        assert_eq!(save_step(&enc, false, false, &opts), SaveStep::Encrypted);
        assert_eq!(save_step(&enc, false, true, &opts), SaveStep::Skip, "deleted");
    }

    fn snap_msg(e: &Engine, room: &str, id: &str, ts: i64, content: Value) {
        e.inbox
            .add_message("snapchat", NewMessage { room, remote_id: id, remote_sender: "bob", mine: false, ts, content, status: "", live: true })
            .unwrap();
    }

    /// A conversation that starts after the app's save in chat was turned on has its first
    /// messages saved too: its place is where the keeper was when the setting was turned on,
    /// not where it is when it first sees the chat (its first message already in).
    #[test]
    fn a_new_conversation_starts_from_when_saving_was_turned_on() {
        let (e, dir, _) = engine("snapnew");
        crate::premium::with_tier("plus", || {
            e.set_snap_auto_save(json!({ "on": true }).to_string()).unwrap();
            let since = e.app_since();
            let (room, _) = e.inbox.room_for("snapchat", "", "11111111-2222-3333-4444-666666666666", true, "Carl");
            snap_msg(&e, &room, "9", now_ms(), json!({ "msgtype": "m.text", "body": "x", "com.omnichat.snap": {} }));
            // No Snapchat account here: it waits, nothing passed by.
            assert!(e.keeper_tick().is_none());
            let st = e.keeper_state(&room).unwrap();
            assert_eq!(st["waiting"], "snapchat");
            assert_eq!(st["seq"].as_i64(), Some(since.0), "the first message is still ahead");
            assert!(st["seq"].as_i64().unwrap() < e.max_rowid());
            // Pushed again at each start: the place stays.
            e.set_snap_auto_save(json!({ "on": true }).to_string()).unwrap();
            assert_eq!(e.app_since(), since);
            assert!(e.keeper_state(&room).is_some());
            // Off, then on again: from then on, the chats start again from there.
            e.set_snap_auto_save(json!({ "on": false }).to_string()).unwrap();
            snap_msg(&e, &room, "10", now_ms(), json!({ "msgtype": "m.text", "body": "y", "com.omnichat.snap": {} }));
            e.set_snap_auto_save(json!({ "on": true }).to_string()).unwrap();
            assert!(e.keeper_state(&room).is_none(), "its old place is dropped");
            assert_eq!(e.app_since().0, e.max_rowid(), "what came while it was off is left");
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat whose own choice goes back to the app's setting starts from now, not from when
    /// the app's setting was turned on (it had saving off meanwhile).
    #[test]
    fn a_chat_back_to_the_app_setting_starts_from_now() {
        let (e, dir, _) = engine("snapback");
        crate::premium::with_tier("plus", || {
            let (room, _) = e.inbox.room_for("snapchat", "", "11111111-2222-3333-4444-777777777777", true, "Dina");
            e.set_snap_auto_save(json!({ "on": true }).to_string()).unwrap();
            e.set_chat_setting(room.clone(), "snap_save".into(), "off".into()).unwrap();
            snap_msg(&e, &room, "3", now_ms(), json!({ "msgtype": "m.text", "body": "x", "com.omnichat.snap": {} }));
            e.set_chat_setting(room.clone(), "snap_save".into(), "default".into()).unwrap();
            let st = e.keeper_state(&room).unwrap();
            assert_eq!((st["from"].as_str(), st["seq"].as_i64()), (Some("app"), Some(e.max_rowid())));
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A message the keeper waits for that changes in place (a Snap opened on the phone) is
    /// looked at at the next step, not at the list's next round two minutes later; the others
    /// wait for the round, and failures keep their own time.
    #[test]
    fn a_waiting_message_that_changes_is_looked_at_now() {
        let (e, dir, _) = engine("due");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33655555555@s.whatsapp.net", true, "Eve");
        msg(&e, &room, "D1", 1000, json!({ "msgtype": "m.text", "body": "a" }));
        msg(&e, &room, "D2", 2000, json!({ "msgtype": "m.text", "body": "b" }));
        msg(&e, &room, "D3", 3000, json!({ "msgtype": "m.text", "body": "c" }));
        let id = |r: &str| e.inbox.event_of(&room, r).unwrap();
        let now = now_ms();
        let mut st = json!({ "v": STATE_V, "seq": e.max_rowid(), "floor": null, "started": 1, "from": "app", "later_at": now + LATER_EVERY_MS });
        later_add(&mut st, &id("D1"), now, "unopened");
        later_add(&mut st, &id("D2"), now, "unopened");
        later_add(&mut st, &id("D3"), now, "failed");
        // Nothing changed: the round's time is not there yet.
        assert!(matches!(e.keeper_walk(&room, "whatsapp", "", &mut st, false, true), Walk::Idle));
        assert_eq!(st["later"].as_array().unwrap().len(), 3);
        // D1 and the failed D3 changed: only D1 is looked at now.
        let changed: std::collections::HashSet<String> = [id("D1"), id("D3")].into_iter().collect();
        assert_eq!(mark_due(&mut st, &changed), 1);
        assert_eq!(mark_due(&mut st, &changed), 0, "once");
        e.keeper_walk(&room, "whatsapp", "", &mut st, false, true);
        let left: Vec<&str> = st["later"].as_array().unwrap().iter().map(|it| it["e"].as_str().unwrap()).collect();
        assert_eq!(left, vec![id("D2").as_str(), id("D3").as_str()]);
        assert!(st["later"].as_array().unwrap().iter().all(|it| it.get("due").is_none()));
        assert_eq!(st["later_at"].as_i64(), Some(now + LATER_EVERY_MS), "the round keeps its time");
        // A Snap opened here: its opening saves it, the keeper leaves it to the round.
        e.inbox.set_setting(&format!("vo:{}", id("D2")), "1");
        mark_due(&mut st, &[id("D2")].into_iter().collect());
        e.keeper_walk(&room, "whatsapp", "", &mut st, false, true);
        assert_eq!(st["later"].as_array().unwrap().len(), 2);
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The list never fills up with Snaps that will never be opened: an expired one is not put
    /// on it, and when it is full a newer waiting message takes the oldest one's place.
    #[test]
    fn the_list_keeps_room_for_new_snaps() {
        let (e, dir, _) = engine("full");
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33666666666@s.whatsapp.net", true, "Fay");
        let mut st = json!({ "v": STATE_V, "seq": 0, "floor": null, "started": 1, "from": "chat" });
        let (advance, _) = e.settle(&room, &mut st, "$old", 1000, One::Later("unopened", false));
        assert!(advance);
        assert!(st["later"].as_array().is_none_or(Vec::is_empty), "expired: not waited for");
        assert_eq!(st["gone"].as_i64(), Some(1));
        let now = now_ms();
        for i in 0..LATER_MAX {
            assert!(later_add(&mut st, &format!("$m{i}"), now - 1000 + i as i64, "unopened"));
        }
        assert!(later_add(&mut st, "$new", now, "unopened"), "the oldest makes room");
        let list = st["later"].as_array().unwrap();
        assert_eq!(list.len(), LATER_MAX);
        assert!(list.iter().all(|it| it["e"] != "$m0") && list.iter().any(|it| it["e"] == "$new"));
        assert!(!later_add(&mut st, "$f", now, "failed"), "a failure holds the walk instead");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Each chat gets its turn: a long history gone over in one chat no longer holds back
    /// the messages of another.
    #[test]
    fn a_long_history_does_not_hold_back_other_chats() {
        let (e, dir, _) = engine("turns");
        let (long, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33677777777@s.whatsapp.net", true, "Gus");
        let (other, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33688888888@s.whatsapp.net", true, "Hal");
        for i in 0..20 {
            // Each one reaches the network (its file is asked for, and found gone).
            msg(&e, &long, &format!("L{i}"), 1000 + i, json!({ "msgtype": "m.image", "url": format!("mxc://omni.local/gone{i}"), "body": "p" }));
        }
        let (uri, _) = e.inbox.save_media("", b"plain grey", "image/jpeg", "grey.jpg").unwrap();
        msg(&e, &other, "H1", 5000, json!({ "msgtype": "m.image", "url": uri, "body": "grey.jpg" }));
        e.set_chat_setting(long.clone(), "keep_media".into(), "on".into()).unwrap();
        e.set_chat_setting(other.clone(), "keep_media".into(), "on".into()).unwrap();
        let mut steps = 0;
        while e.keeper_state(&other).is_none_or(|s| s["here"].as_i64() != Some(1)) {
            assert!(e.keeper_tick().is_some());
            steps += 1;
            assert!(steps < 20, "the other chat waited for the whole history");
        }
        assert!(e.keeper_state(&long).unwrap()["gone"].as_i64().unwrap_or(0) < 20);
        while e.keeper_tick().is_some() {}
        assert_eq!(e.keeper_state(&long).unwrap()["gone"].as_i64(), Some(20));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn snap_text(e: &Engine, room: &str, id: &str, ts: i64, mine: bool, meta: Value) {
        e.inbox
            .add_message("snapchat", NewMessage { room, remote_id: id, remote_sender: if mine { "" } else { "bob" }, mine, ts, content: json!({ "msgtype": "m.text", "body": "x", "com.omnichat.snap": meta }), status: "", live: true })
            .unwrap();
    }

    fn run_keeper(e: &Engine) {
        let mut steps = 0;
        while e.keeper_tick().is_some() {
            steps += 1;
            assert!(steps < 200, "the keeper never stops");
        }
    }

    #[test]
    fn global_save_needs_a_separate_choice_before_touching_history() {
        let (e, dir, _) = engine("history-choice");
        crate::premium::with_tier("plus", || {
            let (room, _) = e.inbox.room_for("snapchat", "", "11111111-2222-3333-4444-bbbbbbbbbbbb", true, "A");
            snap_text(&e, &room, "1", now_ms() - 60_000, false, json!({}));
            e.set_snap_auto_save(json!({"on": true}).to_string()).unwrap();
            snap_text(&e, &room, "2", now_ms(), false, json!({}));
            let ev = |r: &str| e.inbox.event_of(&room, r).unwrap();
            assert_eq!(with_snapchat(|_| Ok(()), || run_keeper(&e)), vec![ev("2")]);
            e.set_snap_auto_save(json!({"on": true, "older": true}).to_string()).unwrap();
            assert_eq!(with_snapchat(|_| Err("operation timed out".into()), || { e.keeper_tick(); }), vec![ev("1")]);
            e.set_snap_auto_save(json!({"on": true, "older": false}).to_string()).unwrap();
            assert!(with_snapchat(|_| Ok(()), || run_keeper(&e)).is_empty());
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Explicit history opt-in processes new messages first and respects manual unsaves.
    #[test]
    fn older_messages_are_saved_newest_first_after_the_new_ones() {
        let (e, dir, _) = engine("snapback-order");
        crate::premium::with_tier("plus", || {
            let (room, _) = e.inbox.room_for("snapchat", "", "11111111-2222-3333-4444-888888888888", true, "Ivy");
            let now = now_ms();
            let day = 24 * 3600_000;
            snap_text(&e, &room, "1", now - 60 * day, false, json!({ "saved_other": true, "saved": true }));
            snap_text(&e, &room, "2", now - 40 * day, false, json!({}));
            snap_text(&e, &room, "3", now - 3 * day, false, json!({}));
            snap_text(&e, &room, "4", now - 2 * day, true, json!({}));
            snap_text(&e, &room, "5", now - 2 * 3600_000, false, json!({ "saved_me": true, "saved": true }));
            snap_text(&e, &room, "6", now - 3600_000, false, json!({}));
            let ev = |r: &str| e.inbox.event_of(&room, r).unwrap();
            e.inbox.set_setting(&unsaved_key(&ev("3")), "1");
            e.set_snap_auto_save(json!({ "on": true, "older": true }).to_string()).unwrap();
            snap_text(&e, &room, "7", now_ms(), false, json!({}));
            let mut asked = with_snapchat(|_| Ok(()), || {
                // One step: the new message only.
                assert!(e.keeper_tick().is_some());
            });
            assert_eq!(asked, vec![ev("7")]);
            asked.extend(with_snapchat(|_| Ok(()), || {
                // Going back, one save; then a new message comes: it goes first.
                assert!(e.keeper_tick().is_some());
                snap_text(&e, &room, "8", now_ms(), false, json!({}));
                run_keeper(&e);
            }));
            assert_eq!(asked, vec![ev("7"), ev("6"), ev("8"), ev("4"), ev("1")]);
            let st = e.keeper_state(&room).unwrap();
            assert_eq!((st["saved"].as_i64(), st["bk"]["saved"].as_i64(), st["bk"]["gone"].as_i64()), (Some(5), Some(3), None));
            assert_eq!((st["finished"].as_bool(), st["gone"].as_i64(), st["refused"].as_i64()), (Some(true), None, None));
            let p = e.keeper_progress(&room);
            assert_eq!((p["done"].as_i64(), p["total"].as_i64(), p["running"].as_bool()), (Some(8), Some(8), Some(false)));
            assert_eq!(p["older_saved"].as_i64(), Some(3));
            // Gone over: nothing asked again.
            assert!(with_snapchat(|_| Ok(()), || run_keeper(&e)).is_empty());
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Older messages Snapchat no longer has (deleted once viewed) are passed over quietly:
    /// each asked once, never put back to try again, never counted as refused or lost, no pause;
    /// after a run of them the older ones are taken as gone, but for those someone else saved.
    #[test]
    fn older_messages_snapchat_no_longer_has_are_passed_quietly() {
        let (e, dir, _) = engine("snapback-gone");
        crate::premium::with_tier("plus", || {
            let (room, _) = e.inbox.room_for("snapchat", "", "11111111-2222-3333-4444-999999999999", true, "Jon");
            let now = now_ms();
            snap_text(&e, &room, "100", now - 20 * 3600_000, false, json!({ "saved_other": true, "saved": true }));
            for i in 0..12 {
                snap_text(&e, &room, &(200 + i).to_string(), now - 10 * 3600_000 + i * 60_000, false, json!({}));
            }
            snap_text(&e, &room, "300", now - 3600_000, false, json!({}));
            let ev = |r: &str| e.inbox.event_of(&room, r).unwrap();
            let kept = ev("100");
            let lost = ev("211");
            e.set_snap_auto_save(json!({ "on": true, "older": true }).to_string()).unwrap();
            let asked = with_snapchat(
                move |id| {
                    if id == kept {
                        Ok(())
                    } else if id == lost {
                        Err("Message not found.".into())
                    } else {
                        Err("Snapchat refused the change.".into())
                    }
                },
                || run_keeper(&e),
            );
            // The newest, then 211 (not found) and 210 down: misses in a row; then only the one
            // an other saved.
            let mut want = vec![ev("300")];
            want.extend((0..12).rev().take(BACK_MISSES as usize - 1).map(|i| ev(&(200 + i).to_string())));
            want.push(ev("100"));
            assert_eq!(asked, want);
            let st = e.keeper_state(&room).unwrap();
            assert_eq!((st["bk"]["gone"].as_i64(), st["bk"]["deep"].as_bool(), st["bk"]["saved"].as_i64()), (Some(BACK_MISSES), Some(true), Some(1)));
            let n = |k: &str| st[k].as_i64().unwrap_or(0);
            assert_eq!((n("refused"), n("gone"), n("failed")), (0, 0, 0), "not lost, refused nor failed");
            assert!(st["later"].as_array().is_none_or(Vec::is_empty), "nothing to try again");
            assert!(st["pause_until"].is_null());
            let p = e.keeper_progress(&room);
            assert_eq!((p["gone"].as_i64(), p["retrying"].as_i64(), p["done"].as_i64(), p["total"].as_i64()), (Some(0), Some(0), Some(14), Some(14)));
            // Never asked again.
            assert!(with_snapchat(|_| Err("Snapchat refused the change.".into()), || run_keeper(&e)).is_empty());
            // A new message refused is still tried again later, as before.
            snap_text(&e, &room, "400", now_ms(), false, json!({}));
            let asked = with_snapchat(|_| Err("Snapchat refused the change.".into()), || run_keeper(&e));
            assert_eq!(asked, vec![ev("400")]);
            assert_eq!(later_count(&e.keeper_state(&room).unwrap(), "refused"), 1);
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat already followed by the previous version (from its place on, state 2) goes back
    /// over its older messages once; a save the network didn't answer is put back and tried
    /// again, as before.
    #[test]
    fn a_chat_already_followed_gets_its_older_messages_once() {
        let (e, dir, _) = engine("snapback-migrate");
        crate::premium::with_tier("plus", || {
            let (room, _) = e.inbox.room_for("snapchat", "", "11111111-2222-3333-4444-aaaaaaaaaaaa", true, "Kim");
            let now = now_ms();
            snap_text(&e, &room, "1", now - 3 * 3600_000, false, json!({}));
            snap_text(&e, &room, "2", now - 2 * 3600_000, false, json!({}));
            e.set_snap_auto_save(json!({ "on": true, "older": true }).to_string()).unwrap();
            let seq = e.max_rowid();
            let old = json!({ "v": 2, "seq": seq, "floor": now - 3600_000, "started": 1, "from": "app", "finished": true });
            e.inbox.set_setting(&keeper_key(&room), &old.to_string());
            let ev = |r: &str| e.inbox.event_of(&room, r).unwrap();
            // The network down: tried, put back, the keeper goes on with what it can.
            let asked = with_snapchat(|_| Err("operation timed out".into()), || {
                assert!(e.keeper_tick().is_some());
            });
            assert_eq!(asked, vec![ev("2")]);
            let st = e.keeper_state(&room).unwrap();
            assert_eq!((st["v"].as_i64(), st["bk"]["seq"].as_i64()), (Some(STATE_V), Some(seq)));
            assert_eq!(later_count(&st, "failed"), 1);
            // The list of those to try again goes before the older messages.
            let asked = with_snapchat(|_| Ok(()), || run_keeper(&e));
            assert_eq!(asked, vec![ev("2"), ev("1")]);
            let st = e.keeper_state(&room).unwrap();
            assert_eq!((st["saved"].as_i64(), st["bk"]["saved"].as_i64(), later_count(&st, "failed")), (Some(2), Some(1), 0));
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_are_logged_by_kind_only() {
        assert_eq!(save_shape(&json!({ "msgtype": "m.text", "body": "secret" })), "text");
        assert_eq!(save_shape(&json!({ "msgtype": "m.video", "com.omnichat.view_once": "replayed", "com.omnichat.snap": { "kind": "video" } })), "video Snap");
        assert_eq!(save_shape(&json!({ "msgtype": "m.image", "com.omnichat.snap": { "kind": "photo" } })), "photo Snap");
        assert_eq!(save_shape(&json!({ "msgtype": "m.audio" })), "voice note");
    }

}
