// The app's paid features, checked here rather than in the app's Kotlin (which a modified app
// changes with one line): messages sent on the user's behalf (a group message, the away
// message), the data of the paid features (quick replies, client cards, the Instagram
// audience), follow-ups, locked chats and Extra Privacy's protections (shield.rs).
//
// A feature's data stays when its plan ends, unreadable until the plan comes back. A locked
// chat stays locked whatever the plan: only locking a new chat needs Extra Privacy.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};

type R<T> = Result<T, EngineError>;

/// The paid features' data, by feature, and the locked chats.
pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS paid_item (
    feature TEXT NOT NULL,
    key     TEXT NOT NULL,
    value   TEXT NOT NULL,
    ts      INTEGER NOT NULL,
    PRIMARY KEY (feature, key)
);
CREATE TABLE IF NOT EXISTS chat_lock (
    room_id TEXT PRIMARY KEY,
    ts      INTEGER NOT NULL
);
"#;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tier {
    Plus,
    Premium,
    Privacy,
}

/// The plan each paid feature needs.
fn tier_of(feature: &str) -> Option<Tier> {
    match feature {
        "quick_replies" | "follow_ups" => Some(Tier::Plus),
        "broadcast" | "away" | "cards" | "audience" => Some(Tier::Premium),
        "shield" | "chat_lock" | "private" => Some(Tier::Privacy),
        _ => None,
    }
}

/// The features whose data the engine keeps (`paid_items`).
const STORED: &[&str] = &["quick_replies", "cards", "audience"];

fn refused() -> EngineError {
    EngineError::msg("premium feature")
}

impl Engine {
    pub(crate) fn paid_allowed(&self, feature: &str) -> R<()> {
        let ok = match tier_of(feature) {
            Some(Tier::Plus) => crate::premium::plus(&self.dir),
            Some(Tier::Premium) => crate::premium::premium(&self.dir),
            Some(Tier::Privacy) => crate::premium::privacy(&self.dir),
            None => false,
        };
        if ok { Ok(()) } else { Err(refused()) }
    }

    fn stored(&self, feature: &str) -> R<()> {
        if STORED.contains(&feature) { self.paid_allowed(feature) } else { Err(refused()) }
    }

    /// The locked chats, whatever the plan.
    pub(crate) fn locked_chats(&self) -> Vec<String> {
        let db = self.inbox.db();
        db.prepare("SELECT room_id FROM chat_lock")
            .and_then(|mut st| st.query_map([], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
            .unwrap_or_default()
    }
}

/// `{key: value}` from the app's JSON (an object of strings; other values as their JSON).
fn items_of(json: &str) -> R<Vec<(String, String)>> {
    let v: Value = serde_json::from_str(json).map_err(|e| EngineError::msg(e.to_string()))?;
    let o = v.as_object().ok_or_else(|| EngineError::msg("expected an object"))?;
    Ok(o.iter().map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))).collect())
}

#[uniffi::export]
impl Engine {
    /// A text sent by a paid feature (`broadcast`, `away`): refused without its plan, otherwise
    /// sent as `send_text` does.
    pub fn send_paid_text(&self, feature: String, room_id: String, text: String) -> R<String> {
        self.paid_allowed(&feature)?;
        self.send_text(room_id, text, String::new())
    }

    /// A file sent by a paid feature (`broadcast`): refused without its plan, otherwise sent as
    /// `send_file` does.
    pub fn send_paid_file(&self, feature: String, room_id: String, path: String) -> R<String> {
        self.paid_allowed(&feature)?;
        self.send_file(room_id, path, String::new())
    }

    // ---- The paid features' data ----

    /// A paid feature's data (`quick_replies`, `cards` by chat, `audience` by account), as
    /// `{key: value}`: refused without its plan.
    pub fn paid_items(&self, feature: String) -> R<String> {
        self.stored(&feature)?;
        let db = self.inbox.db();
        let mut st = db.prepare("SELECT key, value FROM paid_item WHERE feature=? ORDER BY ts, rowid")?;
        let mut out = serde_json::Map::new();
        for row in st.query_map([&feature], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (k, v) = row?;
            out.insert(k, Value::String(v));
        }
        Ok(Value::Object(out).to_string())
    }

    /// One item of a paid feature ("" when there is none): refused without its plan.
    pub fn paid_item(&self, feature: String, key: String) -> R<String> {
        self.stored(&feature)?;
        Ok(self.inbox.db().query_row("SELECT value FROM paid_item WHERE feature=? AND key=?", params![feature, key], |r| r.get(0)).optional()?.unwrap_or_default())
    }

