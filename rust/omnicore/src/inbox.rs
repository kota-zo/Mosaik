//! The inbox: every network's chats and messages in one SQLite database, with the same
//! schema as the app has always read (core/local/schema.sql, shared with the Go engine).
//! Network modules write here; the engine API reads it and answers the app in JSON.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

/// The user, as a sender. Same ID as the Go engine, so the app's checks keep working.
pub const ME: &str = "@me:omni.local";
const SERVER: &str = "omni.local";

const SCHEMA: &str = include_str!("schema.sql");

/// Only in the Rust engine: where a message or chat lives on its network.
const RS_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS rs_message (
    event_id      TEXT PRIMARY KEY,
    room_id       TEXT NOT NULL,
    remote_id     TEXT NOT NULL,
    remote_sender TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX IF NOT EXISTS rs_message_remote ON rs_message (room_id, remote_id);
CREATE TABLE IF NOT EXISTS snap_deleted (
    login_id TEXT NOT NULL,
    portal_id TEXT NOT NULL,
    remote_id INTEGER NOT NULL,
    PRIMARY KEY(login_id, portal_id, remote_id)
);
CREATE TABLE IF NOT EXISTS rs_media (
    uri    TEXT PRIMARY KEY,
    room_id TEXT NOT NULL,
    source TEXT NOT NULL            -- network data to download it later (JSON)
);
"#;

/// The highest rowid an event had when it was deleted: SQLite would give it again to the next
/// message, which whoever follows the order of arrival (the chat keeper) would then pass by.
/// Made from the keeper's places the first time (a deletion before this version).
const ARRIVAL: &str = "
CREATE TABLE IF NOT EXISTS event_arrival (one INTEGER PRIMARY KEY CHECK (one = 1), high INTEGER NOT NULL);
INSERT OR IGNORE INTO event_arrival (one, high)
    SELECT 1, COALESCE(MAX(CAST(json_extract(value, '$.seq') AS INTEGER)), 0) FROM setting
    WHERE (key LIKE 'keeper.%' OR key = 'snap_auto_save.since') AND json_valid(value);
CREATE TRIGGER IF NOT EXISTS event_arrival_kept BEFORE DELETE ON event WHEN OLD.rowid = (SELECT MAX(rowid) FROM event)
BEGIN UPDATE event_arrival SET high = MAX(high, OLD.rowid); END;
";
/// The rowid of the next event (see `ARRIVAL`).
const NEXT_ARRIVAL: &str = "(SELECT MAX(COALESCE((SELECT MAX(rowid) FROM event), 0), COALESCE((SELECT high FROM event_arrival), 0)) + 1)";

/// Lookups the engine makes all the time, without reading the whole table: a network's chat by
/// its ID there (each incoming message), the chat list of one network, a chat's reactions and
/// a person's chats (deleting an account, finding someone's chat).
const INDEXES: &str = r#"
CREATE INDEX IF NOT EXISTS room_portal ON room (network, login_id, portal_id);
CREATE INDEX IF NOT EXISTS room_network_ts ON room (network, last_ts);
CREATE INDEX IF NOT EXISTS room_last_event ON room (last_event);
CREATE INDEX IF NOT EXISTS reaction_room ON reaction (room_id);
CREATE INDEX IF NOT EXISTS member_user ON member (user_id);
"#;

/// Gets every change, as the JSON the app already handles.
#[uniffi::export(with_foreign)]
pub trait ChangeListener: Send + Sync {
    fn on_change(&self, change_json: String);
}

pub struct Inbox {
    db: Mutex<Connection>,
    pub media_dir: PathBuf,
    listener: Arc<dyn ChangeListener>,
    /// The key secret settings are sealed with (the PC's, kept in the system's keyring); none
    /// on Android, where the app's private storage keeps them.
    vault: std::sync::RwLock<Option<[u8; 32]>>,
    /// Who else hears every change (the paired-device link).
    tap: std::sync::RwLock<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
    /// The chats of the private space and its session (private_space.rs).
    pub private: crate::private_space::PrivateState,
}

/// Settings that hold a login: sealed when the device has a vault key.
pub fn is_secret_setting(key: &str) -> bool {
    key.ends_with(".cookies") || key.ends_with(".token") || key.ends_with(".native.device") || (key.starts_with("slack") && key.ends_with(".teams")) || key.starts_with("link.key") || key.starts_with("mcp.remote.")
}

const SEALED: &str = "sealed1:";

/// Settings keyed `<prefix><room>` that belong to the chat itself, moved along when a duplicate
/// chat is merged into another (network cursors and the keeper's place are not).
const ROOM_SETTING_PREFIXES: [&str; 4] = ["theme.", "wa.community.", "blocked.", "ghost.unsent."];

/// The setting listing the chats merged lately: `[[src, dst, ts], …]`, oldest first.
const MERGED_KEY: &str = "rooms.merged";
/// How long, and how many, merges are told again to the app at each start.
const MERGED_KEEP_MS: i64 = 30 * 24 * 3600 * 1000;
const MERGED_KEEP: usize = 100;

/// The merged-chats list with this merge added, the old ones dropped (JSON without quotes:
/// room IDs are letters, digits and `!:.-_`).
fn merged_log(old: Option<&str>, src: &str, dst: &str, now: i64) -> String {
    let mut list: Vec<(String, String, i64)> = old.and_then(|o| serde_json::from_str(o).ok()).unwrap_or_default();
    list.retain(|(_, _, ts)| now - ts < MERGED_KEEP_MS);
    list.push((src.to_string(), dst.to_string(), now));
    let skip = list.len().saturating_sub(MERGED_KEEP);
    serde_json::to_string(&list[skip..]).unwrap_or_else(|_| "[]".into())
}

/// The chat on screen ("" for none) and whether contact activity (Premium) may follow the
/// others: without it, "typing…" is only passed on for the chat on screen, so a modified app
/// can't log who types in the background.
fn viewing_room() -> &'static Mutex<String> {
    static ROOM: std::sync::OnceLock<Mutex<String>> = std::sync::OnceLock::new();
    ROOM.get_or_init(Default::default)
}
pub static ACTIVITY_ALLOWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Bumped at each new or changed message: the chat keeper (engine_chat.rs) looks at its chats
/// again only when it moved.
pub static EVENTS_SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Messages changed in place (`event_update`) since the chat keeper last looked: it looks at
/// once at those it was waiting for (a Snap opened on the phone, a message now readable) rather
/// than at its next round. Bounded: past it, the keeper's regular round covers them.
fn changed_events() -> &'static Mutex<std::collections::HashSet<String>> {
    static CHANGED: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    CHANGED.get_or_init(Default::default)
}
const CHANGED_MAX: usize = 4096;

pub(crate) fn note_changed(event: &str) {
    let mut set = changed_events().lock().unwrap_or_else(|e| e.into_inner());
    if set.len() < CHANGED_MAX {
        set.insert(event.to_string());
    }
}

/// The messages changed since the last call (and forgets them).
pub(crate) fn take_changed() -> std::collections::HashSet<String> {
    std::mem::take(&mut *changed_events().lock().unwrap_or_else(|e| e.into_inner()))
}

pub fn set_viewing_room(room: &str) {
    *viewing_room().lock().unwrap_or_else(|e| e.into_inner()) = room.to_string();
}

/// The chat on screen ("" for none).
pub fn viewing_room_id() -> String {
    viewing_room().lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn presence_map() -> &'static Mutex<std::collections::HashMap<String, Value>> {
    static MAP: std::sync::OnceLock<Mutex<std::collections::HashMap<String, Value>>> = std::sync::OnceLock::new();
    MAP.get_or_init(Default::default)
}

/// Whether link previews are made for what the user sends (the privacy setting "Link
/// previews"): a preview made here opens the link from this device, which the site sees; off,
/// none is made, and the networks that make one on their side are asked not to. On unless
/// set off (the older WhatsApp-only setting counts too).
pub fn link_previews_on(inbox: &Inbox) -> bool {
    match inbox.setting("link_previews").as_deref() {
        Some(v) => v != "0",
        None => inbox.setting("wa.link_previews").as_deref() != Some("0"),
    }
}

/// A pinned chat's tag (Matrix's favourite).
pub const TAG_PINNED: &str = "m.favourite";
/// An archived chat's tag.
pub const TAG_ARCHIVED: &str = "fi.omnichat.archived";

/// A chat's place and sound as a network says it (None: not said).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct NetChatState {
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
    /// 0: not muted, -1: muted with no end, else when the mute ends (ms).
    pub muted_until: Option<i64>,
    pub unread_mark: Option<bool>,
}

/// Whether a chat's mute (`muted_until`: 0 not muted, -1 for good, else its end in ms) lets a
/// notification through at `now`. The chat's own choice wins over it: off never notifies, on
/// notifies even while muted.
pub fn notify_allowed(muted_until: i64, choice: Option<bool>, now: i64) -> bool {
    choice.unwrap_or(muted_until >= 0 && muted_until <= now)
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn random_id(n: usize) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = vec![0u8; n];
    let _ = getrandom::getrandom(&mut bytes);
    bytes.iter().map(|b| ABC[*b as usize % ABC.len()] as char).collect()
}

/// A content's mark for what the network's own app doesn't show (a status Snapchat keeps to
/// itself, a signal): its value says what it was, for logs and later versions.
pub const HIDDEN: &str = "com.omnichat.hidden";

/// A chat's latest shown line (event, time): what its list entry shows.
fn last_shown(db: &rusqlite::Connection, room: &str) -> Option<(String, i64)> {
    db.query_row(
        "SELECT event_id, ts FROM event WHERE room_id=? AND state_key IS NULL AND redacted=0
           AND type IN ('m.room.message', 'm.sticker', 'org.matrix.msc3381.poll.start')
           AND event_id NOT IN (SELECT event_id FROM hidden) ORDER BY ts DESC, rowid DESC LIMIT 1",
        [room],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .ok()
    .flatten()
}

/// Whether a content is one the network's app doesn't show (see [HIDDEN]).
pub fn is_hidden_content(content: &Value) -> bool {
    content.get(HIDDEN).is_some_and(|v| !v.is_null() && *v != Value::Bool(false))
}

/// A message as a network module hands it over.
pub struct NewMessage<'a> {
    pub room: &'a str,
    pub remote_id: &'a str,
    /// The sender's ID on the network ("" for the user).
    pub remote_sender: &'a str,
    pub mine: bool,
    pub ts: i64,
    pub content: Value,
    pub status: &'a str,
    /// Live (notify) or from history (silent).
    pub live: bool,
}

