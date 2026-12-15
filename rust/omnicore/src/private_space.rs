//! The private space (Extra Privacy): chats the user moved out of the inbox into a hidden
//! space. The engine flags them (`private_room`) and leaves them out of everything the app
//! shows elsewhere (the chat list, search, counts, statistics) and of everything the paired
//! computer gets (the chats it copies, the changes it hears, the calls it makes on the phone).
//! They show only while a private session is open: started after the user's secret way in and
//! the phone's own authentication, it ends when the app closes it or after a short time
//! without a touch, whatever the app does.
//!
//! What a change of a private chat becomes: never sent to the computer; to the app only while
//! a session is open, marked `"private": true` (the app keeps such changes away from its other
//! screens); a new message otherwise only as `{"kind": "private_notify"}` (no chat, no
//! sender, no text) when the user asked for a neutral notification.

use std::collections::{HashMap, HashSet};
use std::sync::RwLock;
use std::time::{Duration, Instant};

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

/// The tables: the private chats, and the space's own settings (its way in among them).
pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS private_room (
    room_id TEXT PRIMARY KEY,
    ts      INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS private_account (
    network TEXT NOT NULL,
    login TEXT NOT NULL,
    hidden INTEGER NOT NULL,
    PRIMARY KEY(network, login)
);
-- Sync can start before the login screen receives the account ID. The empty
-- login stores the destination for new IDs, known accounts keep their own.
CREATE TRIGGER IF NOT EXISTS private_new_room AFTER INSERT ON room
WHEN COALESCE((SELECT hidden FROM private_account WHERE network=NEW.network AND login=NEW.login_id),
              (SELECT hidden FROM private_account WHERE network=NEW.network AND login=''), 0)
BEGIN
    INSERT OR IGNORE INTO private_account VALUES(NEW.network, NEW.login_id, 1);
    INSERT OR IGNORE INTO private_room VALUES(NEW.room_id, NEW.created_ts);
END;
CREATE TABLE IF NOT EXISTS private_conf (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

/// How long a session lasts without a touch, by default.
pub const DEFAULT_IDLE_SECS: u64 = 60;
/// The choices the space offers (seconds).
pub const IDLE_CHOICES: &[u64] = &[30, 60, 120, 300];

#[derive(Default)]
pub struct PrivateState {
    inner: RwLock<Inner>,
}

#[derive(Default)]
struct Inner {
    rooms: HashSet<String>,
    accounts: HashMap<String, HashMap<String, bool>>,
    /// Until when the open session lasts (None: closed).
    until: Option<Instant>,
    idle: Duration,
    /// A new message of a private chat: "none" (default) or "neutral".
    notify: String,
}

impl PrivateState {
    fn read(&self) -> std::sync::RwLockReadGuard<'_, Inner> {
        self.inner.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Inner> {
        self.inner.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Reads the flags and settings kept in the database (at start).
    pub fn load(&self, db: &Connection) -> rusqlite::Result<()> {
        // A partial read must never make private conversations public.
        let rooms = db.prepare("SELECT room_id FROM private_room")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        self.load_accounts(db)?;
        let mut w = self.write();
        w.rooms = rooms;
        w.idle = Duration::from_secs(conf(db, "idle").and_then(|v| v.parse().ok()).filter(|s| IDLE_CHOICES.contains(s)).unwrap_or(DEFAULT_IDLE_SECS));
        w.notify = conf(db, "notify").unwrap_or_default();
        Ok(())
    }

    // Account selection also runs under other locks. Never take the database
    // mutex to decide which account can be the default.
    pub(crate) fn load_accounts(&self, db: &Connection) -> rusqlite::Result<()> {
        let mut accounts = HashMap::<String, HashMap<String, bool>>::new();
        let mut st = db.prepare("SELECT network, login, hidden FROM private_account")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        for row in rows {
            let (net, login, hidden) = row?;
            accounts.entry(net).or_default().insert(login, hidden);
        }
        self.write().accounts = accounts;
        Ok(())
    }

    pub(crate) fn account_hidden(&self, net: &str, login: &str) -> bool {
        self.read().accounts.get(net).and_then(|m| m.get(login).or_else(|| m.get(""))).copied().unwrap_or(false)
    }

    /// Whether a chat is in the private space.
    pub fn has(&self, room: &str) -> bool {
        !room.is_empty() && self.read().rooms.contains(room)
    }

    pub fn rooms(&self) -> Vec<String> {
        self.read().rooms.iter().cloned().collect()
    }

    pub fn any(&self) -> bool {
        !self.read().rooms.is_empty()
    }

    /// Whether a session is open now.
    pub fn open_now(&self) -> bool {
        self.read().until.is_some_and(|u| Instant::now() < u)
    }

    /// A private chat that must not show now (no session open).
    pub fn hidden(&self, room: &str) -> bool {
        self.has(room) && !self.open_now()
    }

    pub(crate) fn set_room(&self, room: &str, on: bool) {
        let mut w = self.write();
        if on {
            w.rooms.insert(room.to_string());
        } else {
            w.rooms.remove(room);
        }
    }

    pub(crate) fn start(&self) {
        let mut w = self.write();
        w.until = Some(Instant::now() + w.idle);
    }

    /// The user is still there: the session goes on. False when it already ended.
    pub(crate) fn touch(&self) -> bool {
        let mut w = self.write();
        match w.until {
            Some(u) if Instant::now() < u => {
                w.until = Some(Instant::now() + w.idle);
                true
            }
            _ => {
                w.until = None;
                false
            }
        }
    }

    pub(crate) fn end(&self) {
        self.write().until = None;
    }

    pub(crate) fn set_idle(&self, secs: u64) {
        self.write().idle = Duration::from_secs(secs);
    }

    pub(crate) fn idle_secs(&self) -> u64 {
        self.read().idle.as_secs()
    }

    pub(crate) fn set_notify(&self, mode: &str) {
        self.write().notify = mode.to_string();
    }

    pub(crate) fn notify(&self) -> String {
        let n = self.read().notify.clone();
        if n == "neutral" { n } else { "none".into() }
    }

    /// What the app gets for a change of a private chat (None: nothing). Never the link's.
    pub fn app_change(&self, kind: &str, change: &mut Value) -> Option<String> {
        if self.open_now() {
            change["private"] = Value::Bool(true);
            return Some(change.to_string());
        }
        (kind == "notify" && self.notify() == "neutral").then(|| r#"{"kind":"private_notify"}"#.to_string())
    }

    /// How a call with a chat's person is shown, decided when it starts ringing (a session that
    /// ends during the call doesn't cut its screen off).
    pub fn call_show(&self, room: &str) -> CallShow {
        if !self.has(room) {
            CallShow::Normal
        } else if self.open_now() {
            CallShow::Private
        } else if self.notify() == "neutral" {
            CallShow::Neutral
        } else {
            CallShow::Silent
        }
    }

    #[cfg(test)]
    pub(crate) fn expire_now(&self) {
        let mut w = self.write();
        if w.until.is_some() {
            w.until = Some(Instant::now() - Duration::from_millis(1));
        }
    }
}

/// How a call is shown. Calls with the person of a private chat never reach the paired
/// computer; with the space closed they don't ring at all (`Silent`: the call goes unanswered,
/// as a missed call does, and nothing tells the caller), or ring as "Mosaik" with no name when
/// the user chose neutral notifications.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum CallShow {
    #[default]
    Normal,
    /// A private chat's call while the space is open: to the app only, marked private.
    Private,
    Neutral,
    Silent,
}

/// The name a neutral call rings with.
pub const NEUTRAL_CALLER: &str = "Mosaik";

pub(crate) fn account_hidden(db: &Connection, network: &str, login: &str) -> bool {
    db.query_row("SELECT hidden FROM private_account WHERE network=?1 AND login IN ('', ?2)
                  ORDER BY login DESC LIMIT 1", params![network, login], |r| r.get(0))
        .optional().map(|v| v.unwrap_or(false)).unwrap_or(true)
}

/// Freeze existing accounts before routing a new login, including after a restart.
pub(crate) fn route_login(db: &Connection, network: &str, existing: &[String], hidden: bool) -> rusqlite::Result<()> {
    let tx = db.unchecked_transaction()?;
    for login in existing.iter().filter(|id| !id.is_empty()) {
        tx.execute("INSERT OR IGNORE INTO private_account VALUES(?,?,?)",
            params![network, login, account_hidden(&tx, network, login)])?;
    }
    tx.execute("INSERT OR REPLACE INTO private_account VALUES(?, '', ?)", params![network, hidden])?;
    tx.commit()
}

pub fn conf(db: &Connection, key: &str) -> Option<String> {
    db.query_row("SELECT value FROM private_conf WHERE key=?", [key], |r| r.get(0)).optional().ok().flatten()
}

pub fn set_conf(db: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    if value.is_empty() {
        db.execute("DELETE FROM private_conf WHERE key=?", [key])?;
    } else {
        db.execute("INSERT INTO private_conf (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value=excluded.value", params![key, value])?;
    }
    Ok(())
}

/// A way in the app offers: a long press on the Settings title (`title`), on the version line
/// in About (`about`) or on one of the settings' rows (`row:<id>`), or 5 to 9 taps on the
/// version line in About (`version:<n>`).
pub fn valid_gesture(g: &str) -> bool {
    match g.split_once(':') {
        None => matches!(g, "title" | "about"),
        Some(("row", id)) => !id.is_empty() && id.len() <= 24 && id.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
        Some(("version", n)) => n.parse::<u8>().is_ok_and(|n| (5..=9).contains(&n)) && !n.starts_with('0'),
        _ => false,
    }
}

/// Compares without stopping at the first difference.
pub fn same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// What the paired computer may get: never anything of a private chat, whatever the session.
impl crate::inbox::Inbox {
    /// The network of a chat (or of an event's chat) the computer may use; None for a chat of
    /// the private space, or an event of one, even when named along with another chat.
    pub fn shared_network_of(&self, room: &str, event: &str) -> Option<String> {
        if self.private.has(room) {
            return None;
        }
        if !event.is_empty() && self.private.any() {
            let in_room: Option<String> = self.db().query_row("SELECT room_id FROM event WHERE event_id=?", [event], |r| r.get(0)).optional().ok().flatten();
            if in_room.is_some_and(|r| self.private.has(&r)) {
                return None;
            }
        }
        self.network_of(room, event)
    }

    /// A log without the lines naming a private chat (its ID, its ID on the network, its name).
    pub fn without_private(&self, log: &str) -> String {
        if !self.private.any() {
            return log.to_string();
        }
        let mut marks: Vec<String> = vec![];
        {
            let db = self.db();
            if let Ok(mut st) = db.prepare("SELECT r.room_id, r.portal_id, r.name FROM room r JOIN private_room p USING (room_id)") {
                let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)));
                for (id, portal, name) in rows.into_iter().flatten().flatten() {
                    marks.extend([id, portal, name]);
                }
            }
        }
        marks.extend(self.private.rooms());
        marks.retain(|m| m.chars().count() >= 3);
        log.lines().filter(|l| !marks.iter().any(|m| l.contains(m.as_str()))).collect::<Vec<_>>().join("\n")
    }

    pub fn shared_room(&self, room: &str) -> bool {
        !self.private.has(room)
    }

    /// Whether a picture, video or voice note belongs to a private chat.
    pub fn private_media(&self, uri: &str) -> bool {
        if !self.private.any() || uri.is_empty() {
            return false;
        }
        let db = self.db();
        let by_source: bool = db
            .query_row("SELECT EXISTS (SELECT 1 FROM rs_media WHERE uri=?1 AND room_id IN (SELECT room_id FROM private_room))", [uri], |r| r.get(0))
            .unwrap_or(false);
        by_source
            || db
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM event WHERE room_id IN (SELECT room_id FROM private_room) AND instr(content, ?1) > 0)",
                    [format!("\"{uri}\"")],
                    |r| r.get(0),
                )
                .unwrap_or(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ways_in() {
        for g in ["title", "about", "row:privacy", "row:about", "version:5", "version:9"] {
            assert!(valid_gesture(g), "{g}");
        }
        for g in ["", "titles", "row:", "row:Privacy", "row:a-b", "version:4", "version:10", "version:07", "version:x", "other:1"] {
            assert!(!valid_gesture(g), "{g}");
        }
        assert!(same("row:about", "row:about"));
        assert!(!same("row:about", "row:abouts"));
        assert!(!same("title", "compo"));
    }
}