    /// Keeps (an empty `value`: forgets) one item of a paid feature: refused without its plan.
    pub fn set_paid_item(&self, feature: String, key: String, value: String) -> R<()> {
        self.stored(&feature)?;
        let db = self.inbox.db();
        if value.is_empty() {
            db.execute("DELETE FROM paid_item WHERE feature=? AND key=?", params![feature, key])?;
        } else {
            db.execute(
                "INSERT INTO paid_item (feature, key, value, ts) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (feature, key) DO UPDATE SET value=excluded.value",
                params![feature, key, value, crate::inbox::now_ms()],
            )?;
        }
        Ok(())
    }

    /// Replaces a paid feature's whole data (the quick replies' order): refused without its plan.
    pub fn set_paid_items(&self, feature: String, items_json: String) -> R<()> {
        self.stored(&feature)?;
        let items = items_of(&items_json)?;
        let mut db = self.inbox.db();
        let tx = db.transaction()?;
        tx.execute("DELETE FROM paid_item WHERE feature=?", [&feature])?;
        let now = crate::inbox::now_ms();
        for (i, (k, v)) in items.iter().enumerate() {
            tx.execute("INSERT OR REPLACE INTO paid_item (feature, key, value, ts) VALUES (?1, ?2, ?3, ?4)", params![feature, k, v, now + i as i64])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Once per feature, whatever the plan: what older versions kept in the app (`{key:
    /// value}`; for `chat_lock`, `{room_id: ""}`) comes into the engine. Items already here stay.
    /// A user whose plan ended keeps their data this way (unreadable until the plan is back).
    pub fn paid_import(&self, feature: String, items_json: String) -> R<()> {
        if !STORED.contains(&feature.as_str()) && feature != "chat_lock" {
            return Err(refused());
        }
        let items = items_of(&items_json)?;
        let done = format!("paid.imported.{feature}");
        if self.inbox.setting(&done).is_some() {
            return Err(EngineError::msg("already imported"));
        }
        let mut db = self.inbox.db();
        let tx = db.transaction()?;
        let now = crate::inbox::now_ms();
        for (i, (k, v)) in items.iter().enumerate() {
            if feature == "chat_lock" {
                tx.execute("INSERT OR IGNORE INTO chat_lock (room_id, ts) VALUES (?1, ?2)", params![k, now])?;
            } else {
                tx.execute("INSERT OR IGNORE INTO paid_item (feature, key, value, ts) VALUES (?1, ?2, ?3, ?4)", params![feature, k, v, now + i as i64])?;
            }
        }
        tx.execute("INSERT OR REPLACE INTO setting (key, value) VALUES (?1, '1')", [&done])?;
        tx.commit()?;
        Ok(())
    }

    /// How many of these items (`{key: value}`) the engine holds as they are, whatever the plan:
    /// the app deletes its old copy only when all of them are here. Tells nothing the app
    /// didn't give.
    pub fn paid_verify(&self, feature: String, items_json: String) -> u32 {
        let Ok(items) = items_of(&items_json) else { return 0 };
        let db = self.inbox.db();
        items
            .iter()
            .filter(|(k, v)| {
                if feature == "chat_lock" {
                    db.query_row("SELECT EXISTS (SELECT 1 FROM chat_lock WHERE room_id=?)", [k], |r| r.get::<_, bool>(0)).unwrap_or(false)
                } else {
                    db.query_row("SELECT value FROM paid_item WHERE feature=? AND key=?", params![feature, k], |r| r.get::<_, String>(0)).ok().as_deref() == Some(v.as_str())
                }
            })
            .count() as u32
    }

    // ---- Locked chats ----

    /// The locked chats, whatever the plan (a lock never opens because a plan ended): `[room_id]`.
    pub fn chat_locks(&self) -> String {
        json!(self.locked_chats()).to_string()
    }

    /// Locks a chat (Extra Privacy) or takes its lock away (always allowed).
    pub fn set_chat_lock(&self, room_id: String, on: bool) -> R<()> {
        if on {
            self.paid_allowed("chat_lock")?;
            self.inbox.db().execute("INSERT OR IGNORE INTO chat_lock (room_id, ts) VALUES (?1, ?2)", params![room_id, crate::inbox::now_ms()])?;
        } else {
            self.inbox.db().execute("DELETE FROM chat_lock WHERE room_id=?", [&room_id])?;
        }
        Ok(())
    }

    // ---- Follow-ups ----

    /// One-to-one chats whose last message is the user's (`mine`: waiting for an answer) or the
    /// other person's (waiting for the user), at least `min_days` old and less than 180 days,
    /// newest first: `[room_id]`. Plus.
    pub fn follow_ups(&self, mine: bool, min_days: u32) -> R<String> {
        self.paid_allowed("follow_ups")?;
        let now = crate::inbox::now_ms();
        let db = self.inbox.db();
        let mut st = db.prepare(
            "SELECT r.room_id FROM room r JOIN event ev ON ev.event_id = r.last_event
             WHERE r.kind='chat' AND r.is_dm=1 AND r.is_request=0 AND r.server='' AND r.last_ts > 0 AND ev.redacted=0
               AND (ev.sender = ?1) = ?2 AND r.last_ts <= ?3 AND r.last_ts > ?4
             ORDER BY r.last_ts DESC",
        )?;
        let ids: Vec<String> = st
            .query_map(params![crate::inbox::ME, mine, now - min_days as i64 * 86_400_000, now - 180 * 86_400_000], |r| r.get::<_, String>(0))?
            .flatten()
            .filter(|r| !self.inbox.private.has(r))
            .collect();
        Ok(json!(ids).to_string())
    }

    // ---- Extra Privacy's protections (shield.rs) ----

    /// A text to send with its links cleaned: `{text, n}` (n: links changed). Unchanged
    /// without Extra Privacy.
    pub fn shield_clean_text(&self, text: String) -> String {
        if self.paid_allowed("shield").is_err() {
            return json!({ "text": text, "n": 0 }).to_string();
        }
        let (text, n) = crate::shield::clean_text(&text);
        json!({ "text": text, "n": n }).to_string()
    }

    /// A link to open, cleaned (unchanged without Extra Privacy).
    pub fn shield_clean_link(&self, url: String) -> String {
        if self.paid_allowed("shield").is_err() { url } else { crate::shield::clean_link(&url) }
    }

    /// Whether a sign-in page's request only tracks the visitor (false without Extra Privacy).
    pub fn shield_is_tracker(&self, url: String) -> bool {
        self.paid_allowed("shield").is_ok() && crate::shield::is_tracker(&url)
    }

    /// Whether a link's picture comes from a third party's server (false without Extra Privacy).
    pub fn shield_hides_preview(&self, url: String) -> bool {
        self.paid_allowed("shield").is_ok() && crate::shield::hides_preview(&url)
    }

    /// A JPEG, PNG or WebP copied to `to` without its place, device and date: false without
    /// Extra Privacy or when it can't be cleaned (the app then sends the original).
    pub fn shield_clean_file(&self, from: String, to: String) -> bool {
        self.paid_allowed("shield").is_ok() && crate::shield::clean_file(&from, &to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::ChangeListener;
    use crate::premium::with_tier;
    use std::sync::Arc;

    struct Sink;
    impl ChangeListener for Sink {
        fn on_change(&self, _change_json: String) {}
    }

    fn refused(r: R<String>) -> bool {
        matches!(r, Err(e) if e.to_string().contains("premium feature"))
    }

    #[test]
    fn paid_sends_need_their_plan() {
        let dir = std::env::temp_dir().join(format!("omnicore-paid-{}", crate::engine::session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink)).unwrap();
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33655555555@s.whatsapp.net", true, "Dan");
        for tier in ["", "plus"] {
            with_tier(tier, || {
                assert!(refused(e.send_paid_text("broadcast".into(), room.clone(), "hi".into())), "group message on {tier:?}");
                assert!(refused(e.send_paid_text("away".into(), room.clone(), "hi".into())), "away message on {tier:?}");
                assert!(refused(e.send_paid_file("broadcast".into(), room.clone(), "/nonexistent.jpg".into())));
            });
        }
        with_tier("premium", || {
            // Past the plan's check (no account is connected here, so the send itself fails).
            assert!(!refused(e.send_paid_text("broadcast".into(), room.clone(), "hi".into())));
            assert!(!refused(e.send_paid_text("away".into(), room.clone(), "hi".into())));
            // An unknown feature is never a way around the check.
            assert!(refused(e.send_paid_text("anything".into(), room.clone(), "hi".into())));
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