impl Inbox {
    pub fn open(dir: &Path, listener: Arc<dyn ChangeListener>) -> rusqlite::Result<Self> {
        let media_dir = dir.join("media");
        let _ = std::fs::create_dir_all(&media_dir);
        let db = crate::at_rest::open_db(&dir.join("inbox.db"))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;")?;
        db.execute_batch(SCHEMA)?;
        db.execute_batch(RS_SCHEMA)?;
        db.execute_batch(crate::private_space::SCHEMA)?;
        db.execute_batch(crate::engine_paid::SCHEMA)?;
        // Server channels (Discord): the server's name, and the unread messages that concern
        // the user. Added to older databases; read again, their mentions go too.
        let _ = db.execute_batch("ALTER TABLE room ADD COLUMN server TEXT NOT NULL DEFAULT ''");
        let _ = db.execute_batch("ALTER TABLE room ADD COLUMN mentions INTEGER NOT NULL DEFAULT 0");
        let _ = db.execute_batch("ALTER TABLE room ADD COLUMN is_request INTEGER NOT NULL DEFAULT 0");
        let _ = db.execute_batch("ALTER TABLE mcp_credit ADD COLUMN confirmed INTEGER NOT NULL DEFAULT 0");
        let _ = db.execute_batch(INDEXES);
        db.execute_batch(ARRIVAL)?;
        // Repair any room whose last_event is empty, missing, redacted, or older than its newest
        // visible message (e.g. after clock skew, redactions, or feed-only timestamps).
        let _ = db.execute_batch(
            "UPDATE room SET last_event = COALESCE(
                (SELECT e.event_id FROM event e
                 WHERE e.room_id = room.room_id AND e.state_key IS NULL AND e.redacted = 0
                   AND e.type IN ('m.room.message', 'm.sticker', 'org.matrix.msc3381.poll.start')
                   AND e.event_id NOT IN (SELECT event_id FROM hidden)
                 ORDER BY e.ts DESC, e.rowid DESC LIMIT 1),
                room.last_event
             )
             WHERE EXISTS (
                SELECT 1 FROM event e
                WHERE e.room_id = room.room_id AND e.state_key IS NULL AND e.redacted = 0
                  AND e.type IN ('m.room.message', 'm.sticker', 'org.matrix.msc3381.poll.start')
                  AND e.event_id NOT IN (SELECT event_id FROM hidden)
                  AND e.ts > COALESCE((SELECT cur.ts FROM event cur WHERE cur.event_id = room.last_event AND cur.redacted = 0), 0)
             );",
        );
        db.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS room_mentions_read AFTER UPDATE OF unread ON room WHEN NEW.unread=0 AND NEW.mentions<>0
             BEGIN UPDATE room SET mentions=0 WHERE room_id=NEW.room_id; END;",
        )?;
        // Full-text search (fts.rs): a search without it still works, slower.
        if let Err(e) = crate::fts::setup(&db) {
            log::warn!("search index: {e}");
        }
        let inbox = Self { db: Mutex::new(db), media_dir, listener, vault: Default::default(), tap: Default::default(), private: Default::default() };
        inbox.private.load(&inbox.db())?;
        inbox.replay_merged_rooms();
        Ok(inbox)
    }

    #[cfg(test)]
    pub(crate) fn in_memory(listener: Arc<dyn ChangeListener>) -> rusqlite::Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(SCHEMA)?;
        db.execute_batch(RS_SCHEMA)?;
        db.execute_batch(crate::private_space::SCHEMA)?;
        db.execute_batch(crate::engine_paid::SCHEMA)?;
        let _ = db.execute_batch("ALTER TABLE room ADD COLUMN server TEXT NOT NULL DEFAULT ''");
        let _ = db.execute_batch("ALTER TABLE room ADD COLUMN mentions INTEGER NOT NULL DEFAULT 0");
        let _ = db.execute_batch("ALTER TABLE room ADD COLUMN is_request INTEGER NOT NULL DEFAULT 0");
        let _ = db.execute_batch("ALTER TABLE mcp_credit ADD COLUMN confirmed INTEGER NOT NULL DEFAULT 0");
        let _ = db.execute_batch(INDEXES);
        db.execute_batch(ARRIVAL)?;
        // Repair any room whose last_event is empty, missing, redacted, or older than its newest
        // visible message (e.g. after clock skew, redactions, or feed-only timestamps).
        let _ = db.execute_batch(
            "UPDATE room SET last_event = COALESCE(
                (SELECT e.event_id FROM event e
                 WHERE e.room_id = room.room_id AND e.state_key IS NULL AND e.redacted = 0
                   AND e.type IN ('m.room.message', 'm.sticker', 'org.matrix.msc3381.poll.start')
                   AND e.event_id NOT IN (SELECT event_id FROM hidden)
                 ORDER BY e.ts DESC, e.rowid DESC LIMIT 1),
                room.last_event
             )
             WHERE EXISTS (
                SELECT 1 FROM event e
                WHERE e.room_id = room.room_id AND e.state_key IS NULL AND e.redacted = 0
                  AND e.type IN ('m.room.message', 'm.sticker', 'org.matrix.msc3381.poll.start')
                  AND e.event_id NOT IN (SELECT event_id FROM hidden)
                  AND e.ts > COALESCE((SELECT cur.ts FROM event cur WHERE cur.event_id = room.last_event AND cur.redacted = 0), 0)
             );",
        );
        crate::fts::setup(&db)?;
        Ok(Self { db: Mutex::new(db), media_dir: PathBuf::new(), listener, vault: Default::default(), tap: Default::default(), private: Default::default() })
    }

    pub fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn emit(&self, kind: &str, room: &str, event: &str, network: &str, data: Option<Value>) {
        if kind == "typing"
            && !ACTIVITY_ALLOWED.load(std::sync::atomic::Ordering::Relaxed)
            && *viewing_room().lock().unwrap_or_else(|e| e.into_inner()) != room
        {
            return;
        }
        if kind == "event" {
            EVENTS_SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            crate::engine_chat::nudge();
        } else if kind == "event_update" && !event.is_empty() {
            note_changed(event);
            crate::engine_chat::nudge();
        }
        let mut o = json!({ "kind": kind });
        if !room.is_empty() {
            o["room_id"] = json!(room);
        }
        if !event.is_empty() {
            o["event_id"] = json!(event);
        }
        if !network.is_empty() {
            o["network"] = json!(network);
        }
        if let Some(d) = data {
            o["data"] = d;
        }
        // A chat of the private space: never to the paired computer, to the app only as the
        // private space allows (private_space.rs).
        if self.private.has(room) {
            if let Some(text) = self.private.app_change(kind, &mut o) {
                self.listener.on_change(text);
            }
            return;
        }
        let text = o.to_string();
        if let Some(tap) = self.tap.read().unwrap_or_else(|e| e.into_inner()).clone() {
            tap(&text);
        }
        self.listener.on_change(text);
    }

    /// A call's change (`data`: the call as the app reads it), as the private space lets it be
    /// shown ([show] decided as it started ringing, `PrivateState::call_show`). Never to the
    /// paired computer unless `Normal`.
    pub fn emit_call(&self, network: &str, show: crate::private_space::CallShow, mut data: Value) {
        use crate::private_space::{CallShow, NEUTRAL_CALLER};
        let o = match show {
            CallShow::Normal => return self.emit("call", "", "", network, Some(data)),
            CallShow::Silent => return,
            CallShow::Private => json!({ "kind": "call", "network": network, "data": data, "private": true }),
            CallShow::Neutral => {
                // Nothing of the person: no name, no chat, nor the code a secure call shows (it
                // is the peer's too).
                data["name"] = json!(NEUTRAL_CALLER);
                if let Some(d) = data.as_object_mut() {
                    d.remove("emojis");
                    d.remove("room");
                }
                json!({ "kind": "call", "network": network, "data": data })
            }
        };
        self.listener.on_change(o.to_string());
    }

    /// The chat with one person on a network's account: the first of [portals] that is a chat
    /// here, else a one-to-one chat whose member is [user] (their ID on the network). Empty
    /// when none (a call from someone with no chat here).
    pub fn dm_room_of(&self, network: &str, login: &str, portals: &[String], user: &str) -> String {
        let db = self.db();
        for p in portals.iter().filter(|p| !p.is_empty()) {
            let found: Option<String> = db
                .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", params![network, login, p], |r| r.get(0))
                .optional()
                .ok()
                .flatten();
            if let Some(r) = found {
                return r;
            }
        }
        if user.is_empty() {
            return String::new();
        }
        db.query_row(
            "SELECT r.room_id FROM room r JOIN member m ON m.room_id=r.room_id WHERE r.network=?1 AND r.is_dm=1 AND m.user_id=?2 ORDER BY r.login_id=?3 DESC LIMIT 1",
            params![network, Self::user_id(network, user), login],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or_default()
    }

    // ---- Settings ----

    pub fn setting(&self, key: &str) -> Option<String> {
        let v: Option<String> = self.db().query_row("SELECT value FROM setting WHERE key=?", [key], |r| r.get(0)).optional().ok().flatten();
        match v {
            Some(sealed) if sealed.starts_with(SEALED) => self.unseal(&sealed[SEALED.len()..]),
            v => v,
        }
    }

    pub fn set_setting(&self, key: &str, value: &str) {
        let _ = self.try_set_setting(key, value);
    }

    pub fn try_set_setting(&self, key: &str, value: &str) -> rusqlite::Result<()> {
        let sealed;
        let value = if is_secret_setting(key) && let Some(s) = self.seal(value) {
            sealed = s;
            sealed.as_str()
        } else {
            value
        };
        self.db().execute("INSERT INTO setting (key, value) VALUES (?,?) ON CONFLICT (key) DO UPDATE SET value=excluded.value", params![key, value]).map(|_| ())
    }

    /// Whether settings sealed with a vault key are stored here: without that key they can't be
    /// read, and new ones would be kept in the clear.
    pub fn has_sealed(&self) -> bool {
        self.db().query_row("SELECT EXISTS (SELECT 1 FROM setting WHERE value LIKE 'sealed1:%')", [], |r| r.get(0)).unwrap_or(false)
    }

    /// Sets the vault key, and seals the secret settings still kept in the clear.
    pub fn set_vault(&self, key: [u8; 32]) {
        *self.vault.write().unwrap_or_else(|e| e.into_inner()) = Some(key);
        let keys: Vec<String> = {
            let db = self.db();
            let mut st = match db.prepare("SELECT key FROM setting WHERE value NOT LIKE 'sealed1:%'") {
                Ok(s) => s,
                Err(_) => return,
            };
            st.query_map([], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().filter(|k| is_secret_setting(k)).collect()).unwrap_or_default()
        };
        for k in keys {
            if let Some(v) = self.setting(&k) {
                self.set_setting(&k, &v);
            }
        }
    }

    pub fn set_tap(&self, tap: Arc<dyn Fn(&str) + Send + Sync>) {
        *self.tap.write().unwrap_or_else(|e| e.into_inner()) = Some(tap);
    }

    fn seal(&self, plain: &str) -> Option<String> {
        use chacha20poly1305::aead::{Aead, KeyInit};
        let key = (*self.vault.read().unwrap_or_else(|e| e.into_inner()))?;
        let mut nonce = [0u8; 12];
        getrandom::getrandom(&mut nonce).ok()?;
        let ct = chacha20poly1305::ChaCha20Poly1305::new_from_slice(&key).ok()?.encrypt((&nonce).into(), plain.as_bytes()).ok()?;
        let mut out = nonce.to_vec();
        out.extend(ct);
        use base64::Engine as _;
        Some(format!("{SEALED}{}", base64::engine::general_purpose::STANDARD.encode(out)))
    }

    fn unseal(&self, sealed: &str) -> Option<String> {
        use base64::Engine as _;
        use chacha20poly1305::aead::{Aead, KeyInit};
        let key = (*self.vault.read().unwrap_or_else(|e| e.into_inner()))?;
        let raw = base64::engine::general_purpose::STANDARD.decode(sealed).ok()?;
        if raw.len() < 28 {
            return None;
        }
        let (nonce, ct) = raw.split_at(12);
        let nonce: [u8; 12] = nonce.try_into().ok()?;
        let pt = chacha20poly1305::ChaCha20Poly1305::new_from_slice(&key).ok()?.decrypt((&nonce).into(), ct).ok()?;
        String::from_utf8(pt).ok()
    }

    // ---- Copies of a room's rows (a computer reading the phone's chats: link/) ----

    fn rows(&self, sql: &str, args: &[&dyn rusqlite::ToSql]) -> Vec<Value> {
        let db = self.db();
        let Ok(mut st) = db.prepare(sql) else { return vec![] };
        let cols: Vec<String> = st.column_names().map(|c| c.to_string()).collect();
        let rows = st.query_map(args, |r| {
            let mut o = serde_json::Map::new();
            for (i, c) in cols.iter().enumerate() {
                let v = match r.get_ref(i)? {
                    rusqlite::types::ValueRef::Null => Value::Null,
                    rusqlite::types::ValueRef::Integer(n) => json!(n),
                    rusqlite::types::ValueRef::Real(f) => json!(f),
                    rusqlite::types::ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                    rusqlite::types::ValueRef::Blob(_) => Value::Null,
                };
                o.insert(c.clone(), v);
            }
            Ok(Value::Object(o))
        });
        rows.map(|r| r.flatten().collect()).unwrap_or_default()
    }

    /// A room's rows for a copy: the room, its members and their profiles, its receipts, and
    /// messages (the latest `limit`, or those before `before_ts`; plus `event`, if given) with
    /// their reactions and per-person receipts.
    pub fn export_room_rows(&self, room: &str, before_ts: i64, limit: i64, event: &str) -> Value {
        let limit = limit.clamp(1, 500);
        let before = if before_ts > 0 { before_ts } else { i64::MAX };
        let mut events = self.rows("SELECT * FROM event WHERE room_id=?1 AND ts<?2 ORDER BY ts DESC, event_id DESC LIMIT ?3", &[&room, &before, &limit]);
        if !event.is_empty() && !events.iter().any(|e| e["event_id"] == event) {
            events.extend(self.rows("SELECT * FROM event WHERE event_id=?1 AND room_id=?2", &[&event, &room]));
        }
        let ids: Vec<String> = events.iter().filter_map(|e| e["event_id"].as_str().map(String::from)).collect();
        let ids_json = serde_json::to_string(&ids).unwrap_or_default();
        // Every text of the messages' contents: those that name a file are found among them.
        fn texts(v: &Value, out: &mut Vec<String>) {
            match v {
                Value::String(s) if s.len() < 300 => out.push(s.clone()),
                Value::Array(a) => a.iter().for_each(|v| texts(v, out)),
                Value::Object(o) => o.values().for_each(|v| texts(v, out)),
                _ => {}
            }
        }
        let mut uris = vec![];
        for e in &events {
            texts(&serde_json::from_str(e["content"].as_str().unwrap_or("")).unwrap_or_default(), &mut uris);
        }
        let uris = serde_json::to_string(&uris).unwrap_or_default();
        json!({
            "room": self.rows("SELECT * FROM room WHERE room_id=?1", &[&room]),
            "member": self.rows("SELECT * FROM member WHERE room_id=?1", &[&room]),
            "profile": self.rows("SELECT * FROM profile WHERE user_id IN (SELECT user_id FROM member WHERE room_id=?1)", &[&room]),
            "receipt": self.rows("SELECT * FROM receipt WHERE room_id=?1", &[&room]),
            "event": events,
            "reaction": self.rows("SELECT * FROM reaction WHERE room_id=?1 AND target IN (SELECT value FROM json_each(?2))", &[&room, &ids_json]),
            "msg_receipt": self.rows("SELECT * FROM msg_receipt WHERE event_id IN (SELECT value FROM json_each(?1))", &[&ids_json]),
            // Each message's ID on the network: a computer that logs in itself later knows them.
            "rs_message": self.rows("SELECT * FROM rs_message WHERE event_id IN (SELECT value FROM json_each(?1))", &[&ids_json]),
            // Likewise where their files are, which any device of the account can download.
            "rs_media": self.rows("SELECT * FROM rs_media WHERE room_id=?1 AND uri IN (SELECT value FROM json_each(?2))", &[&room, &uris]),
        })
    }

    /// Writes rows from `export_room_rows` (another device's), replacing what is here. A room
    /// that the other device no longer has goes. One transaction: a row that can't be written
    /// leaves the copy as it was. A row already here is updated in place (it keeps its rowid,
    /// which the search index follows, see fts.rs); the reactions and per-person receipts of
    /// the messages sent are the other device's, those it no longer has go. Whether they were written.
    pub fn import_room_rows(&self, room: &str, rows: &Value) -> bool {
        const TABLES: [&str; 9] = ["room", "member", "profile", "receipt", "event", "reaction", "msg_receipt", "rs_message", "rs_media"];
        if rows["room"].as_array().is_some_and(|a| a.is_empty()) {
            self.forget_room(room);
            return true;
        }
        let mut db = self.db();
        let done = (|| -> rusqlite::Result<()> {
            let tx = db.transaction()?;
            let ids: Vec<&str> = rows["event"].as_array().into_iter().flatten().filter_map(|e| e["event_id"].as_str()).collect();
            let ids_json = serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into());
            // Messages this device has by itself (the same ID on the network, another one here).
            let mut have: std::collections::HashSet<&str> = Default::default();
            for m in rows["rs_message"].as_array().into_iter().flatten() {
                let (Some(id), Some(remote)) = (m["event_id"].as_str(), m["remote_id"].as_str()) else { continue };
                if tx.query_row("SELECT 1 FROM rs_message WHERE room_id=?1 AND remote_id=?2 AND event_id<>?3", params![room, remote, id], |_| Ok(())).optional()?.is_some() {
                    have.insert(id);
                }
            }
            if rows["reaction"].is_array() {
                tx.execute("DELETE FROM reaction WHERE room_id=?1 AND target IN (SELECT value FROM json_each(?2))", params![room, ids_json])?;
            }
            if rows["msg_receipt"].is_array() {
                tx.execute("DELETE FROM msg_receipt WHERE event_id IN (SELECT value FROM json_each(?1))", [&ids_json])?;
            }
            for t in TABLES {
                // Only the columns this version has (the other device may be newer).
                let (known, keys): (Vec<String>, Vec<String>) = {
                    let st = tx.prepare(&format!("SELECT * FROM {t} LIMIT 0"))?;
                    let known = st.column_names().map(|c| c.to_string()).collect();
                    let mut keys = vec![];
                    let mut info = tx.prepare(&format!("PRAGMA table_info({t})"))?;
                    for row in info.query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(5)?)))? {
                        let (name, pk) = row?;
                        if pk > 0 {
                            keys.push(name);
                        }
                    }
                    (known, keys)
                };
                for r in rows[t].as_array().into_iter().flatten() {
                    let Some(o) = r.as_object() else { continue };
                    let about = if t == "reaction" { &r["target"] } else { &r["event_id"] };
                    if about.as_str().is_some_and(|id| have.contains(id)) {
                        continue;
                    }
                    let cols: Vec<&String> = o.keys().filter(|k| known.contains(k)).collect();
                    if cols.is_empty() {
                        continue;
                    }
                    let set: Vec<String> = cols.iter().filter(|c| !keys.contains(c)).map(|c| format!("\"{c}\"=excluded.\"{c}\"")).collect();
                    let target = keys.iter().map(|k| format!("\"{k}\"")).collect::<Vec<_>>().join(",");
                    let upsert = if keys.is_empty() || !keys.iter().all(|k| o.contains_key(k)) {
                        // No key to update by: as before, the row replaces any equal one.
                        String::new()
                    } else if set.is_empty() {
                        format!(" ON CONFLICT ({target}) DO NOTHING")
                    } else {
                        format!(" ON CONFLICT ({target}) DO UPDATE SET {}", set.join(","))
                    };
                    let sql = format!(
                        "INSERT {}INTO {t} ({}) VALUES ({}){upsert}",
                        if upsert.is_empty() { "OR REPLACE " } else { "" },
                        cols.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(","),
                        vec!["?"; cols.len()].join(",")
                    );
                    let vals: Vec<rusqlite::types::Value> = cols
                        .iter()
                        .map(|c| match &o[*c] {
                            Value::Null => rusqlite::types::Value::Null,
                            Value::Number(n) if n.is_i64() => rusqlite::types::Value::Integer(n.as_i64().unwrap_or(0)),
                            Value::Number(n) => rusqlite::types::Value::Real(n.as_f64().unwrap_or(0.0)),
                            Value::String(x) => rusqlite::types::Value::Text(x.clone()),
                            v => rusqlite::types::Value::Text(v.to_string()),
                        })
                        .collect();
                    tx.execute(&sql, rusqlite::params_from_iter(vals))?;
                }
            }
            tx.commit()
        })();
        if let Err(e) = &done {
            log::warn!("copying a chat from the other device failed: {e}");
        }
        done.is_ok()
    }

    /// Removes a room copied from another device, with its messages.
    pub fn forget_room(&self, room: &str) {
        let db = self.db();
        for sql in [
            "DELETE FROM msg_receipt WHERE event_id IN (SELECT event_id FROM event WHERE room_id=?1)",
            "DELETE FROM rs_message WHERE room_id=?1",
            "DELETE FROM rs_media WHERE room_id=?1",
            "DELETE FROM reaction WHERE room_id=?1",
            "DELETE FROM receipt WHERE room_id=?1",
            "DELETE FROM event WHERE room_id=?1",
            "DELETE FROM member WHERE room_id=?1",
            "DELETE FROM room WHERE room_id=?1",
        ] {
            let _ = db.execute(sql, [room]);
        }
    }

    /// The rooms of some networks, with their last activity: `[{room_id, network, last_ts}]`.
    pub fn rooms_of(&self, networks: &[&str]) -> Vec<(String, String, i64)> {
        let nets = serde_json::to_string(networks).unwrap_or_default();
        let db = self.db();
        let Ok(mut st) = db.prepare("SELECT room_id, network, last_ts FROM room WHERE network IN (SELECT value FROM json_each(?1))") else { return vec![] };
        st.query_map([nets], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// The latest message before `before` whose ID on the network isn't known here (its time).
    pub fn unidentified_before(&self, room: &str, before: i64) -> Option<i64> {
        self.db()
            .query_row(
                "SELECT MAX(e.ts) FROM event e LEFT JOIN rs_message m USING (event_id) WHERE e.room_id=?1 AND e.ts<?2 AND m.event_id IS NULL AND e.type='m.room.message' AND e.status<>'pending'",
                params![room, before],
                |r| r.get(0),
            )
            .ok()
            .flatten()
    }

    /// The time of the first message of a page of `n` before `before`.
    pub fn page_start(&self, room: &str, before: i64, n: i64) -> Option<i64> {
        self.db().query_row("SELECT MIN(ts) FROM (SELECT ts FROM event WHERE room_id=?1 AND ts<?2 ORDER BY ts DESC LIMIT ?3)", params![room, before, n], |r| r.get(0)).ok().flatten()
    }

    /// The chat of a message.
    pub fn room_of_event(&self, event: &str) -> Option<String> {
        self.db().query_row("SELECT room_id FROM event WHERE event_id=?", [event], |r| r.get(0)).optional().ok().flatten()
    }

    /// The network of a room, or of the room an event is in.
    pub fn network_of(&self, room: &str, event: &str) -> Option<String> {
        let db = self.db();
        if !room.is_empty() {
            return db.query_row("SELECT network FROM room WHERE room_id=?", [room], |r| r.get(0)).optional().ok().flatten();
        }
        db.query_row("SELECT r.network FROM event e JOIN room r ON r.room_id=e.room_id WHERE e.event_id=?", [event], |r| r.get(0)).optional().ok().flatten()
    }

    /// How many messages a room has here before a time (0: all).
    pub fn count_events(&self, room: &str, before_ts: i64) -> i64 {
        let before = if before_ts > 0 { before_ts } else { i64::MAX };
        self.db().query_row("SELECT COUNT(*) FROM event WHERE room_id=? AND ts<?", params![room, before], |r| r.get(0)).unwrap_or(0)
    }

    /// Passes a change as it came (from the paired phone) to the app.
    pub fn emit_raw(&self, change: &str) {
        self.listener.on_change(change.to_string());
    }

    // ---- Rooms ----

    /// The room of a network chat, created on first sight. Returns (room ID, created).
    pub fn room_for(&self, network: &str, login: &str, portal: &str, is_dm: bool, name: &str) -> (String, bool) {
        let db = self.db();
        let found: Option<(String, String)> = db
            .query_row("SELECT room_id, name FROM room WHERE network=? AND login_id=? AND portal_id=?", params![network, login, portal], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .ok()
            .flatten();
        if let Some((id, old)) = found {
            if !name.is_empty() && name != old {
                let _ = db.execute("UPDATE room SET name=? WHERE room_id=?", params![name, id]);
                drop(db);
                self.emit("room", &id, "", network, None);
            }
            return (id, false);
        }
        let id = format!("!{}:{SERVER}", random_id(24));
        if let Err(e) = db.execute(
            "INSERT INTO room (room_id, network, login_id, portal_id, kind, is_dm, name, created_ts) VALUES (?,?,?,?, 'chat', ?,?,?)",
            params![id, network, login, portal, is_dm, name, now_ms()],
        ) {
            // Never an ID for a room that isn't stored: messages filed under it would be
            // invisible. "" lets the caller's writes be refused (see `add_message`).
            log::warn!("storing a new chat failed: {e}");
            return (String::new(), false);
        }
        // The insert trigger runs before the first change or notification.
        if crate::private_space::account_hidden(&db, network, login) {
            self.private.set_room(&id, true);
        }
        drop(db);
        self.emit("room", &id, "", network, None);
        (id, true)
    }

    /// Removes an account's chats from this phone (the account was logged out): messages,
    /// people, reactions, drafts and scheduled messages with them. `legacy` also takes the
    /// chats filed without an account (older versions, which had one account).
    pub fn delete_account_rooms(&self, network: &str, login: &str, legacy: bool) -> usize {
        if login.is_empty() {
            return 0;
        }
        let rooms: Vec<String> = {
            let db = self.db();
            let Ok(mut st) = db.prepare("SELECT room_id FROM room WHERE network=?1 AND (login_id=?2 OR (?3 AND login_id=''))") else { return 0 };
            st.query_map(params![network, login, legacy], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default()
        };
        for room in &rooms {
            let db = self.db();
            // The chat's downloaded media files go with it (a file another chat still uses stays).
            let files: Vec<String> = db
                .prepare("SELECT m.path FROM media m JOIN rs_media r ON r.uri=m.uri WHERE r.room_id=?1")
                .and_then(|mut st| st.query_map([room], |r| r.get(0)).map(|r| r.flatten().collect()))
                .unwrap_or_default();
            let _ = db.execute_batch("BEGIN");
            for sql in [
                // What the account's messages left elsewhere: kept deletions, voice transcripts,
                // receipts, hidden marks, the chat's own settings.
                "DELETE FROM deleted_kept WHERE event_id IN (SELECT event_id FROM event WHERE room_id=?1)",
                "DELETE FROM transcript WHERE event_id IN (SELECT event_id FROM event WHERE room_id=?1)",
                "DELETE FROM msg_receipt WHERE event_id IN (SELECT event_id FROM event WHERE room_id=?1)",
                "DELETE FROM hidden WHERE event_id IN (SELECT event_id FROM event WHERE room_id=?1)",
                "DELETE FROM chat_setting WHERE room_id=?1",
                "DELETE FROM setting WHERE length(key) > length(?1) AND substr(key, -length(?1)) = ?1 AND substr(key, -length(?1) - 1, 1) = '.'",
                "DELETE FROM media WHERE uri IN (SELECT uri FROM rs_media WHERE room_id=?1)",
                "DELETE FROM reaction WHERE room_id=?1",
                "DELETE FROM receipt WHERE room_id=?1",
                "DELETE FROM member WHERE room_id=?1",
                "DELETE FROM draft WHERE room_id=?1",
                "DELETE FROM scheduled WHERE room_id=?1",
                "DELETE FROM starred WHERE room_id=?1",
                "DELETE FROM rs_media WHERE room_id=?1",
                "DELETE FROM rs_message WHERE room_id=?1",
                "DELETE FROM event WHERE room_id=?1",
                "DELETE FROM room WHERE room_id=?1",
            ] {
                let _ = db.execute(sql, [room]);
            }
            let _ = db.execute_batch("COMMIT");
            for f in files {
                let used: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM media WHERE path=?)", [&f], |r| r.get(0)).unwrap_or(true);
                if !used && Path::new(&f).starts_with(&self.media_dir) {
                    let _ = std::fs::remove_file(&f);
                }
            }
            drop(db);
            self.emit("room_deleted", room, "", network, None);
        }
        rooms.len()
    }

    /// Moves a duplicate chat into another one (messages, people, settings) and deletes it.
    /// Messages both have are kept once.
    pub fn merge_rooms(&self, src: &str, dst: &str) -> bool {
        // Room IDs are the engine's own (letters and digits), safe in the statement.
        if src == dst || !src.chars().chain(dst.chars()).all(|c| c.is_ascii_alphanumeric() || "!:.-_".contains(c)) {
            return false;
        }
        // The chat's own settings keyed by its room ID that belong to the chat, not to its place
        // on the network (cursors and the keeper's place stay behind with the old room).
        let keys = ROOM_SETTING_PREFIXES.iter().map(|p| format!("'{p}{src}'")).collect::<Vec<_>>().join(",");
        let db = self.db();
        // Tables a network makes when its client first starts (WhatsApp's polls): moved along
        // only where they exist, so a merge never fails for want of them.
        let has = |t: &str| -> bool {
            db.query_row("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type='table' AND name=?)", [t], |r| r.get(0)).unwrap_or(false)
        };
        let mut optional = String::new();
        for table in ["wa_poll", "wa_poll_vote_wait"] {
            if has(table) {
                optional += &format!("UPDATE OR IGNORE {table} SET room_id='{dst}' WHERE room_id='{src}'; DELETE FROM {table} WHERE room_id='{src}';\n");
            }
        }
        // The transcripts of voice messages (made with the search index, fts.rs): a duplicate's
        // follows the copy kept, before the duplicate goes.
        let dup_optional = if has("transcript") {
            "INSERT OR IGNORE INTO transcript (event_id, text, language, ts) SELECT m.d, t.text, t.language, t.ts FROM merge_dup m JOIN transcript t ON t.event_id=m.s;
             DELETE FROM transcript WHERE event_id IN (SELECT s FROM merge_dup);"
        } else {
            ""
        };
        let network: String = db.query_row("SELECT network FROM room WHERE room_id=?", [src], |r| r.get(0)).unwrap_or_default();
        // The app keeps its own choices about a chat (lock, folders, notes…) under its room ID:
        // told of the merge now, and again at the next start in case it missed it.
        let log = merged_log(db.query_row("SELECT value FROM setting WHERE key=?", [MERGED_KEY], |r| r.get::<_, String>(0)).ok().as_deref(), src, dst, now_ms());
        let sql = format!(
            "BEGIN;
             CREATE TEMP TABLE IF NOT EXISTS merge_dup (s TEXT PRIMARY KEY, d TEXT NOT NULL);
             DELETE FROM merge_dup;
             INSERT INTO merge_dup SELECT s.event_id, MIN(d.event_id) FROM rs_message s JOIN rs_message d ON d.room_id='{dst}' AND d.remote_id=s.remote_id
                 WHERE s.room_id='{src}' GROUP BY s.event_id;
             -- What the user did to a message both chats have stays on the copy kept.
             INSERT OR IGNORE INTO hidden (event_id) SELECT d FROM merge_dup WHERE s IN (SELECT event_id FROM hidden);
             INSERT OR IGNORE INTO deleted_kept (event_id, content, ts) SELECT m.d, k.content, k.ts FROM merge_dup m JOIN deleted_kept k ON k.event_id=m.s;
             INSERT OR IGNORE INTO starred (event_id, room_id, ts) SELECT m.d, '{dst}', st.ts FROM merge_dup m JOIN starred st ON st.event_id=m.s;
             UPDATE receipt SET event_id=(SELECT d FROM merge_dup WHERE s=receipt.event_id) WHERE event_id IN (SELECT s FROM merge_dup);
             UPDATE OR IGNORE msg_receipt SET event_id=(SELECT d FROM merge_dup WHERE s=msg_receipt.event_id) WHERE event_id IN (SELECT s FROM merge_dup);
             -- A scheduled reply to a duplicate quotes the copy kept.
             UPDATE scheduled SET reply_to=(SELECT d FROM merge_dup WHERE s=scheduled.reply_to) WHERE reply_to IN (SELECT s FROM merge_dup);
             {dup_optional}
             DELETE FROM hidden WHERE event_id IN (SELECT s FROM merge_dup);
             DELETE FROM deleted_kept WHERE event_id IN (SELECT s FROM merge_dup);
             DELETE FROM starred WHERE event_id IN (SELECT s FROM merge_dup);
             DELETE FROM msg_receipt WHERE event_id IN (SELECT s FROM merge_dup);
             DELETE FROM event WHERE room_id='{src}' AND event_id IN (SELECT s FROM merge_dup);
             DROP TABLE temp.merge_dup;
             DELETE FROM rs_message WHERE room_id='{src}' AND event_id NOT IN (SELECT event_id FROM event);
             DELETE FROM reaction WHERE room_id='{src}' AND target NOT IN (SELECT event_id FROM event);
             UPDATE event SET room_id='{dst}' WHERE room_id='{src}';
             UPDATE rs_message SET room_id='{dst}' WHERE room_id='{src}';
             UPDATE reaction SET room_id='{dst}' WHERE room_id='{src}';
             UPDATE OR IGNORE member SET room_id='{dst}' WHERE room_id='{src}';
             UPDATE OR IGNORE receipt SET room_id='{dst}' WHERE room_id='{src}';
             UPDATE OR IGNORE draft SET room_id='{dst}' WHERE room_id='{src}';
             UPDATE scheduled SET room_id='{dst}' WHERE room_id='{src}';
             UPDATE starred SET room_id='{dst}' WHERE room_id='{src}';
             UPDATE rs_media SET room_id='{dst}' WHERE room_id='{src}';
             {optional}
             DELETE FROM member WHERE room_id='{src}';
             DELETE FROM receipt WHERE room_id='{src}';
             DELETE FROM draft WHERE room_id='{src}';
             -- The chat's own choices: the kept chat's win.
             INSERT OR IGNORE INTO chat_setting (room_id, key, value, ts) SELECT '{dst}', key, value, ts FROM chat_setting WHERE room_id='{src}';
             DELETE FROM chat_setting WHERE room_id='{src}';
             INSERT OR IGNORE INTO setting (key, value) SELECT substr(key, 1, length(key) - length('{src}')) || '{dst}', value FROM setting WHERE key IN ({keys});
             DELETE FROM setting WHERE key IN ({keys});
             UPDATE room SET
                 name = CASE WHEN name='' THEN (SELECT name FROM room WHERE room_id='{src}') ELSE name END,
                 avatar = CASE WHEN avatar='' THEN (SELECT avatar FROM room WHERE room_id='{src}') ELSE avatar END,
                 tags = CASE WHEN tags='[]' THEN (SELECT tags FROM room WHERE room_id='{src}') ELSE tags END,
                 last_event = COALESCE(
                     (SELECT event_id FROM event WHERE room_id='{dst}' AND state_key IS NULL AND redacted=0 AND event_id NOT IN (SELECT event_id FROM hidden) ORDER BY ts DESC, rowid DESC LIMIT 1),
                     (SELECT event_id FROM event WHERE room_id='{dst}' AND state_key IS NULL ORDER BY ts DESC, rowid DESC LIMIT 1),
                     last_event),
                 last_ts = MAX(last_ts, (SELECT last_ts FROM room WHERE room_id='{src}')),
                 -- Each chat's unread messages are its own: they add up.
                 unread = unread + (SELECT unread FROM room WHERE room_id='{src}'),
                 mentions = mentions + (SELECT mentions FROM room WHERE room_id='{src}'),
                 marked_unread = MAX(marked_unread, (SELECT marked_unread FROM room WHERE room_id='{src}')),
                 read_upto_ts = MAX(read_upto_ts, (SELECT read_upto_ts FROM room WHERE room_id='{src}')),
                 muted_until = MAX(muted_until, (SELECT muted_until FROM room WHERE room_id='{src}'))
               WHERE room_id='{dst}' AND EXISTS (SELECT 1 FROM room WHERE room_id='{src}');
             -- A private or locked chat stays so once merged (both flags are kept for the old ID
             -- too: a chat never comes back into the inbox by itself); its client card follows it.
             INSERT OR IGNORE INTO private_room (room_id, ts) SELECT '{dst}', ts FROM private_room WHERE room_id='{src}';
             INSERT OR IGNORE INTO chat_lock (room_id, ts) SELECT '{dst}', ts FROM chat_lock WHERE room_id='{src}';
             INSERT OR IGNORE INTO paid_item (feature, key, value, ts) SELECT feature, '{dst}', value, ts FROM paid_item WHERE feature='cards' AND key='{src}';
             DELETE FROM paid_item WHERE feature='cards' AND key='{src}';
             DELETE FROM room WHERE room_id='{src}';
             INSERT OR REPLACE INTO setting (key, value) VALUES ('{MERGED_KEY}', '{log}');
             COMMIT;"
        );
        let ok = match db.execute_batch(&sql) {
            Ok(()) => true,
            Err(e) => {
                log::warn!("merging a duplicate chat failed: {e}");
                let _ = db.execute_batch("ROLLBACK;");
                false
            }
        };
        drop(db);
        if ok && self.private.has(src) {
            self.private.set_room(dst, true);
        }
        if ok {
            self.emit("room_merged", dst, "", &network, Some(json!({ "src": src, "dst": dst })));
            self.emit("room", dst, "", "", None);
        }
        ok
    }

    /// The chats merged lately, told again to the app (at each start): what it keeps about a
    /// chat follows it even when the merge happened while it wasn't listening.
    pub fn replay_merged_rooms(&self) {
        let Some(log) = self.setting(MERGED_KEY) else { return };
        let list: Vec<(String, String, i64)> = serde_json::from_str(&log).unwrap_or_default();
        for (src, dst, _) in list {
            self.emit("room_merged", &dst, "", "", Some(json!({ "src": src, "dst": dst })));
        }
    }

    /// (network, login, the chat's ID on its network) of a room.
    pub fn portal(&self, room: &str) -> Option<(String, String, String)> {
        self.db().query_row("SELECT network, login_id, portal_id FROM room WHERE room_id=?", [room], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional().ok().flatten()
    }

    pub fn set_room_field(&self, room: &str, field: &str, value: &str) {
        let field = match field {
            "name" | "avatar" | "topic" => field,
            _ => return,
        };
        let changed = self.db().execute(&format!("UPDATE room SET {field}=? WHERE room_id=? AND {field}<>?"), params![value, room, value]).unwrap_or(0);
        if changed > 0 {
            self.emit("room", room, "", "", None);
        }
    }

    pub fn set_request(&self, room: &str, request: bool) {
        let v: i64 = if request { 1 } else { 0 };
        let changed = self.db().execute("UPDATE room SET is_request=? WHERE room_id=? AND is_request<>?", params![v, room, v]).unwrap_or(0);
        if changed > 0 {
            self.emit("room", room, "", "", None);
        }
    }

    pub fn is_dm(&self, room: &str) -> bool {
        self.db().query_row("SELECT is_dm FROM room WHERE room_id=?", [room], |r| r.get::<_, bool>(0)).unwrap_or(false)
    }

    pub fn is_request(&self, room: &str) -> bool {
        self.db().query_row("SELECT is_request FROM room WHERE room_id=?", [room], |r| r.get::<_, i64>(0)).unwrap_or(0) != 0
    }

    pub fn set_member(&self, room: &str, user: &str, name: &str, avatar: &str) {
        let _ = self.db().execute(
            "INSERT INTO member (room_id, user_id, membership, displayname, avatar) VALUES (?,?,'join',?,?)
             ON CONFLICT (room_id, user_id) DO UPDATE SET displayname=CASE WHEN excluded.displayname<>'' THEN excluded.displayname ELSE displayname END,
             avatar=CASE WHEN excluded.avatar<>'' THEN excluded.avatar ELSE avatar END",
            params![room, user, name, avatar],
        );
    }

    /// One-to-one chats with this person that still have no name take theirs (a chat made
    /// before the person's profile was known).
    pub fn name_unnamed_dms(&self, network: &str, user: &str, name: &str) {
        if name.is_empty() {
            return;
        }
        let rooms: Vec<String> = {
            let db = self.db();
            let Ok(mut st) = db.prepare(
                "SELECT r.room_id FROM room r JOIN member m ON m.room_id=r.room_id WHERE r.network=? AND r.is_dm=1 AND r.name='' AND m.user_id=?",
            ) else { return };
            st.query_map(params![network, user], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
        };
        for room in rooms {
            let _ = self.db().execute("UPDATE room SET name=? WHERE room_id=?", params![name, room]);
            self.emit("room", &room, "", network, None);
        }
    }

    /// Whether this person has a name here (as a member of the chat, or a known profile).
    pub fn has_member_name(&self, room: &str, user: &str) -> bool {
        self.db()
            .query_row(
                "SELECT 1 FROM member WHERE room_id=? AND user_id=? AND displayname<>'' UNION SELECT 1 FROM profile WHERE user_id=? AND displayname<>''",
                params![room, user, user],
                |_| Ok(()),
            )
            .is_ok()
    }

    pub fn set_profile(&self, user: &str, name: &str, avatar: &str) {
        let _ = self.db().execute(
            "INSERT INTO profile (user_id, displayname, avatar) VALUES (?,?,?)
             ON CONFLICT (user_id) DO UPDATE SET displayname=CASE WHEN excluded.displayname<>'' THEN excluded.displayname ELSE displayname END,
             avatar=CASE WHEN excluded.avatar<>'' THEN excluded.avatar ELSE avatar END",
            params![user, name, avatar],
        );
    }

    // ---- Messages ----

    /// The sender ID of a network user, in the app's format.
    pub fn user_id(network: &str, remote: &str) -> String {
        format!("@{network}_{}:{SERVER}", remote.replace([':', '@'], "_"))
    }

    /// A poll someone just voted in comes back to the bottom of its chat, as Instagram shows
    /// it: the same message (never a copy) takes the vote's time, becomes the chat's last line,
    /// and the chat moves up the list. A vote older than the poll's place changes nothing.
    pub fn poll_to_bottom(&self, room: &str, poll_event: &str, ts: i64) -> bool {
        {
            let mut db = self.db();
            let Ok(tx) = db.transaction() else { return false };
            let moved = tx
                .execute("UPDATE event SET ts=?3 WHERE event_id=?1 AND room_id=?2 AND ts<?3 AND redacted=0", params![poll_event, room, ts])
                .unwrap_or(0);
            if moved == 0 {
                return false;
            }
            let _ = tx.execute(
                "UPDATE room SET last_ts=MAX(last_ts, ?2), last_event=CASE WHEN ?2 >= COALESCE((SELECT e.ts FROM event e WHERE e.event_id=room.last_event), 0) THEN ?3 ELSE last_event END
                 WHERE room_id=?1",
                params![room, ts, poll_event],
            );
            if tx.commit().is_err() {
                return false;
            }
        }
        self.emit("event_update", room, poll_event, "", None);
        self.emit("room", room, "", "", None);
        true
    }

    /// A poll put together from lines goes to the time of its own latest line, earlier as well
    /// as later (lines once counted in it were another poll's): when it was the chat's last
    /// line and goes up, the chat's last shown line takes its place.
    pub fn poll_to_time(&self, room: &str, poll_event: &str, ts: i64) -> bool {
        let Ok(Some(now)) = self.db().query_row("SELECT ts FROM event WHERE event_id=? AND room_id=? AND redacted=0", params![poll_event, room], |r| r.get::<_, i64>(0)).optional() else {
            return false;
        };
        if ts >= now {
            return ts > now && self.poll_to_bottom(room, poll_event, ts);
        }
        {
            let mut db = self.db();
            let Ok(tx) = db.transaction() else { return false };
            if tx.execute("UPDATE event SET ts=?3 WHERE event_id=?1 AND room_id=?2", params![poll_event, room, ts]).unwrap_or(0) == 0 {
                return false;
            }
            let was_last: bool = tx.query_row("SELECT last_event=? FROM room WHERE room_id=?", params![poll_event, room], |r| r.get(0)).unwrap_or(false);
            if was_last && let Some((ev, last)) = last_shown(&tx, room) {
                let _ = tx.execute("UPDATE room SET last_event=?2, last_ts=?3 WHERE room_id=?1", params![room, ev, last]);
            }
            if tx.commit().is_err() {
                return false;
            }
        }
        self.emit("event_update", room, poll_event, "", None);
        self.emit("room", room, "", "", None);
        true
    }

    /// Someone's answer to a poll (their latest one counts).
    pub fn poll_response(&self, room: &str, poll_event: &str, sender: &str, answers: &[String], ts: i64) {
        let event = format!("${}:{SERVER}", random_id(32));
        let content = json!({
            "m.relates_to": { "rel_type": "m.reference", "event_id": poll_event },
            "org.matrix.msc3381.poll.response": { "answers": answers },
        });
        let _ = self.db().execute(
            &format!("INSERT INTO event (rowid, event_id, room_id, sender, type, content, ts, status) VALUES ({NEXT_ARRIVAL},?,?,?,'org.matrix.msc3381.poll.response',?,?,'')"),
            params![event, room, sender, content.to_string(), ts],
        );
        self.emit("event_update", room, poll_event, "", None);
    }

    pub fn event_of(&self, room: &str, remote_id: &str) -> Option<String> {
        self.db().query_row("SELECT event_id FROM rs_message WHERE room_id=? AND remote_id=?", params![room, remote_id], |r| r.get(0)).optional().ok().flatten()
    }

    /// Who wrote a message, by its network ID: `Some(None)` for the user's own, `Some(Some(id))`
    /// for someone else's (their network ID), `None` for a message not stored.
    pub fn author_of(&self, room: &str, remote_id: &str) -> Option<Option<String>> {
        self.db()
            .query_row(
                "SELECT e.sender, r.remote_sender FROM rs_message r JOIN event e ON e.event_id=r.event_id WHERE r.room_id=? AND r.remote_id=?",
                params![room, remote_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .ok()
            .flatten()
            .map(|(sender, remote)| if sender == ME { None } else { Some(remote) })
    }

    /// (room, remote message ID, remote sender) of an event.
    pub fn remote_of(&self, event: &str) -> Option<(String, String, String)> {
        self.db().query_row("SELECT room_id, remote_id, remote_sender FROM rs_message WHERE event_id=?", [event], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional().ok().flatten()
    }

    /// Stores a message once (by its network ID). Returns its event ID when new.
    pub fn add_message(&self, network: &str, m: NewMessage) -> Option<String> {
        if m.room.is_empty() {
            return None;
        }
        let event = format!("${}:{SERVER}", random_id(32));
        let quiet: bool;
        let sender = if m.mine { ME.to_string() } else { Self::user_id(network, m.remote_sender) };
        let ty = if m.content.get("msgtype").is_none() && m.content.get("org.matrix.msc3381.poll.start").is_some() { "org.matrix.msc3381.poll.start" } else { "m.room.message" };
        {
            let mut db = self.db();
            let tx = db.transaction().ok()?;
            let inserted = tx.execute(
                "INSERT INTO rs_message (event_id, room_id, remote_id, remote_sender) VALUES (?,?,?,?) ON CONFLICT(room_id,remote_id) DO NOTHING",
                params![event, m.room, m.remote_id, m.remote_sender],
            ).ok()?;
            if inserted == 0 {
                return None;
            }
            tx.execute(
                &format!("INSERT INTO event (rowid, event_id, room_id, sender, type, content, ts, status) VALUES ({NEXT_ARRIVAL},?,?,?,?,?,?,?)"),
                params![event, m.room, sender, ty, m.content.to_string(), m.ts, if m.mine { m.status } else { "" }],
            ).ok()?;
            // What the network's own app doesn't show (see `HIDDEN`): kept, so it is stored once,
            // but never shown, never the chat's last line, never moving it up, never notified.
            if is_hidden_content(&m.content) {
                tx.execute("INSERT OR IGNORE INTO hidden (event_id) VALUES (?)", [&event]).ok()?;
                tx.commit().ok()?;
                return Some(event);
            }
            let server: bool = tx.query_row("SELECT server<>'' FROM room WHERE room_id=?", [m.room], |r| r.get(0)).unwrap_or(false);
            quiet = server && !m.mine;
            let cur_last_ts: i64 = tx
                .query_row(
                    "SELECT COALESCE((SELECT e.ts FROM event e WHERE e.event_id=r.last_event AND e.redacted=0), 0) FROM room r WHERE r.room_id=?",
                    [m.room],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            let replaces_last = m.ts >= cur_last_ts;
            if m.mine && m.status == "pending" {
                // Being sent from here: shown as the last line, but the chat is read up to it
                // only once the network accepted it (`sent`): a send that fails or never
                // leaves (a quick reply from a notification) does not mark the chat read.
                if replaces_last {
                    tx.execute("UPDATE room SET last_ts=MAX(last_ts, ?1), last_event=?2 WHERE room_id=?3", params![m.ts, event, m.room]).ok()?;
                } else {
                    tx.execute("UPDATE room SET last_ts=MAX(last_ts, ?1) WHERE room_id=?2", params![m.ts, m.room]).ok()?;
                }
            } else if m.mine {
                if replaces_last {
                    tx.execute(
                        "UPDATE room SET last_ts=MAX(last_ts, ?1), last_event=?2, unread=CASE WHEN ?1>=last_ts THEN 0 ELSE unread END, read_upto_ts=MAX(read_upto_ts, ?1) WHERE room_id=?3",
                        params![m.ts, event, m.room],
                    ).ok()?;
                } else {
                    tx.execute(
                        "UPDATE room SET last_ts=MAX(last_ts, ?1), unread=CASE WHEN ?1>=last_ts THEN 0 ELSE unread END, read_upto_ts=MAX(read_upto_ts, ?1) WHERE room_id=?2",
                        params![m.ts, m.room],
                    ).ok()?;
                }
            } else if server {
                // A server channel: shown as its last message, but it neither moves up nor
                // counts as unread (`server_bump` does, for what concerns the user).
                if replaces_last {
                    tx.execute("UPDATE room SET last_event=?1 WHERE room_id=?2", params![event, m.room]).ok()?;
                }
            } else if replaces_last {
                tx.execute(
                    "UPDATE room SET last_ts=MAX(last_ts, ?1), last_event=?2, unread=unread+(CASE WHEN ?1>read_upto_ts AND ?3 THEN 1 ELSE 0 END) WHERE room_id=?4",
                    params![m.ts, event, m.live, m.room],
                ).ok()?;
            } else {
                // Even if an incoming live message has a slightly earlier server timestamp than
                // the phone's clock (or feed last_ts), still count it as unread!
                tx.execute(
                    "UPDATE room SET last_ts=MAX(last_ts, ?1), unread=unread+(CASE WHEN ?1>read_upto_ts AND ?2 THEN 1 ELSE 0 END) WHERE room_id=?3",
                    params![m.ts, m.live, m.room],
                ).ok()?;
            }
            tx.commit().ok()?;
        }
        self.emit("event", m.room, &event, network, None);
        if m.live && !m.mine && !quiet {
            let read_upto: i64 = self.db().query_row("SELECT read_upto_ts FROM room WHERE room_id=?", [m.room], |r| r.get(0)).unwrap_or(0);
            // Already read on another device (a catch-up after it was read there): no notification.
            if self.notifies(m.room) && m.ts > read_upto {
                self.emit("notify", m.room, &event, network, None);
            }
        }
        Some(event)
    }

    /// A server channel's message that concerns the user (`mention`) or one of a channel they
    /// follow: the chat moves up to it and, unless read, counts it.
    pub fn server_bump(&self, room: &str, ts: i64, mention: bool, unread: bool) {
        let _ = self.db().execute(
            "UPDATE room SET last_ts=MAX(last_ts, ?2), unread=unread+?3, mentions=mentions+?4 WHERE room_id=?1",
            params![room, ts, unread as i64, (unread && mention) as i64],
        );
        self.emit("room", room, "", "", None);
    }

    /// Marks a room as a server's channel (Discord): its server's name and ID.
    pub fn set_server(&self, room: &str, server: &str, server_id: &str) {
        let n = self
            .db()
            .execute("UPDATE room SET server=?2, parent=?3 WHERE room_id=?1 AND (server<>?2 OR parent<>?3)", params![room, server, server_id])
            .unwrap_or(0);
        if n > 0 {
            self.emit("room", room, "", "", None);
        }
    }

    /// The user's own message, shown at once while it is being sent.
    pub fn add_pending(&self, network: &str, room: &str, content: Value) -> String {
        let temp = format!("pending-{}", random_id(16));
        self.add_message(network, NewMessage { room, remote_id: &temp, remote_sender: "", mine: true, ts: now_ms(), content, status: "pending", live: false })
            .unwrap_or_default()
    }

    /// The network's copy of a message sent from here, come back before the send's answer: the
    /// message shown while sending (same words, last two minutes) takes its ID instead of a second
    /// one appearing and the first one leaving (the list would jump twice). True when adopted.
    pub fn adopt_pending(&self, room: &str, remote_id: &str, body: &str) -> bool {
        if body.is_empty() {
            return false;
        }
        let event: Option<String> = self
            .db()
            .query_row(
                "SELECT e.event_id FROM event e JOIN rs_message m ON m.event_id=e.event_id
                 WHERE e.room_id=? AND e.sender=? AND e.status='pending' AND m.remote_id LIKE 'pending-%'
                   AND json_extract(e.content, '$.body')=? AND e.ts > ? ORDER BY e.ts ASC LIMIT 1",
                params![room, ME, body, now_ms() - 120_000],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        let Some(event) = event else { return false };
        self.sent(&event, Some(remote_id), None);
        true
    }

    /// The network accepted (with its own ID) or refused a pending message.
    pub fn sent(&self, event: &str, remote_id: Option<&str>, error: Option<&str>) {
        let mut now_read = false;
        let room = {
            let mut db = self.db();
            // One transaction: a half-applied answer would leave the message "pending" or twice.
            let done = (|| -> rusqlite::Result<()> {
                let tx = db.transaction()?;
                match (remote_id, error) {
                    (Some(id), _) => {
                        // The network's copy of this message came back before the send's answer: it
                        // was stored on its own. The message shown while sending takes its place.
                        let echo: Option<String> = tx
                            .query_row(
                                "SELECT e.event_id FROM rs_message e JOIN rs_message p ON p.event_id=? AND e.room_id=p.room_id WHERE e.remote_id=? AND e.event_id<>p.event_id",
                                params![event, id],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if let Some(echo) = echo {
                            tx.execute("UPDATE reaction SET target=? WHERE target=?", params![event, echo])?;
                            tx.execute("UPDATE receipt SET event_id=? WHERE event_id=?", params![event, echo])?;
                            tx.execute("DELETE FROM rs_message WHERE event_id=?", [&echo])?;
                            tx.execute("DELETE FROM event WHERE event_id=?", [&echo])?;
                            tx.execute("UPDATE room SET last_event=? WHERE last_event=?", params![event, echo])?;
                        }
                        tx.execute("UPDATE rs_message SET remote_id=? WHERE event_id=?", params![id, event])?;
                        tx.execute("UPDATE event SET status='sent', status_msg='' WHERE event_id=?", [event])?;
                        // A scheduled message (engine_local.rs) is sent once the network took it.
                        tx.execute("UPDATE scheduled SET state='sent', error='' WHERE event_id=?1 AND event_id<>'' AND state IN ('sending','failed')", [event])?;
                        // Accepted: the chat is read up to it now (as a message sent elsewhere).
                        now_read = tx
                            .query_row("SELECT r.unread>0 AND e.ts>=r.last_ts FROM event e JOIN room r ON r.room_id=e.room_id WHERE e.event_id=?", [event], |r| r.get(0))
                            .optional()?
                            .unwrap_or(false);
                        tx.execute(
                            "UPDATE room SET unread=CASE WHEN e.ts>=room.last_ts THEN 0 ELSE room.unread END, read_upto_ts=MAX(room.read_upto_ts, e.ts)
                             FROM (SELECT room_id, ts FROM event WHERE event_id=?1) e WHERE room.room_id=e.room_id",
                            [event],
                        )?;
                    }
                    (None, e) => {
                        // The sync stream may already have confirmed this send. A late
                        // timeout must not replace that confirmed state with "failed".
                        let n = tx.execute("UPDATE event SET status='failed', status_msg=? WHERE event_id=? AND status='pending'", params![e.unwrap_or(""), event])?;
                        if n > 0 {
                            tx.execute("UPDATE scheduled SET state='failed', error=?1 WHERE event_id=?2 AND event_id<>'' AND state='sending'", params![e.unwrap_or(""), event])?;
                        }
                    }
                }
                tx.commit()
            })();
            if let Err(e) = done {
                log::warn!("storing a send's answer failed: {e}");
                // At least never leave it shown as sending forever.
                let _ = match remote_id {
                    Some(_) => db.execute("UPDATE event SET status='sent', status_msg='' WHERE event_id=? AND status='pending'", [event]),
                    None => db.execute(
                        "UPDATE event SET status='failed', status_msg=? WHERE event_id=? AND status='pending'",
                        params![error.unwrap_or(""), event],
                    ),
                };
            }
            db.query_row("SELECT room_id FROM event WHERE event_id=?", [event], |r| r.get::<_, String>(0)).unwrap_or_default()
        };
        self.emit("message_status", &room, event, "", None);
        if now_read {
            self.emit("room", &room, "", "", None);
        }
    }

    /// A negative delivery receipt with a known remote ID (not a local send timeout).
    /// The remote service may first acknowledge a message ID, then refuse delivery.
    pub(crate) fn delivery_failed(&self, room: &str, remote_id: &str, error: &str) {
        let Some(event) = self.event_of(room, remote_id) else { return };
        let changed = self.db().execute(
            "UPDATE event SET status='failed', status_msg=?1 WHERE event_id=?2 AND status IN ('pending','sent','failed')
             AND (status<>'failed' OR status_msg<>?1)",
            params![error, event],
        ).unwrap_or(0);
        if changed > 0 {
            self.emit("message_status", room, &event, "", None);
        }
    }

    pub fn set_status(&self, room: &str, remote_id: &str, status: &str) {
        if let Some(event) = self.event_of(room, remote_id) {
            let n = self.db().execute("UPDATE event SET status=? WHERE event_id=? AND status<>'read'", params![status, event]).unwrap_or(0);
            if n > 0 {
                self.emit("message_status", room, &event, "", None);
            }
        }
    }

    pub fn edit(&self, room: &str, remote_id: &str, new_content: Value, ts: i64) {
        let Some(event) = self.event_of(room, remote_id) else { return };
        {
            let db = self.db();
            let old: String = db.query_row("SELECT content FROM event WHERE event_id=?", [&event], |r| r.get(0)).unwrap_or_default();
            let mut new_content = new_content;
            // Keep the reply of the original.
            if let Ok(o) = serde_json::from_str::<Value>(&old)
                && let Some(rel) = o.get("m.relates_to") {
                    new_content["m.relates_to"] = rel.clone();
                }
            // A deleted message stays deleted: an edit never brings text back.
            if db.execute("UPDATE event SET content=?, edited_ts=? WHERE event_id=? AND redacted=0", params![new_content.to_string(), ts, event]).unwrap_or(0) == 0 {
                return;
            }
        }
        self.emit("event_update", room, &event, "", None);
    }

    /// A photo's, video's or file's caption changed by its sender: the media stays, its text
    /// changes (an empty caption leaves the file's name, or nothing, as the body).
    pub fn edit_caption(&self, room: &str, remote_id: &str, caption: &str, ts: i64) {
        let Some(event) = self.event_of(room, remote_id) else { return };
        {
            let db = self.db();
            let old: String = db.query_row("SELECT content FROM event WHERE event_id=?", [&event], |r| r.get(0)).unwrap_or_default();
            let Ok(mut c) = serde_json::from_str::<Value>(&old) else { return };
            set_caption(&mut c, caption);
            if db.execute("UPDATE event SET content=?, edited_ts=? WHERE event_id=? AND redacted=0", params![c.to_string(), ts, event]).unwrap_or(0) == 0 {
                return;
            }
        }
        self.emit("event_update", room, &event, "", None);
    }

    /// Fills in a message's content later (a shared post's card, read after the message came):
    /// not an edit by its sender, so no "edited" mark. `change` says whether it changed it.
    pub fn update_content(&self, room: &str, remote_id: &str, change: impl FnOnce(&mut Value) -> bool) {
        let Some(event) = self.event_of(room, remote_id) else { return };
        {
            let db = self.db();
            let old: String = db.query_row("SELECT content FROM event WHERE event_id=?", [&event], |r| r.get(0)).unwrap_or_default();
            let Ok(mut content) = serde_json::from_str::<Value>(&old) else { return };
            if !change(&mut content) {
                return;
            }
            if db.execute("UPDATE event SET content=? WHERE event_id=? AND redacted=0", params![content.to_string(), event]).unwrap_or(0) == 0 {
                return;
            }
            if is_hidden_content(&content) {
                drop(db);
                self.hide_events(std::slice::from_ref(&event));
                return;
            }
        }
        self.emit("event_update", room, &event, "", None);
    }

    /// Stored messages that are no longer shown (the network's app doesn't show them): out of
    /// their chats, which take back their last shown line, its time (where they sit in the
    /// list) and their unread count without them.
    pub fn hide_events(&self, events: &[String]) {
        let mut rooms: Vec<String> = vec![];
        {
            let mut db = self.db();
            let Ok(tx) = db.transaction() else { return };
            for ev in events {
                let Ok(Some((room, mine, ts))) = tx
                    .query_row("SELECT room_id, sender=?2, ts FROM event WHERE event_id=?1", params![ev, ME], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, i64>(2)?)))
                    .optional()
                else {
                    continue;
                };
                if tx.execute("INSERT OR IGNORE INTO hidden (event_id) VALUES (?)", [ev]).unwrap_or(0) == 0 {
                    continue;
                }
                if !mine {
                    let _ = tx.execute("UPDATE room SET unread=MAX(unread-1, 0) WHERE room_id=?1 AND ?2>read_upto_ts AND unread>0", params![room, ts]);
                }
                if !rooms.contains(&room) {
                    rooms.push(room);
                }
            }
            for room in &rooms {
                // Only where a hidden one was the last line: elsewhere the order is the chat's own.
                let last_hidden: bool = tx
                    .query_row("SELECT last_event IN (SELECT event_id FROM hidden) FROM room WHERE room_id=?", [room], |r| r.get(0))
                    .unwrap_or(false);
                if !last_hidden {
                    continue;
                }
                let _ = match last_shown(&tx, room) {
                    Some((ev, ts)) => tx.execute("UPDATE room SET last_event=?2, last_ts=?3 WHERE room_id=?1", params![room, ev, ts]),
                    // Nothing else in it: listed as a chat without messages.
                    None => tx.execute("UPDATE room SET last_event='' WHERE room_id=?1", params![room]),
                };
            }
            if tx.commit().is_err() {
                return;
            }
        }
        for room in rooms {
            self.emit("room", &room, "", "", None);
        }
    }

    /// A chat's own choice for one of the app's settings (`None`: it follows the app's).
    /// Whether a new message of this chat may be notified now: not while it is muted (here, or
    /// in the network's own app, synced), unless the chat's own choice says otherwise.
    pub fn notifies(&self, room: &str) -> bool {
        let muted: i64 = self.db().query_row("SELECT muted_until FROM room WHERE room_id=?", [room], |r| r.get(0)).unwrap_or(0);
        notify_allowed(muted, self.chat_choice(room, "notify"), now_ms())
    }

    pub fn chat_choice(&self, room: &str, key: &str) -> Option<bool> {
        self.db().query_row("SELECT value FROM chat_setting WHERE room_id=? AND key=?", params![room, key], |r| r.get::<_, i64>(0)).optional().ok().flatten().map(|v| v != 0)
    }

    /// A message deleted for everyone. What others delete is kept aside (premium shows it),
    /// unless the chat says not to keep its deleted messages.
    pub fn redact(&self, room: &str, remote_id: &str) {
        let Some(event) = self.event_of(room, remote_id) else { return };
        let keep = self.chat_choice(room, "keep_deleted") != Some(false);
        {
            let db = self.db();
            if keep {
                let _ = db.execute(
                    "INSERT OR IGNORE INTO deleted_kept (event_id, content, ts) SELECT event_id, content, ? FROM event WHERE event_id=? AND sender<>? AND redacted=0 AND content<>'{}'",
                    params![now_ms(), event, ME],
                );
            }
            let _ = db.execute("UPDATE event SET redacted=1, content='{}' WHERE event_id=?", [&event]);
            // Keep room.last_event pointing to the newest visible non-redacted message (fallback to latest event).
            let _ = db.execute(
                "UPDATE room SET last_event=COALESCE(
                    (SELECT event_id FROM event WHERE room_id=?1 AND state_key IS NULL AND redacted=0 AND event_id NOT IN (SELECT event_id FROM hidden) ORDER BY ts DESC, rowid DESC LIMIT 1),
                    (SELECT event_id FROM event WHERE room_id=?1 AND state_key IS NULL ORDER BY ts DESC, rowid DESC LIMIT 1),
                    ''
                 ) WHERE room_id=?1 AND last_event=?2",
                params![room, event],
            );
        }
        self.emit("event_update", room, &event, "", None);
        self.emit("room", room, "", "", None);
    }

    /// A reaction from someone (key empty: removed). One reaction per person and message.
    pub fn react(&self, network: &str, room: &str, target_remote: &str, remote_sender: &str, mine: bool, key: &str, ts: i64) {
        self.react_opt(network, room, target_remote, remote_sender, mine, key, ts, true);
    }

    /// A reaction read from an imported history: never notified, however recent.
    pub fn react_from_history(&self, network: &str, room: &str, target_remote: &str, remote_sender: &str, mine: bool, key: &str, ts: i64) {
        self.react_opt(network, room, target_remote, remote_sender, mine, key, ts, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn react_opt(&self, network: &str, room: &str, target_remote: &str, remote_sender: &str, mine: bool, key: &str, ts: i64, notify: bool) {
        let Some(target) = self.event_of(room, target_remote) else { return };
        let sender = if mine { ME.to_string() } else { Self::user_id(network, remote_sender) };
        {
            let db = self.db();
            let _ = db.execute("DELETE FROM reaction WHERE target=? AND sender=?", params![target, sender]);
            if !key.is_empty() {
                let id = format!("${}:{SERVER}", random_id(32));
                let _ = db.execute("INSERT INTO reaction (event_id, room_id, target, sender, key, ts) VALUES (?,?,?,?,?,?)", params![id, room, target, sender, key, ts]);
            }
        }
        self.emit("reaction", room, &target, network, None);
        if notify && !mine && !key.is_empty() {
            self.reaction_notify(network, room, &target, &sender, key, ts);
        }
    }

    /// Someone's reaction to one of the user's messages, just now: the app may notify it, as
    /// the official apps do ("notify_reaction", data `{key, sender, sender_name}`). Not for
    /// reactions read from history, nor in a muted chat, nor twice for the same one.
    fn reaction_notify(&self, network: &str, room: &str, target: &str, sender: &str, key: &str, ts: i64) {
        static SEEN: std::sync::OnceLock<Mutex<std::collections::VecDeque<String>>> = std::sync::OnceLock::new();
        if (now_ms() - ts).abs() > 180_000 {
            return;
        }
        let author: String = self.db().query_row("SELECT sender FROM event WHERE event_id=? AND redacted=0", [target], |r| r.get(0)).unwrap_or_default();
        // Its name as everywhere (names.rs): "" when unknown, the app then names the chat.
        let name = self.known_name(room, sender).unwrap_or_default();
        if author != ME || !self.notifies(room) {
            return;
        }
        let id = format!("{target}|{sender}|{key}");
        {
            let mut seen = SEEN.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
            if seen.contains(&id) {
                return;
            }
            seen.push_back(id);
            if seen.len() > 200 {
                seen.pop_front();
            }
        }
        self.emit("notify_reaction", room, target, network, Some(json!({ "key": key, "sender": sender, "sender_name": name })));
    }

    /// Adds or removes one specific emoji reaction without disturbing the sender's other
    /// reactions on the same message (used by Discord, which allows multiple emojis per user).
    pub fn react_emoji(&self, network: &str, room: &str, target_remote: &str, remote_sender: &str, mine: bool, key: &str, add: bool, ts: i64) {
        if key.is_empty() {
            return;
        }
        let Some(target) = self.event_of(room, target_remote) else { return };
        let sender = if mine { ME.to_string() } else { Self::user_id(network, remote_sender) };
        let changed = {
            let db = self.db();
            if add {
                let exists: bool = db
                    .query_row("SELECT EXISTS (SELECT 1 FROM reaction WHERE target=? AND sender=? AND key=?)", params![target, sender, key], |r| r.get(0))
                    .unwrap_or(false);
                if exists {
                    false
                } else {
                    let id = format!("${}:{SERVER}", random_id(32));
                    db.execute("INSERT INTO reaction (event_id, room_id, target, sender, key, ts) VALUES (?,?,?,?,?,?)", params![id, room, target, sender, key, ts])
                        .unwrap_or(0) > 0
                }
            } else {
                let n = db.execute("DELETE FROM reaction WHERE target=? AND sender=? AND key=?", params![target, sender, key]).unwrap_or(0);
                if n > 0 {
                    true
                } else if !mine {
                    // Reactions loaded as counts use stand-in senders: drop one stand-in for this emoji.
                    db.execute(
                        "DELETE FROM reaction WHERE event_id IN (SELECT event_id FROM reaction WHERE target=? AND key=? AND sender LIKE ? ORDER BY sender DESC LIMIT 1)",
                        params![target, key, format!("@{network}_~%")],
                    )
                    .unwrap_or(0) > 0
                } else {
                    false
                }
            }
        };
        if changed {
            self.emit("reaction", room, &target, network, None);
            if add && !mine {
                self.reaction_notify(network, room, &target, &sender, key, ts);
            }
        }
    }

    /// The reactions on a message are only those of `senders` now (app user IDs): the others
    /// were taken back.
    /// A message's reactions as counts per emoji (Discord gives no names past the user's own):
    /// the user's own is kept as theirs, the others are filled with stand-ins up to the count
    /// (live reactions by known people count among them), extra stand-ins removed.
    pub fn reaction_counts(&self, network: &str, room: &str, target_remote: &str, counts: &[(String, i64, bool)], ts: i64) {
        let Some(target) = self.event_of(room, target_remote) else { return };
        let stand_in = |key: &str, i: i64| Self::user_id(network, &format!("~{i}~{key}"));
        let mut changed = false;
        {
            let db = self.db();
            for (key, count, me) in counts {
                if !*me {
                    changed |= db.execute("DELETE FROM reaction WHERE target=? AND sender=? AND key=?", params![target, ME, key]).unwrap_or(0) > 0;
                }
                if *me {
                    let had: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM reaction WHERE target=? AND sender=? AND key=?)", params![target, ME, key], |r| r.get(0)).unwrap_or(false);
                    if !had {
                        let id = format!("${}:{SERVER}", random_id(32));
                        let _ = db.execute("INSERT INTO reaction (event_id, room_id, target, sender, key, ts) VALUES (?,?,?,?,?,?)", params![id, room, target, ME, key, ts]);
                        changed = true;
                    }
                }
                let real: i64 = db
                    .query_row("SELECT COUNT(*) FROM reaction WHERE target=? AND key=? AND sender NOT LIKE ?", params![target, key, format!("@{network}_~%")], |r| r.get(0))
                    .unwrap_or(0);
                let want = (count - real).max(0);
                for i in 0..want {
                    let id = format!("${}:{SERVER}", random_id(32));
                    changed |= db
                        .execute("INSERT INTO reaction (event_id, room_id, target, sender, key, ts) SELECT ?,?,?,?,?,? WHERE NOT EXISTS (SELECT 1 FROM reaction WHERE target=?3 AND sender=?4)",
                            params![id, room, target, stand_in(key, i), key, ts])
                        .unwrap_or(0) > 0;
                }
                // Fewer than before: the extra stand-ins go.
                let n = db
                    .execute("DELETE FROM reaction WHERE target=? AND key=? AND sender LIKE ? AND CAST(substr(sender, length(?)+1) AS INTEGER) >= ?",
                        params![target, key, format!("@{network}_~%"), format!("@{network}_~"), want])
                    .unwrap_or(0);
                changed |= n > 0;
            }
            // Emojis no longer there at all.
            let keys = serde_json::to_string(&counts.iter().map(|c| &c.0).collect::<Vec<_>>()).unwrap_or_else(|_| "[]".into());
            changed |= db.execute("DELETE FROM reaction WHERE target=? AND key NOT IN (SELECT value FROM json_each(?))", params![target, keys]).unwrap_or(0) > 0;
        }
        if changed {
            self.emit("reaction", room, &target, network, None);
        }
    }

    pub fn keep_reactions(&self, room: &str, target_remote: &str, senders: &[String]) {
        let Some(target) = self.event_of(room, target_remote) else { return };
        let removed = {
            let db = self.db();
            let list = serde_json::to_string(senders).unwrap_or_else(|_| "[]".into());
            db.execute("DELETE FROM reaction WHERE target=? AND sender NOT IN (SELECT value FROM json_each(?))", params![target, list]).unwrap_or(0)
        };
        if removed > 0 {
            self.emit("reaction", room, &target, "", None);
        }
    }

    /// Messages of a network (IDs starting with `prefix`) here between two times but not in
    /// `present`, the network's own list for that span: deleted there (unsent), so here too.
    pub fn redact_missing(&self, room: &str, prefix: &str, from_ts: i64, to_ts: i64, present: &[String]) -> usize {
        let gone: Vec<String> = {
            let db = self.db();
            let list = serde_json::to_string(present).unwrap_or_else(|_| "[]".into());
            let Ok(mut st) = db.prepare(
                "SELECT m.remote_id FROM rs_message m JOIN event e ON e.event_id=m.event_id
                 WHERE m.room_id=?1 AND m.remote_id LIKE ?2 AND e.ts>=?3 AND e.ts<=?4 AND e.redacted=0
                   AND m.remote_id NOT IN (SELECT value FROM json_each(?5))",
            ) else { return 0 };
            st.query_map(params![room, format!("{prefix}%"), from_ts, to_ts, list], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
        };
        for id in &gone {
            self.redact(room, id);
        }
        gone.len()
    }

    /// Someone read the chat up to a time (Instagram's watermark): their receipt moves to the
    /// latest message at or before it, when that is newer than the one they had.
    pub fn receipt_upto(&self, network: &str, room: &str, remote_reader: &str, ts: i64) {
        let user = Self::user_id(network, remote_reader);
        let (event, changed) = {
            let db = self.db();
            let Ok(event) = db.query_row(
                "SELECT event_id FROM event WHERE room_id=? AND ts<=? AND state_key IS NULL AND event_id NOT IN (SELECT event_id FROM hidden)
                 ORDER BY ts DESC, rowid DESC LIMIT 1",
                params![room, ts],
                |r| r.get::<_, String>(0),
            ) else {
                return;
            };
            // Only forward: an older watermark arriving late never moves the receipt back.
            let n = db
                .execute(
                    "INSERT INTO receipt (room_id, user_id, event_id, ts) VALUES (?1,?2,?3,?4)
                     ON CONFLICT (room_id, user_id) DO UPDATE SET event_id=excluded.event_id, ts=excluded.ts
                     WHERE receipt.event_id<>excluded.event_id
                       AND COALESCE((SELECT ts FROM event WHERE event_id=receipt.event_id), 0) <= (SELECT ts FROM event WHERE event_id=excluded.event_id)",
                    params![room, user, event, ts],
                )
                .unwrap_or(0);
            (event, n > 0)
        };
        if changed {
            self.emit("receipt", room, &event, network, Some(json!({ "user_id": user, "ts": ts })));
        }
    }

    /// The user read the chat elsewhere up to a time (a read watermark the network keeps
    /// sending): unread here only what came after. A chat marked unread stays so.
    pub fn read_elsewhere_upto(&self, room: &str, ts: i64) {
        self.read_elsewhere(room, ts, false);
    }

    // ---- Read state from the account's other devices ----

    /// The account's other device (the phone app) read the chat up to `ts`: the read marker
    /// moves there and only the messages of others after it stay unread (the count never goes
    /// up: the network may know of messages not fetched here). `whole`: the network says the
    /// chat itself was read (not a watermark that comes back with every sync), so a "marked
    /// unread" goes too. Returns whether the chat changed (a "room" change is emitted then).
    pub fn read_elsewhere(&self, room: &str, ts: i64, whole: bool) -> bool {
        let changed = {
            let db = self.db();
            let Ok((unread, mentions, marked, upto)) = db.query_row(
                "SELECT unread, mentions, marked_unread, read_upto_ts FROM room WHERE room_id=?",
                [room],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, bool>(2)?, r.get::<_, i64>(3)?)),
            ) else {
                return false;
            };
            if marked && !whole {
                return false;
            }
            let after: i64 = db
                .query_row(
                    // What isn't shown (see `HIDDEN`) is never counted as unread.
                    "SELECT COUNT(*) FROM event WHERE room_id=?1 AND sender<>?3 AND ts>?2 AND state_key IS NULL AND redacted=0
                       AND event_id NOT IN (SELECT event_id FROM hidden)",
                    params![room, ts, ME],
                    |r| r.get(0),
                )
                .unwrap_or(unread);
            let new_unread = unread.min(after);
            let new_mentions = mentions.min(new_unread);
            let new_upto = upto.max(ts);
            if new_unread == unread && new_mentions == mentions && new_upto == upto && !(whole && marked) {
                return false;
            }
            db.execute(
                "UPDATE room SET unread=?2, mentions=?3, read_upto_ts=?4, marked_unread=CASE WHEN ?5 THEN 0 ELSE marked_unread END WHERE room_id=?1",
                params![room, new_unread, new_mentions, new_upto, whole],
            )
            .unwrap_or(0)
                > 0
        };
        if changed {
            self.emit("room", room, "", "", None);
        }
        changed
    }

    /// The network's own unread count for a chat (on start, or when it sends one): it wins
    /// over the count kept here. `mentions`: its count of unread mentions, when it has one.
    /// None read: read up to the chat's last message. A chat marked unread keeps its mark.
    pub fn unread_from_network(&self, room: &str, unread: i64, mentions: Option<i64>) -> bool {
        let unread = unread.max(0);
        let n = self
            .db()
            .execute(
                "UPDATE room SET unread=?2, mentions=COALESCE(?3, MIN(mentions, ?2)),
                     read_upto_ts=CASE WHEN ?2=0 THEN MAX(read_upto_ts, last_ts) ELSE read_upto_ts END
                 WHERE room_id=?1 AND (unread<>?2 OR mentions<>COALESCE(?3, MIN(mentions, ?2)) OR (?2=0 AND read_upto_ts<last_ts))",
                params![room, unread, mentions],
            )
            .unwrap_or(0);
        if n > 0 {
            self.emit("room", room, "", "", None);
        }
        n > 0
    }

    /// A chat tag (pinned: `m.favourite`, archived: `fi.omnichat.archived`) set or taken off
    /// by the network; whether it changed here.
    pub(crate) fn tag_from_network(&self, room: &str, tag: &str, on: bool) -> bool {
        let db = self.db();
        let n = if on {
            db.execute(
                "UPDATE room SET tags=json_insert(CASE WHEN json_valid(tags) THEN tags ELSE '[]' END, '$[#]', ?1)
                 WHERE room_id=?2 AND NOT EXISTS (SELECT 1 FROM json_each(CASE WHEN json_valid(room.tags) THEN room.tags ELSE '[]' END) WHERE value=?1)",
                params![tag, room],
            )
        } else {
            db.execute(
                "UPDATE room SET tags=(SELECT COALESCE(json_group_array(value), '[]') FROM json_each(room.tags) WHERE value<>?1)
                 WHERE room_id=?2 AND json_valid(tags) AND EXISTS (SELECT 1 FROM json_each(room.tags) WHERE value=?1)",
                params![tag, room],
            )
        }
        .unwrap_or(0);
        n > 0
    }

    /// Applies what a network says of a chat's place and sound, as the user set it in the
    /// network's own app. `live`: a change it announces as it happens (applied as it is);
    /// otherwise the state its chat list shows at a sync, applied only where it changed since
    /// the last sync, and at the first sync only what it turns on (pinned, archived, muted,
    /// marked unread), so what was set here alone before the network knew of it stays.
    pub fn chat_state_from_network(&self, room: &str, s: &NetChatState, live: bool) {
        let mut changed = false;
        let seen = |field: &str, value: String, on: bool| -> bool {
            let key = format!("netstate.{field}.{room}");
            let before = self.setting(&key);
            if before.as_deref() == Some(value.as_str()) && !live {
                return false;
            }
            if before.as_deref() != Some(value.as_str()) {
                self.set_setting(&key, &value);
            }
            live || before.is_some() || on
        };
        if let Some(on) = s.pinned
            && seen("pin", (on as u8).to_string(), on) {
                changed |= self.tag_from_network(room, TAG_PINNED, on);
            }
        if let Some(on) = s.archived
            && seen("archive", (on as u8).to_string(), on) {
                changed |= self.tag_from_network(room, TAG_ARCHIVED, on);
            }
        if let Some(until) = s.muted_until {
            // A mute that ended is no mute.
            let until = if until > 0 && until <= now_ms() { 0 } else { until };
            if seen("mute", until.to_string(), until != 0) {
                changed |= self.db().execute("UPDATE room SET muted_until=?2 WHERE room_id=?1 AND muted_until<>?2", params![room, until]).unwrap_or(0) > 0;
            }
        }
        if let Some(on) = s.unread_mark
            && seen("unread", (on as u8).to_string(), on) {
                changed |= self.db().execute("UPDATE room SET marked_unread=?2 WHERE room_id=?1 AND marked_unread<>?2", params![room, on]).unwrap_or(0) > 0;
            }
        if changed {
            self.emit("room", room, "", "", None);
        }
    }

    /// What the network now has after a change sent from here: noted as its last known
    /// state, so its next list brings nothing back (a mute with an end here stays so).
    pub fn note_network_state(&self, room: &str, s: &NetChatState) {
        let note = |field: &str, value: String| self.set_setting(&format!("netstate.{field}.{room}"), &value);
        if let Some(on) = s.pinned {
            note("pin", (on as u8).to_string());
        }
        if let Some(on) = s.archived {
            note("archive", (on as u8).to_string());
        }
        if let Some(until) = s.muted_until {
            note("mute", until.to_string());
        }
        if let Some(on) = s.unread_mark {
            note("unread", (on as u8).to_string());
        }
    }

    /// Marked unread (or no longer) on the account's other device.
    pub fn marked_unread_elsewhere(&self, room: &str, on: bool) -> bool {
        let n = self.db().execute("UPDATE room SET marked_unread=?2 WHERE room_id=?1 AND marked_unread<>?2", params![room, on]).unwrap_or(0);
        if n > 0 {
            self.emit("room", room, "", "", None);
        }
        n > 0
    }

    /// A network's "marked unread" flag as its chat list shows it at every sync (Instagram):
    /// applied only when it changes there, so a mark made here (not sent there) stays.
    pub fn unread_mark_from_list(&self, room: &str, on: bool) -> bool {
        let key = format!("mark.seen.{room}");
        let before = self.setting(&key);
        let now = if on { "1" } else { "0" };
        if before.as_deref() == Some(now) {
            return false;
        }
        self.set_setting(&key, now);
        // First sight: only a mark is taken (no mark says nothing new).
        if before.is_none() && !on {
            return false;
        }
        self.marked_unread_elsewhere(room, on)
    }

    /// The time of the newest of these messages known here (a receipt's messages).
    pub fn newest_ts_of(&self, room: &str, remote_ids: &[String]) -> Option<i64> {
        let list = serde_json::to_string(remote_ids).ok()?;
        self.db()
            .query_row(
                "SELECT MAX(e.ts) FROM rs_message m JOIN event e ON e.event_id=m.event_id WHERE m.room_id=?1 AND m.remote_id IN (SELECT value FROM json_each(?2))",
                params![room, list],
                |r| r.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
    }

    /// Whether a chat's person is online (`{online, last_seen}`), as the network last said.
    pub fn set_presence(&self, room: &str, online: bool, last_seen: i64) {
        let data = json!({ "online": online, "last_seen": last_seen });
        presence_map().lock().unwrap_or_else(|e| e.into_inner()).insert(room.to_string(), data.clone());
        self.emit("presence", room, "", "", Some(data));
    }

    pub fn presence(&self, room: &str) -> Value {
        presence_map().lock().unwrap_or_else(|e| e.into_inner()).get(room).cloned().unwrap_or(json!({}))
    }

    /// Someone read the chat up to a message.
    pub fn receipt(&self, network: &str, room: &str, remote_reader: &str, remote_id: &str, ts: i64) {
        let Some(event) = self.event_of(room, remote_id) else { return };
        let user = Self::user_id(network, remote_reader);
        // Only forward, in the order of the messages: an older confirmation delivered late never
        // moves the receipt back.
        let moved = self.db().execute(
            "INSERT INTO receipt (room_id, user_id, event_id, ts) VALUES (?,?,?,?) ON CONFLICT (room_id, user_id) DO UPDATE SET event_id=excluded.event_id, ts=excluded.ts
             WHERE COALESCE((SELECT ts FROM event WHERE event_id=receipt.event_id), 0) <= (SELECT ts FROM event WHERE event_id=excluded.event_id)",
            params![room, user, event, ts],
        );
        if moved.is_ok_and(|n| n == 0) {
            return;
        }
        self.emit("receipt", room, &event, network, Some(json!({ "user_id": user, "ts": ts })));
    }

    /// A person (`user`, as stored) read the chat up to this message. Never backwards: an older
    /// message read again from the network (scrolling up) leaves what they read since.
    pub fn receipt_forward(&self, network: &str, room: &str, user: &str, remote_id: &str, ts: i64) {
        let Some(event) = self.event_of(room, remote_id) else { return };
        let moved = self
            .db()
            .execute(
                "INSERT INTO receipt (room_id, user_id, event_id, ts) VALUES (?,?,?,?)
                 ON CONFLICT (room_id, user_id) DO UPDATE SET event_id=excluded.event_id, ts=excluded.ts WHERE excluded.ts > receipt.ts",
                params![room, user, event, ts],
            )
            .unwrap_or(0);
        if moved > 0 {
            self.emit("receipt", room, &event, network, Some(json!({ "user_id": user, "ts": ts })));
        }
    }

    /// When a person received ("delivered"), read ("read") or played ("played") one of our
    /// messages: the first time is kept, for the message's info.
    pub fn note_receipt(&self, network: &str, room: &str, remote_reader: &str, remote_id: &str, kind: &str, ts: i64) {
        let Some(event) = self.event_of(room, remote_id) else { return };
        let user = Self::user_id(network, remote_reader);
        let _ = self.db().execute(
            "INSERT OR IGNORE INTO msg_receipt (event_id, user_id, kind, ts) VALUES (?,?,?,?)",
            params![event, user, kind, ts],
        );
    }

    /// The user read the chat elsewhere (or here).
    pub fn read_here(&self, room: &str) {
        let _ = self.db().execute("UPDATE room SET unread=0, marked_unread=0, mentions=0, read_upto_ts=last_ts WHERE room_id=?", [room]);
        self.emit("room", room, "", "", None);
    }

    // ---- Media ----

    /// Media known but not downloaded yet: its address now, the file on first view.
    pub fn media_later(&self, room: &str, source: &Value) -> String {
        let uri = format!("mxc://{SERVER}/{}", random_id(32));
        let _ = self.db().execute("INSERT INTO rs_media (uri, room_id, source) VALUES (?,?,?)", params![uri, room, source.to_string()]);
        uri
    }

    pub fn media_source(&self, uri: &str) -> Option<(String, Value)> {
        self.db()
            .query_row("SELECT room_id, source FROM rs_media WHERE uri=?", [uri], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .optional()
            .ok()
            .flatten()
            .and_then(|(room, s)| serde_json::from_str(&s).ok().map(|v| (room, v)))
    }

    /// New download data for media (a fresh path after the network sent it again).
    pub fn set_media_source(&self, uri: &str, source: &Value) {
        let _ = self.db().execute("UPDATE rs_media SET source=? WHERE uri=?", params![source.to_string(), uri]);
    }

    /// The message that carries media `uri` in `room`: its ID on the network, its author there
    /// and whether it is the user's own.
    pub fn media_message(&self, room: &str, uri: &str) -> Option<(String, String, bool)> {
        self.db()
            .query_row(
                "SELECT r.remote_id, r.remote_sender, e.sender=? FROM event e JOIN rs_message r ON r.event_id=e.event_id \
                 WHERE e.room_id=? AND instr(e.content, ?) > 0 LIMIT 1",
                params![ME, room, format!("\"{uri}\"")],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()
            .flatten()
    }

    pub fn media_file(&self, uri: &str) -> Option<String> {
        let path: Option<String> = self.db().query_row("SELECT path FROM media WHERE uri=?", [uri], |r| r.get(0)).optional().ok().flatten();
        path.filter(|p| Path::new(p).exists())
    }

    /// Saves downloaded or picked media under a URI (a new one when `uri` is empty).
    pub fn save_media(&self, uri: &str, data: &[u8], mime: &str, file_name: &str) -> std::io::Result<(String, String)> {
        let uri = if uri.is_empty() { format!("mxc://{SERVER}/{}", random_id(32)) } else { uri.to_string() };
        let name = media_name(&uri);
        let ext = ext_for(mime, file_name);
        let path = self.media_dir.join(format!("{name}{ext}"));
        // Written aside then renamed: a crash mid-write never leaves a cut file under the name.
        let tmp = self.media_dir.join(format!("{name}{ext}.part"));
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, &path)?;
        let p = path.to_string_lossy().to_string();
        let _ = self.db().execute(
            "INSERT INTO media (uri, path, mime, file_name, size) VALUES (?,?,?,?,?) ON CONFLICT (uri) DO UPDATE SET path=excluded.path",
            params![uri, p, mime, file_name, data.len() as i64],
        );
        Ok((uri, p))
    }

    /// As `save_media`, from a file on disk, never read whole into memory: moved into place
    /// when `take` (a download's temporary file), else copied.
    pub fn save_media_file(&self, uri: &str, src: &Path, mime: &str, file_name: &str, take: bool) -> std::io::Result<(String, String)> {
        let uri = if uri.is_empty() { format!("mxc://{SERVER}/{}", random_id(32)) } else { uri.to_string() };
        let name = media_name(&uri);
        let ext = ext_for(mime, file_name);
        let path = self.media_dir.join(format!("{name}{ext}"));
        let tmp = self.media_dir.join(format!("{name}{ext}.part"));
        if !(take && std::fs::rename(src, &tmp).is_ok()) {
            std::fs::copy(src, &tmp)?;
            if take {
                let _ = std::fs::remove_file(src);
            }
        }
        std::fs::rename(&tmp, &path)?;
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let p = path.to_string_lossy().to_string();
        let _ = self.db().execute(
            "INSERT INTO media (uri, path, mime, file_name, size) VALUES (?,?,?,?,?) ON CONFLICT (uri) DO UPDATE SET path=excluded.path",
            params![uri, p, mime, file_name, size as i64],
        );
        Ok((uri, p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Sink;
    impl ChangeListener for Sink {
        fn on_change(&self, _: String) {}
    }

    fn inbox() -> Inbox {
        let dir = std::env::temp_dir().join(format!("omni-inbox-{}", random_id(8)));
        std::fs::create_dir_all(&dir).unwrap();
        Inbox::open(&dir, Arc::new(Sink)).unwrap()
    }

    fn msg<'a>(room: &'a str, id: &'a str, mine: bool) -> NewMessage<'a> {
        NewMessage { room, remote_id: id, remote_sender: "x", mine, ts: 1, content: json!({ "msgtype": "m.text", "body": "hi" }), status: "sent", live: true }
    }

    fn count(i: &Inbox, room: &str) -> i64 {
        i.db().query_row("SELECT COUNT(*) FROM event WHERE room_id=?", [room], |r| r.get(0)).unwrap()
    }

    #[test]
    fn a_copy_from_the_other_device_updates_in_place_and_replaces_reactions() {
        let phone = inbox();
        let (room, _) = phone.room_for("telegram", "me", "9", true, "Ana");
        for n in 0..3 {
            let id = format!("m{n}");
            phone.add_message("telegram", NewMessage { room: &room, remote_id: &id, remote_sender: "x", mine: false, ts: 10 + n, content: json!({ "msgtype": "m.text", "body": "searchable words" }), status: "", live: false });
        }
        phone.react("telegram", &room, "m0", "x", false, "👍", 20);
        let rows = phone.export_room_rows(&room, 0, 50, "");
        let pc = Inbox::in_memory(Arc::new(Sink)).unwrap();
        for _ in 0..3 {
            pc.import_room_rows(&room, &rows);
        }
        let n = |i: &Inbox, sql: &str| -> i64 { i.db().query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(n(&pc, "SELECT COUNT(*) FROM event"), 3);
        assert_eq!(n(&pc, "SELECT COUNT(*) FROM msg_fts"), 3);
        assert_eq!(n(&pc, "SELECT COUNT(*) FROM msg_fts WHERE rowid NOT IN (SELECT rowid FROM event)"), 0);
        assert_eq!(n(&pc, "SELECT COUNT(*) FROM reaction"), 1);
        // The reaction taken back on the phone goes from the copy too.
        phone.db().execute("DELETE FROM reaction", []).unwrap();
        pc.import_room_rows(&room, &phone.export_room_rows(&room, 0, 50, ""));
        assert_eq!(n(&pc, "SELECT COUNT(*) FROM reaction"), 0);
        // A row that can't be written leaves the copy as it was.
        let mut bad = phone.export_room_rows(&room, 0, 50, "");
        bad["event"][0]["content"] = json!("changed");
        bad["event"][1]["sender"] = Value::Null;
        pc.import_room_rows(&room, &bad);
        assert_eq!(n(&pc, "SELECT COUNT(*) FROM event WHERE content='changed'"), 0);
        assert!(pc.db().is_autocommit());
    }

    #[test]
    fn the_order_of_arrival_never_goes_back_after_a_deletion() {
        let i = inbox();
        let (a, _) = i.room_for("telegram", "me", "30", true, "Ana");
        let (b, _) = i.room_for("telegram", "me", "31", true, "Bo");
        i.add_message("telegram", msg(&a, "1", false)).unwrap();
        for n in 2..5 {
            i.add_message("telegram", msg(&b, &n.to_string(), false)).unwrap();
        }
        // The chat keeper's place (engine_chat.rs): the newest event of the whole inbox.
        let place: i64 = i.db().query_row("SELECT MAX(rowid) FROM event", [], |r| r.get(0)).unwrap();
        i.db().execute("DELETE FROM event WHERE room_id=?", [&b]).unwrap();
        let new = i.add_message("telegram", msg(&a, "5", false)).unwrap();
        let row: i64 = i.db().query_row("SELECT rowid FROM event WHERE event_id=?", [&new], |r| r.get(0)).unwrap();
        assert!(row > place, "{row} after {place}");
    }

    #[test]
    fn a_merge_keeps_transcripts_and_scheduled_quotes() {
        let i = inbox();
        let (src, _) = i.room_for("telegram", "me", "20", true, "Ana");
        let (dst, _) = i.room_for("telegram", "me", "21", true, "Ana");
        let dup = i.add_message("telegram", msg(&src, "same", false)).unwrap();
        let kept = i.add_message("telegram", msg(&dst, "same", false)).unwrap();
        crate::fts::set_transcript(&i.db(), &dup, "spoken words", "en").unwrap();
        i.db().execute("INSERT INTO scheduled (room_id, kind, reply_to, send_at, created) VALUES (?, 'text', ?, 1, 1)", [&src, &dup]).unwrap();
        assert!(i.merge_rooms(&src, &dst));
        let one = |sql: &str| -> String { i.db().query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(one("SELECT event_id FROM transcript"), kept);
        assert_eq!(one("SELECT reply_to FROM scheduled"), kept);
    }

    #[test]
    fn a_pending_send_marks_the_chat_read_only_once_accepted() {
        let i = inbox();
        let (room, _) = i.room_for("telegram", "me", "11", true, "Ana");
        i.add_message("telegram", NewMessage { room: &room, remote_id: "in", remote_sender: "x", mine: false, ts: now_ms() - 1000, content: json!({ "msgtype": "m.text", "body": "hello" }), status: "", live: true });
        let unread = |i: &Inbox| -> i64 { i.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap() };
        assert_eq!(unread(&i), 1);
        let failed = i.add_pending("telegram", &room, json!({ "msgtype": "m.text", "body": "reply" }));
        assert_eq!(unread(&i), 1);
        i.sent(&failed, None, Some("offline"));
        assert_eq!(unread(&i), 1);
        let ok = i.add_pending("telegram", &room, json!({ "msgtype": "m.text", "body": "again" }));
        i.sent(&ok, Some("remote-1"), None);
        assert_eq!(unread(&i), 0);
    }

    #[test]
    fn an_old_watermark_never_moves_a_receipt_back_and_hidden_lines_are_not_unread() {
        let i = inbox();
        let (room, _) = i.room_for("instagram", "me", "12", true, "Ana");
        for (id, ts) in [("a", 100), ("b", 200)] {
            i.add_message("instagram", NewMessage { room: &room, remote_id: id, remote_sender: "x", mine: true, ts, content: json!({ "msgtype": "m.text", "body": id }), status: "sent", live: false });
        }
        i.receipt_upto("instagram", &room, "bob", 250);
        i.receipt_upto("instagram", &room, "bob", 150);
        i.receipt("instagram", &room, "bob", "a", 260);
        let at: String = i.db().query_row("SELECT e.content FROM receipt r JOIN event e ON e.event_id=r.event_id WHERE r.room_id=?", [&room], |r| r.get(0)).unwrap();
        assert!(at.contains("\"b\""), "{at}");
        // Something the network's app doesn't show, after the read: not an unread message.
        let ev = i.add_message("instagram", NewMessage { room: &room, remote_id: "c", remote_sender: "x", mine: false, ts: 300, content: json!({ "msgtype": "m.text", "body": "c" }), status: "", live: true }).unwrap();
        i.db().execute("INSERT OR IGNORE INTO hidden (event_id) VALUES (?)", [&ev]).unwrap();
        i.read_elsewhere(&room, 250, false);
        let unread: i64 = i.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(unread, 0);
    }

    #[test]
    fn late_send_failure_does_not_undo_an_accepted_message() {
        let i = inbox();
        let (room, _) = i.room_for("instagram", "test-account", "test-chat", true, "Test");
        let event = i.add_pending("instagram", &room, json!({ "msgtype":"m.text", "body":"fixture" }));
        assert!(i.adopt_pending(&room, "server-event", "fixture"));
        i.sent(&event, None, Some("late timeout"));
        let state: (String, String, String) = i.db().query_row(
            "SELECT e.status, e.status_msg, m.remote_id FROM event e JOIN rs_message m ON m.event_id=e.event_id WHERE e.event_id=?",
            [&event], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).unwrap();
        assert_eq!(state, ("sent".into(), "".into(), "server-event".into()));

        let unresolved = i.add_pending("instagram", &room, json!({ "msgtype":"m.text", "body":"second fixture" }));
        i.sent(&unresolved, None, Some("early timeout"));
        let status = |event: &str| i.db().query_row("SELECT status FROM event WHERE event_id=?", [event], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!(status(&unresolved), "failed");
        i.sent(&unresolved, Some("ack-event"), None);
        assert_eq!(status(&unresolved), "sent");
    }

    #[test]
    fn chat_state_from_a_network_never_undoes_what_was_set_here_first() {
        let i = inbox();
        let (room, _) = i.room_for("telegram", "me", "7", true, "Anna");
        let tags = |i: &Inbox| -> String { i.db().query_row("SELECT tags FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap() };
        let muted = |i: &Inbox| -> i64 { i.db().query_row("SELECT muted_until FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap() };
        // Pinned here before the network knew of it: its first list (not pinned) keeps the pin.
        i.tag_from_network(&room, TAG_PINNED, true);
        let off = NetChatState { pinned: Some(false), archived: Some(false), muted_until: Some(0), unread_mark: Some(false) };
        i.chat_state_from_network(&room, &off, false);
        assert!(tags(&i).contains(TAG_PINNED));
        // What the network turns on at its first list is taken.
        let (room2, _) = i.room_for("telegram", "me", "8", true, "Bob");
        i.chat_state_from_network(&room2, &NetChatState { archived: Some(true), muted_until: Some(-1), ..off.clone() }, false);
        let t2: String = i.db().query_row("SELECT tags FROM room WHERE room_id=?", [&room2], |r| r.get(0)).unwrap();
        assert!(t2.contains(TAG_ARCHIVED));
        // Then what changes there comes here, both ways.
        i.chat_state_from_network(&room, &NetChatState { pinned: Some(true), ..off.clone() }, false);
        i.chat_state_from_network(&room, &off, false);
        assert!(!tags(&i).contains(TAG_PINNED));
        // A list that says the same again changes nothing set here meanwhile.
        i.db().execute("UPDATE room SET muted_until=-1 WHERE room_id=?", [&room]).unwrap();
        i.chat_state_from_network(&room, &off, false);
        assert_eq!(muted(&i), -1);
        // A change it announces live is applied as it is.
        i.chat_state_from_network(&room, &NetChatState { muted_until: Some(0), ..Default::default() }, true);
        assert_eq!(muted(&i), 0);
        // A mute that already ended is no mute.
        i.chat_state_from_network(&room, &NetChatState { muted_until: Some(1000), ..Default::default() }, true);
        assert_eq!(muted(&i), 0);
    }

    #[test]
    fn media_from_a_file_is_copied_or_moved_into_place() {
        let i = inbox();
        let dir = std::env::temp_dir().join(format!("omni-src-{}", random_id(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("clip.mp4");
        std::fs::write(&src, b"0123456789").unwrap();
        // A file the user picked: copied, left where it was.
        let (uri, path) = i.save_media_file("", &src, "video/mp4", "clip.mp4", false).unwrap();
        assert!(src.exists());
        assert_eq!(std::fs::read(&path).unwrap(), b"0123456789");
        assert_eq!(i.media_file(&uri), Some(path));
        // A download's temporary file: moved under the URI asked for.
        let (uri2, path2) = i.save_media_file("mxc://x/abc", &src, "video/mp4", "", true).unwrap();
        assert_eq!(uri2, "mxc://x/abc");
        assert!(!src.exists());
        assert_eq!(std::fs::read(&path2).unwrap(), b"0123456789");
        let size: i64 = i.db().query_row("SELECT size FROM media WHERE uri=?", [&uri2], |r| r.get(0)).unwrap();
        assert_eq!(size, 10);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn media_leads_back_to_its_message() {
        let i = inbox();
        let (room, _) = i.room_for("whatsapp", "me", "g1@g.us", true, "G");
        let uri = i.media_later(&room, &json!({ "dp": "/old" }));
        let mut m = msg(&room, "m1", false);
        m.remote_sender = "123@s.whatsapp.net";
        m.content = json!({ "msgtype": "m.image", "body": "image", "url": uri });
        i.add_message("whatsapp", m).unwrap();
        let mut own = msg(&room, "m2", true);
        let other = i.media_later(&room, &json!({}));
        own.content = json!({ "msgtype": "m.image", "body": "image", "url": other });
        i.add_message("whatsapp", own).unwrap();
        assert_eq!(i.media_message(&room, &uri), Some(("m1".into(), "123@s.whatsapp.net".into(), false)));
        assert_eq!(i.media_message(&room, &other).map(|m| (m.0, m.2)), Some(("m2".into(), true)));
        assert_eq!(i.media_message(&room, "mxc://nothing"), None);
        i.set_media_source(&uri, &json!({ "dp": "/new" }));
        assert_eq!(i.media_source(&uri).unwrap().1["dp"], "/new");
    }

    #[test]
    fn a_deleted_message_stays_deleted_and_authors_are_known() {
        let i = inbox();
        let (room, _) = i.room_for("whatsapp", "me", "t1", true, "A");
        let ev = i.add_message("whatsapp", msg(&room, "m1", false)).unwrap();
        i.add_message("whatsapp", msg(&room, "m2", true)).unwrap();
        assert_eq!(i.author_of(&room, "m1"), Some(Some("x".to_string())));
        assert_eq!(i.author_of(&room, "m2"), Some(None));
        assert_eq!(i.author_of(&room, "m3"), None);
        i.redact(&room, "m1");
        i.edit(&room, "m1", json!({ "msgtype": "m.text", "body": "back" }), 5);
        i.edit_caption(&room, "m1", "back", 5);
        i.update_content(&room, "m1", |c| {
            c["body"] = json!("back");
            true
        });
        let (content, redacted): (String, i64) = i.db().query_row("SELECT content, redacted FROM event WHERE event_id=?", [&ev], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((content.as_str(), redacted), ("{}", 1));
    }

    #[test]
    fn a_logged_out_account_leaves_nothing_behind() {
        let i = inbox();
        let (room, _) = i.room_for("whatsapp", "41", "t1", true, "A");
        let (other, _) = i.room_for("whatsapp", "42", "t2", true, "B");
        let ev = i.add_message("whatsapp", msg(&room, "m1", false)).unwrap();
        i.redact(&room, "m1");
        assert_eq!(i.db().query_row("SELECT COUNT(*) FROM deleted_kept WHERE event_id=?", [&ev], |r| r.get::<_, i64>(0)).unwrap(), 1);
        let uri = i.media_later(&room, &json!({ "type": "x" }));
        let (path, _) = i.save_media(&uri, b"photo", "image/jpeg", "a.jpg").unwrap();
        i.set_setting(&format!("theme.{room}"), "blue");
        i.set_setting(&format!("theme.{other}"), "red");
        i.delete_account_rooms("whatsapp", "41", false);
        assert_eq!(i.db().query_row("SELECT COUNT(*) FROM deleted_kept", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert_eq!(i.db().query_row("SELECT COUNT(*) FROM media", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        assert!(!Path::new(&path).exists());
        assert_eq!(i.setting(&format!("theme.{room}")), None);
        assert_eq!(i.setting(&format!("theme.{other}")).as_deref(), Some("red"));
    }

    #[test]
    fn a_message_seen_twice_is_stored_once() {
        let i = inbox();
        let (room, _) = i.room_for("instagram", "me", "t1", true, "A");
        assert!(i.add_message("instagram", msg(&room, "m1", false)).is_some());
        assert!(i.add_message("instagram", msg(&room, "m1", false)).is_none());
        assert_eq!(count(&i, &room), 1);
    }

    #[test]
    fn unsent_messages_and_taken_back_reactions_go() {
        let i = inbox();
        let (room, _) = i.room_for("instagram", "me", "t1", true, "A");
        for (id, ts) in [("mid.1", 10), ("mid.2", 20), ("mid.3", 30)] {
            let mut m = msg(&room, id, false);
            m.ts = ts;
            i.add_message("instagram", m).unwrap();
        }
        // The network's page holds 1 and 3 over 10..30: 2 was unsent.
        assert_eq!(i.redact_missing(&room, "mid.", 10, 30, &["mid.1".into(), "mid.3".into()]), 1);
        let redacted: bool = i.db().query_row("SELECT e.redacted FROM event e JOIN rs_message m ON m.event_id=e.event_id WHERE m.remote_id='mid.2'", [], |r| r.get(0)).unwrap();
        assert!(redacted);
        i.react("instagram", &room, "mid.1", "a", false, "👍", 1);
        i.react("instagram", &room, "mid.1", "b", false, "❤️", 1);
        i.keep_reactions(&room, "mid.1", &[Inbox::user_id("instagram", "a")]);
        let n: i64 = i.db().query_row("SELECT COUNT(*) FROM reaction", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn watermarks_move_receipts_and_read_state() {
        let i = inbox();
        let (room, _) = i.room_for("instagram", "me", "t1", true, "A");
        let mut m = msg(&room, "mid.1", false);
        m.ts = 100;
        i.add_message("instagram", m).unwrap();
        let unread: i64 = i.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(unread, 1);
        i.read_elsewhere_upto(&room, 50); // read before that message: still unread
        let unread: i64 = i.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(unread, 1);
        i.read_elsewhere_upto(&room, 101);
        let unread: i64 = i.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(unread, 0);
        i.receipt_upto("instagram", &room, "x", 150);
        let ev: String = i.db().query_row("SELECT event_id FROM receipt", [], |r| r.get(0)).unwrap();
        assert_eq!(Some(ev), i.event_of(&room, "mid.1"));
    }

    fn state(i: &Inbox, room: &str) -> (i64, bool, i64) {
        i.db().query_row("SELECT unread, marked_unread, read_upto_ts FROM room WHERE room_id=?", [room], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
    }

    #[test]
    fn a_read_on_the_phone_leaves_only_later_messages_unread() {
        let i = inbox();
        let (room, _) = i.room_for("telegram", "me", "t1", true, "A");
        for (id, ts) in [("1", 100), ("2", 200), ("3", 300)] {
            let mut m = msg(&room, id, false);
            m.ts = ts;
            i.add_message("telegram", m).unwrap();
        }
        assert_eq!(state(&i, &room).0, 3);
        // Read on the phone up to the second message: one left, the marker there.
        assert!(i.read_elsewhere(&room, 200, false));
        assert_eq!(state(&i, &room), (1, false, 200));
        // The same watermark again: nothing changes.
        assert!(!i.read_elsewhere(&room, 200, false));
        // A watermark never brings back unread messages.
        i.read_elsewhere(&room, 100, false);
        assert_eq!(state(&i, &room), (1, false, 200));
        // Marked unread: a repeated watermark leaves the mark, the phone reading the chat ends it.
        assert!(i.marked_unread_elsewhere(&room, true));
        assert!(!i.read_elsewhere(&room, 300, false));
        assert!(i.read_elsewhere(&room, 300, true));
        assert_eq!(state(&i, &room), (0, false, 300));
        assert_eq!(i.newest_ts_of(&room, &["1".into(), "2".into(), "x".into()]), Some(200));
        assert_eq!(i.newest_ts_of(&room, &["x".into()]), None);
    }

    #[test]
    fn the_network_count_wins_over_the_local_one() {
        let i = inbox();
        let (room, _) = i.room_for("telegram", "me", "t1", true, "A");
        let mut m = msg(&room, "1", false);
        m.ts = 100;
        i.add_message("telegram", m).unwrap();
        assert!(i.unread_from_network(&room, 4, Some(1)));
        assert_eq!(state(&i, &room).0, 4);
        assert!(!i.unread_from_network(&room, 4, Some(1)));
        assert!(i.unread_from_network(&room, 0, None));
        assert_eq!(state(&i, &room), (0, false, 100));
    }

    #[test]
    fn an_echo_before_the_send_answer_is_merged() {
        let i = inbox();
        let (room, _) = i.room_for("instagram", "me", "t1", true, "A");
        let pending = i.add_pending("instagram", &room, json!({ "msgtype": "m.text", "body": "hi" }));
        // The network's copy arrives first, then the send's answer with the same ID.
        i.add_message("instagram", msg(&room, "m9", true)).unwrap();
        assert_eq!(count(&i, &room), 2);
        i.sent(&pending, Some("m9"), None);
        assert_eq!(count(&i, &room), 1);
        assert_eq!(i.event_of(&room, "m9").as_deref(), Some(pending.as_str()));
    }

    /// A duplicate chat merged into another: its choices, counts and marks come along, the kept
    /// chat's own choices win, and the last message shown is a visible one.
    #[test]
    fn merged_chat_keeps_settings_and_marks() {
        let i = inbox();
        let (src, _) = i.room_for("whatsapp", "me", "111@lid", true, "A");
        let (dst, _) = i.room_for("whatsapp", "me", "33600000000@s.whatsapp.net", true, "A");
        fn at<'a>(room: &'a str, id: &'a str, ts: i64) -> NewMessage<'a> {
            NewMessage { ts, ..msg(room, id, false) }
        }
        i.add_message("whatsapp", at(&dst, "both", 10)).unwrap();
        let dup = i.add_message("whatsapp", at(&src, "both", 10)).unwrap();
        i.add_message("whatsapp", at(&src, "only_src", 20)).unwrap();
        let newest = i.add_message("whatsapp", at(&src, "newest", 30)).unwrap();
        i.hide_events(std::slice::from_ref(&dup));
        i.hide_events(std::slice::from_ref(&newest));
        {
            let db = i.db();
            // WhatsApp's own table (made when its client starts).
            db.execute_batch("CREATE TABLE IF NOT EXISTS wa_poll (remote_id TEXT PRIMARY KEY, room_id TEXT NOT NULL)").unwrap();
            db.execute("INSERT INTO chat_setting (room_id, key, value, ts) VALUES (?1,'notify',0,1), (?1,'keep_media',1,1), (?2,'notify',1,1)", params![src, dst]).unwrap();
            db.execute("UPDATE room SET unread=2, marked_unread=1, read_upto_ts=25 WHERE room_id=?", [&src]).unwrap();
            db.execute("UPDATE room SET unread=1, read_upto_ts=5 WHERE room_id=?", [&dst]).unwrap();
        }
        i.set_setting(&format!("theme.{src}"), "{\"name\":\"x\"}");
        assert!(i.merge_rooms(&src, &dst));
        assert_eq!(i.chat_choice(&dst, "notify"), Some(true), "the kept chat's own choice wins");
        assert_eq!(i.chat_choice(&dst, "keep_media"), Some(true));
        assert_eq!(i.setting(&format!("theme.{dst}")).as_deref(), Some("{\"name\":\"x\"}"));
        assert!(i.setting(&format!("theme.{src}")).is_none());
        let kept = i.event_of(&dst, "both").unwrap();
        let hidden: bool = i.db().query_row("SELECT EXISTS (SELECT 1 FROM hidden WHERE event_id=?)", [&kept], |r| r.get(0)).unwrap();
        assert!(hidden, "hidden on the duplicate, hidden on the copy kept");
        let (unread, marked, upto, last): (i64, i64, i64, String) = i
            .db()
            .query_row("SELECT unread, marked_unread, read_upto_ts, last_event FROM room WHERE room_id=?", [&dst], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        assert_eq!((unread, marked, upto), (3, 1, 25));
        assert_eq!(Some(last), i.event_of(&dst, "only_src"), "a hidden message is not the last one shown");
    }

    struct Collect(Mutex<Vec<String>>);
    impl ChangeListener for Collect {
        fn on_change(&self, c: String) {
            self.0.lock().unwrap().push(c);
        }
    }

    #[test]
    fn a_mute_and_its_end_decide_notifications() {
        let now = 1_000_000;
        assert!(notify_allowed(0, None, now), "not muted");
        assert!(!notify_allowed(-1, None, now), "muted for good");
        assert!(!notify_allowed(now + 60_000, None, now), "muted for a while yet");
        assert!(notify_allowed(now - 1, None, now), "the mute has ended");
        assert!(notify_allowed(-1, Some(true), now), "the chat asks to be notified even muted");
        assert!(!notify_allowed(0, Some(false), now), "the chat asks never to be notified");
    }

    /// Messages of a chat muted (here or in the network's app) bring no notification while
    /// the mute lasts, and do again once it ended.
    #[test]
    fn a_muted_chat_sends_no_notification() {
        let c = Arc::new(Collect(Mutex::new(vec![])));
        let i = Inbox::in_memory(c.clone()).unwrap();
        let (room, _) = i.room_for("whatsapp", "me", "33600000001@s.whatsapp.net", true, "Anna");
        let notified = |c: &Collect| c.0.lock().unwrap().iter().filter(|t| t.contains("\"kind\":\"notify\"")).count();
        let mut n = 0;
        let mut say = |i: &Inbox, id: &str| {
            n += 1;
            i.add_message("whatsapp", NewMessage { ts: now_ms() + n, ..msg(&room, id, false) });
        };
        say(&i, "a");
        assert_eq!(notified(&c), 1, "not muted: notified");
        // Muted in WhatsApp's app for 8 hours (synced).
        i.chat_state_from_network(&room, &NetChatState { muted_until: Some(now_ms() + 8 * 3_600_000), ..Default::default() }, true);
        say(&i, "b");
        assert_eq!(notified(&c), 1, "muted until later: no notification");
        // Muted for good.
        i.db().execute("UPDATE room SET muted_until=-1 WHERE room_id=?", [&room]).unwrap();
        say(&i, "c");
        assert_eq!(notified(&c), 1);
        // A mute whose end has passed lets them through again.
        i.db().execute("UPDATE room SET muted_until=? WHERE room_id=?", params![now_ms() - 1, room]).unwrap();
        say(&i, "d");
        assert_eq!(notified(&c), 2, "the mute ended: notified again");
        assert!(i.notifies(&room));
    }

    fn merges_told(c: &Collect) -> Vec<(String, String)> {
        c.0.lock()
            .unwrap()
            .iter()
            .filter_map(|t| serde_json::from_str::<Value>(t).ok())
            .filter(|v| v["kind"] == "room_merged")
            .map(|v| (v["data"]["src"].as_str().unwrap_or_default().to_string(), v["data"]["dst"].as_str().unwrap_or_default().to_string()))
            .collect()
    }

    /// A merge before WhatsApp's client ever started (no poll tables yet) still goes through;
    /// the app is told, and told again at the next start.
    #[test]
    fn merge_without_whatsapp_tables_is_told_to_the_app() {
        let dir = std::env::temp_dir().join(format!("omni-inbox-{}", random_id(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let seen = Arc::new(Collect(Mutex::new(vec![])));
        let i = Inbox::open(&dir, seen.clone()).unwrap();
        let (src, _) = i.room_for("whatsapp", "me", "111@lid", true, "A");
        let (dst, _) = i.room_for("whatsapp", "me", "33600000000@s.whatsapp.net", true, "A");
        i.add_message("whatsapp", msg(&src, "m1", false)).unwrap();
        assert!(i.merge_rooms(&src, &dst), "no wa_poll table: the merge still works");
        assert!(i.portal(&src).is_none());
        assert!(i.event_of(&dst, "m1").is_some());
        assert_eq!(merges_told(&seen), vec![(src.clone(), dst.clone())]);
        drop(i);
        // The next start tells it again (the app may not have been listening).
        let again = Arc::new(Collect(Mutex::new(vec![])));
        let _i = Inbox::open(&dir, again.clone()).unwrap();
        assert_eq!(merges_told(&again), vec![(src, dst)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merged_log_keeps_recent_merges_only() {
        let now = 100 * MERGED_KEEP_MS;
        let old = serde_json::to_string(&vec![("!a:x".to_string(), "!b:x".to_string(), now - MERGED_KEEP_MS - 1), ("!c:x".into(), "!d:x".into(), now - 1)]).unwrap();
        let log: Vec<(String, String, i64)> = serde_json::from_str(&merged_log(Some(&old), "!e:x", "!f:x", now)).unwrap();
        assert_eq!(log.iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), ["!c:x", "!e:x"]);
        let mut many = merged_log(None, "!s0:x", "!d:x", now);
        for n in 1..(MERGED_KEEP + 10) {
            many = merged_log(Some(&many), &format!("!s{n}:x"), "!d:x", now);
        }
        let list: Vec<(String, String, i64)> = serde_json::from_str(&many).unwrap();
        assert_eq!(list.len(), MERGED_KEEP);
        assert_eq!(list.last().unwrap().0, format!("!s{}:x", MERGED_KEEP + 9));
        assert!(!many.contains('\''), "safe inside the statement");
    }

    #[test]
    fn media_names_never_leave_the_folder() {
        assert_eq!(media_name("mxc://omni.local/AbC-12_x"), "AbC-12_x");
        for bad in ["mxc://x/..", "mxc://x/..\\..\\evil", "mxc://x/a:b", "mxc://x/", "https://cdn/x.jpg?a=b"] {
            let n = media_name(bad);
            assert_eq!(n.len(), 32, "{bad}");
            assert!(n.bytes().all(|b| b.is_ascii_hexdigit()), "{bad}");
        }
        assert_eq!(ext_for("", "a.\\..\\x"), "");
        assert_eq!(ext_for("", "photo.JPG"), ".JPG");
        let i = inbox();
        let (uri, path) = i.save_media("mxc://x/..\\..\\evil", b"data", "image/png", "").unwrap();
        assert!(Path::new(&path).starts_with(&i.media_dir), "{path}");
        assert_eq!(i.media_file(&uri).as_deref(), Some(path.as_str()));
        assert!(!Path::new(&format!("{path}.part")).exists());
    }
}

/// Puts a new caption on a media message's content (see [`Inbox::edit_caption`]).
pub fn set_caption(c: &mut Value, caption: &str) {
    let caption = caption.trim();
    if caption.is_empty() {
        if let Some(o) = c.as_object_mut() {
            o.remove("caption");
        }
        let fallback = match c["msgtype"].as_str().unwrap_or_default() {
            "m.image" => "Photo",
            "m.video" => "Video",
            "m.audio" => "Audio",
            _ => "File",
        };
        let name = c["filename"].as_str().filter(|n| !n.is_empty()).unwrap_or(fallback).to_string();
        c["body"] = json!(name);
    } else {
        c["caption"] = json!(caption);
        c["body"] = json!(caption);
    }
}

/// A media file's name from its URI's last part, kept as is when it is a plain name (letters,
/// digits, '-', '_'), otherwise a hash of the whole URI: a URI from the network never picks the
/// path (no "..", no backslash, no drive or device name).
fn media_name(uri: &str) -> String {
    let last = uri.rsplit('/').next().unwrap_or_default();
    if !last.is_empty() && last.len() <= 128 && last.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return last.to_string();
    }
    use sha2::Digest;
    sha2::Sha256::digest(uri.as_bytes())[..16].iter().map(|b| format!("{b:02x}")).collect()
}

fn ext_for(mime: &str, file_name: &str) -> String {
    if let Some(e) = Path::new(file_name).extension().and_then(|e| e.to_str())
        && !e.is_empty()
        && e.len() <= 10
        && e.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return format!(".{e}");
    }
    match mime.split(';').next().unwrap_or("") {
        "image/jpeg" => ".jpg",
        "image/png" => ".png",
        "image/webp" => ".webp",
        "image/gif" => ".gif",
        "video/mp4" => ".mp4",
        "audio/ogg" => ".ogg",
        "audio/mp4" | "audio/aac" => ".m4a",
        "audio/mpeg" => ".mp3",
        "application/pdf" => ".pdf",
        _ => "",
    }
    .to_string()
}
