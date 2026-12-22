//! What the phone changes on a chat (synced as app state): mute, archive, pin, read or
//! unread, deletion, starred messages. Applied to the chat here so both stay the same.

use rusqlite::params;

use super::{NET, Wa};

const TAG_FAVOURITE: &str = "m.favourite";
const TAG_ARCHIVED: &str = "fi.omnichat.archived";

/// A mute as the phone's app state says it (muted, its end in seconds or milliseconds; -1 or
/// 0 while muted: always), as the inbox keeps it: 0 not muted, -1 always, else its end (ms).
/// A mute whose end has passed is no mute.
pub(crate) fn mute_until_of(muted: bool, end: i64, now: i64) -> i64 {
    let until = match (muted, end) {
        (false, _) => 0,
        (true, e) if e <= 0 => -1,
        (true, e) if e < 100_000_000_000 => e * 1000,
        (true, e) => e,
    };
    if until > 0 && until <= now { 0 } else { until }
}

impl Wa {
    pub(super) fn chat_room(&self, jid: &str) -> Option<String> {
        // Read before the database is locked (reading it locks it too).
        let login = self.login();
        let find = |j: &str| -> Option<String> {
            self.inbox
                .db()
                .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=? ORDER BY last_ts DESC LIMIT 1", params![NET, login, j], |r| r.get(0))
                .ok()
        };
        // A person's chat may be filed under their other ID (phone number or LID).
        find(jid).or_else(|| self.alias(jid).and_then(|other| find(&other)))
    }

    fn set_tag(&self, room: &str, tag: &str, on: bool) {
        let db = self.inbox.db();
        let changed = if on {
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
        drop(db);
        if changed > 0 {
            self.inbox.emit("room", room, "", NET, None);
        }
    }

    pub(crate) fn on_archive(&self, jid: &str, archived: bool) {
        if let Some(room) = self.chat_room(jid) {
            self.set_tag(&room, TAG_ARCHIVED, archived);
        }
    }

    pub(crate) fn on_pin(&self, jid: &str, pinned: bool) {
        if let Some(room) = self.chat_room(jid) {
            self.set_tag(&room, TAG_FAVOURITE, pinned);
        }
    }

    /// `end`: when the mute ends (seconds or milliseconds; -1 or 0 while muted: always).
    pub(crate) fn on_mute(&self, jid: &str, muted: bool, end: i64) {
        let Some(room) = self.chat_room(jid) else { return };
        let until = mute_until_of(muted, end, crate::inbox::now_ms());
        let _ = self.inbox.db().execute("UPDATE room SET muted_until=? WHERE room_id=?", params![until, room]);
        self.inbox.emit("room", &room, "", NET, None);
    }

    pub(super) fn init_stars(&self) {
        let _ = self.inbox.db().execute_batch(
            "CREATE TABLE IF NOT EXISTS wa_star (slot INTEGER NOT NULL, id TEXT NOT NULL, starred INTEGER NOT NULL, ts INTEGER NOT NULL, PRIMARY KEY (slot, id))",
        );
    }

    /// Keeps a message's star state and its time; false when a newer one is already kept (an
    /// old star replayed by a snapshot never undoes a later unstar).
    pub(super) fn note_star(&self, id: &str, starred: bool, ts: i64) -> bool {
        self.inbox
            .db()
            .execute(
                "INSERT INTO wa_star (slot, id, starred, ts) VALUES (?1,?2,?3,?4)
                 ON CONFLICT (slot, id) DO UPDATE SET starred=excluded.starred, ts=excluded.ts WHERE excluded.ts>=wa_star.ts",
                params![self.slot, id, starred, ts],
            )
            .is_ok_and(|n| n > 0)
    }

    pub(super) fn forget_stars(&self) {
        let _ = self.inbox.db().execute("DELETE FROM wa_star WHERE slot=?", [self.slot]);
    }

    /// A message just filed that the phone had starred before it was here (the history often
    /// comes after the stars).
    pub(super) fn star_filed(&self, room: &str, id: &str) {
        let starred = self.inbox.db().query_row("SELECT starred FROM wa_star WHERE slot=? AND id=?", params![self.slot, id], |r| r.get::<_, bool>(0));
        if starred.unwrap_or(false) {
            self.show_star(room, id, true);
        }
    }

    /// A message starred or unstarred on the phone (`id`: its WhatsApp ID) at `ts`.
    pub(crate) fn on_star(&self, jid: &str, id: &str, starred: bool, ts: i64) {
        if !self.note_star(id, starred, ts) {
            return;
        }
        if let Some(room) = self.chat_room(jid) {
            self.show_star(&room, id, starred);
        }
    }

    /// The phone's favourite chats (its "Favourites" filter, not its pins), whole and in order:
    /// kept as the phone files them, unless a newer list is already here.
    pub(crate) fn on_favorites(&self, chats: Vec<String>, ts: i64) {
        let key = self.skey("favorites");
        let kept = self.inbox.setting(&key).and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
        if kept.is_some_and(|k| k["ts"].as_i64().unwrap_or(0) > ts) {
            return;
        }
        self.inbox.set_setting(&key, &serde_json::json!({ "ts": ts, "chats": chats }).to_string());
    }

    /// The rooms of the phone's favourite chats, in its order; None: its list isn't known yet
    /// (nothing may be sent back then, it would erase favourites not seen here).
    pub fn favorites(&self) -> Option<Vec<String>> {
        let kept: serde_json::Value = serde_json::from_str(&self.inbox.setting(&self.skey("favorites"))?).ok()?;
        let mut rooms: Vec<String> = vec![];
        for room in kept["chats"].as_array()?.iter().filter_map(|c| self.chat_room(c.as_str()?)) {
            if !rooms.contains(&room) {
                rooms.push(room);
            }
        }
        Some(rooms)
    }

    fn show_star(&self, room: &str, id: &str, starred: bool) {
        let Some(event) = self.inbox.event_of(room, id) else { return };
        let db = self.inbox.db();
        let changed = if starred {
            db.execute("INSERT OR IGNORE INTO starred (event_id, room_id, ts) VALUES (?,?,?)", params![event, room, crate::inbox::now_ms()])
        } else {
            db.execute("DELETE FROM starred WHERE event_id=?", [&event])
        }
        .unwrap_or(0);
        drop(db);
        if changed > 0 {
            self.inbox.emit("starred", room, &event, NET, None);
        }
    }

    /// Seconds or milliseconds, as WhatsApp sends either: milliseconds.
    fn ms(t: i64) -> i64 {
        if t < 100_000_000_000 { t * 1000 } else { t }
    }

    // `on_mark_read` (read or marked unread on the phone): see read_sync.rs.

    /// Deleted on the phone: the messages the deletion covers go (not those received since);
    /// with none left, the chat leaves the list until a new message. Without a range, nothing
    /// is deleted (it can't be told which messages it meant).
    pub(crate) fn on_delete_chat(&self, jid: &str, upto: Option<i64>) {
        self.remove_upto(jid, upto, false);
    }

    /// Cleared on the phone ("Clear chat"): the messages it covers go, the chat stays in the
    /// list where it was.
    pub(crate) fn on_clear_chat(&self, jid: &str, upto: Option<i64>) {
        self.remove_upto(jid, upto, true);
    }

    /// Deleted for me on the phone: that message is no longer shown here.
    pub(crate) fn on_delete_for_me(&self, jid: &str, id: &str) {
        let Some(room) = self.chat_room(jid) else { return };
        if let Some(event) = self.inbox.event_of(&room, id) {
            self.inbox.hide_events(&[event]);
            self.inbox.emit("room", &room, "", NET, None);
        }
    }

    fn remove_upto(&self, jid: &str, upto: Option<i64>, keep_place: bool) {
        let Some(upto) = upto.map(Self::ms) else { return };
        let Some(room) = self.chat_room(jid) else { return };
        let mut db = self.inbox.db();
        // One transaction: rolled back as a whole when a step fails (never left open on the
        // shared connection).
        let done = db.transaction().and_then(|tx| {
            let p = rusqlite::params![room, upto];
            tx.execute("DELETE FROM reaction WHERE room_id=?1 AND target IN (SELECT event_id FROM event WHERE room_id=?1 AND state_key IS NULL AND ts<=?2)", p)?;
            tx.execute("DELETE FROM rs_message WHERE room_id=?1 AND event_id IN (SELECT event_id FROM event WHERE room_id=?1 AND state_key IS NULL AND ts<=?2)", p)?;
            tx.execute("DELETE FROM event WHERE room_id=?1 AND state_key IS NULL AND ts<=?2", p)?;
            tx.execute(
                "UPDATE room SET
                     last_event=COALESCE((SELECT event_id FROM event WHERE room_id=?1 AND state_key IS NULL ORDER BY ts DESC LIMIT 1), ''),
                     last_ts=CASE WHEN ?2 THEN last_ts ELSE COALESCE((SELECT MAX(ts) FROM event WHERE room_id=?1 AND state_key IS NULL), 0) END,
                     unread=MIN(unread, (SELECT COUNT(*) FROM event WHERE room_id=?1 AND state_key IS NULL)),
                     marked_unread=0
                   WHERE room_id=?1",
                rusqlite::params![room, keep_place],
            )?;
            tx.commit()
        });
        if let Err(e) = done {
            log::warn!("whatsapp: a chat deleted on the phone was not deleted here: {e}");
        }
        drop(db);
        self.inbox.emit("room", &room, "", NET, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crate::inbox::{Inbox, NewMessage};

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    /// Stars from the phone: one that came before its message, and an old one replayed after a
    /// later unstar. Its favourite chats: the newest list wins, unknown until one comes.
    #[test]
    fn stars_and_favorites_of_the_phone() {
        let dir = std::env::temp_dir().join(format!("omni-wa-stars-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        inbox.set_setting("wa.me", "41790000000@s.whatsapp.net");
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        let chat = "41790000001@s.whatsapp.net";
        let room = wa.room(chat, false, "Bob").unwrap();
        let stars = || -> i64 { inbox.db().query_row("SELECT COUNT(*) FROM starred", [], |r| r.get(0)).unwrap() };
        wa.on_star(chat, "M1", true, 100);
        assert_eq!(stars(), 0);
        inbox.add_message(NET, NewMessage { room: &room, remote_id: "M1", remote_sender: chat, mine: false, ts: 50, content: serde_json::json!({ "msgtype": "m.text", "body": "hi" }), status: "sent", live: false });
        wa.star_filed(&room, "M1");
        assert_eq!(stars(), 1);
        wa.on_star(chat, "M1", false, 300);
        wa.on_star(chat, "M1", true, 200);
        assert_eq!(stars(), 0, "the later unstar stays");
        wa.on_star(chat, "M1", true, 400);
        assert_eq!(stars(), 1);

        assert_eq!(wa.favorites(), None);
        wa.on_favorites(vec![chat.into(), "unknown@g.us".into()], 200);
        wa.on_favorites(vec![], 100);
        assert_eq!(wa.favorites(), Some(vec![room]));
        wa.on_favorites(vec![], 300);
        assert_eq!(wa.favorites(), Some(vec![]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Mutes set on the phone (WhatsApp's 8 hours, 1 week, Always, or unmuted) as kept here.
    #[test]
    fn mutes_from_the_phone() {
        let now = 1_700_000_000_000;
        assert_eq!(mute_until_of(false, 0, now), 0);
        assert_eq!(mute_until_of(false, now + 5, now), 0, "unmuted, whatever end it carries");
        assert_eq!(mute_until_of(true, -1, now), -1, "Always");
        assert_eq!(mute_until_of(true, 0, now), -1);
        let eight_hours = now + 8 * 3_600_000;
        assert_eq!(mute_until_of(true, eight_hours, now), eight_hours, "an end in milliseconds");
        assert_eq!(mute_until_of(true, eight_hours / 1000, now), eight_hours / 1000 * 1000, "an end in seconds");
        assert_eq!(mute_until_of(true, now - 1000, now), 0, "a mute that already ended");
    }
}
