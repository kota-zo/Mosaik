//! Read state from the phone: a chat read (or marked unread) in WhatsApp on the phone is read
//! (or unread) here too. Two events carry it: the phone's app-state mutation `markChatAsRead`
//! (read or not, up to which message) and the receipts of the account's own other device
//! (`read` / `read-self`, from the account itself) for the messages it read.

use super::Wa;

/// Seconds or milliseconds, as WhatsApp sends either: milliseconds.
fn millis(t: i64) -> i64 {
    if t < 100_000_000_000 { t * 1000 } else { t }
}

impl Wa {
    /// `markChatAsRead` from the phone. `upto`: the last message the action covered. A read
    /// mark older than the chat's last message (an old mutation replayed by a sync) leaves
    /// newer messages unread; `read` false is "Mark as unread".
    pub(crate) fn on_mark_read(&self, jid: &str, read: bool, upto: Option<i64>) {
        let Some(room) = self.chat_room(jid) else { return };
        if !read {
            self.inbox.marked_unread_elsewhere(&room, true);
            return;
        }
        let last: i64 = self.inbox.db().query_row("SELECT last_ts FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap_or(0);
        match upto.map(millis) {
            Some(t) if t + 1000 < last => {
                self.inbox.read_elsewhere(&room, t, true);
            }
            _ => self.inbox.read_here(&room),
        }
    }

    /// Receipts of the account's own other device: it read these messages (`ids`) at `ts`.
    /// The chat is read up to the newest of them (later messages stay unread); with none of
    /// them known here, up to the time of the receipt.
    pub(crate) fn on_own_read(&self, rooms: &[String], ids: &[String], ts: i64) {
        for room in rooms {
            let upto = self.inbox.newest_ts_of(room, ids).unwrap_or(ts);
            self.inbox.read_elsewhere(room, upto, false);
        }
    }

    /// A chat's state as the phone sent it in a history sync (on linking): its unread count
    /// and "marked unread" win over what was counted here from the messages.
    pub(crate) fn history_read_state(&self, room: &str, unread: Option<u32>, marked: Option<bool>) {
        match unread {
            Some(n) if n > 0 => {
                self.inbox.unread_from_network(room, n as i64, None);
            }
            Some(_) => {
                self.inbox.unread_from_network(room, 0, None);
            }
            None => {}
        }
        if let Some(m) = marked {
            self.inbox.marked_unread_elsewhere(room, m);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::*;
    use crate::inbox::{ChangeListener, Inbox, NewMessage};

    struct Sink;
    impl ChangeListener for Sink {
        fn on_change(&self, _: String) {}
    }

    fn setup() -> (Arc<Inbox>, Wa, String, String) {
        let dir = std::env::temp_dir().join(format!("omni-wa-read-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Sink)).unwrap());
        inbox.set_setting("wa.me", "33600000000@s.whatsapp.net");
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        let chat = "41790000001@s.whatsapp.net".to_string();
        let (room, _) = inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", &chat, true, "Pseudo");
        for (id, ts) in [("A1", 1_700_000_100_000), ("A2", 1_700_000_200_000), ("A3", 1_700_000_300_000)] {
            inbox
                .add_message("whatsapp", NewMessage { room: &room, remote_id: id, remote_sender: &chat, mine: false, ts, content: json!({ "msgtype": "m.text", "body": "x" }), status: "", live: true })
                .unwrap();
        }
        (inbox, wa, chat, room)
    }

    fn state(i: &Inbox, room: &str) -> (i64, bool) {
        i.db().query_row("SELECT unread, marked_unread FROM room WHERE room_id=?", [room], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
    }

    #[test]
    fn the_phone_marking_a_chat_read_or_unread() {
        let (inbox, wa, chat, room) = setup();
        assert_eq!(state(&inbox, &room), (3, false));
        // Read on the phone up to the second message (seconds, as the mutation has it).
        wa.on_mark_read(&chat, true, Some(1_700_000_200));
        assert_eq!(state(&inbox, &room), (1, false));
        // "Mark as unread" on the phone, then read there to its last message.
        wa.on_mark_read(&chat, false, None);
        assert_eq!(state(&inbox, &room), (1, true));
        wa.on_mark_read(&chat, true, Some(1_700_000_300));
        assert_eq!(state(&inbox, &room), (0, false));
    }

    /// "Clear chat" on the phone removes the messages it covers and keeps the chat where it
    /// was; "Delete for me" hides that one message.
    #[test]
    fn the_phone_clearing_a_chat_or_deleting_for_me() {
        let (inbox, wa, chat, room) = setup();
        let shown = |i: &Inbox| -> i64 { i.db().query_row("SELECT COUNT(*) FROM event WHERE room_id=? AND state_key IS NULL AND event_id NOT IN (SELECT event_id FROM hidden)", [&room], |r| r.get(0)).unwrap() };
        assert_eq!(shown(&inbox), 3);
        wa.on_delete_for_me(&chat, "A3");
        assert_eq!(shown(&inbox), 2);
        wa.on_delete_for_me(&chat, "UNKNOWN");
        wa.on_clear_chat(&chat, Some(1_700_000_100));
        assert_eq!(shown(&inbox), 1);
        let last_ts: i64 = inbox.db().query_row("SELECT last_ts FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        // The message deleted for me gave the chat back its previous line's time; clearing keeps it.
        assert_eq!(last_ts, 1_700_000_200_000, "the chat keeps its place in the list");
        // Without a range nothing goes.
        wa.on_clear_chat(&chat, None);
        assert_eq!(shown(&inbox), 1);
    }

    #[test]
    fn own_receipts_read_up_to_their_messages() {
        let (inbox, wa, _, room) = setup();
        wa.on_own_read(std::slice::from_ref(&room), &["A1".into(), "A2".into()], 1_700_000_900_000);
        assert_eq!(state(&inbox, &room), (1, false));
        // Messages not known here: up to the time of the receipt.
        wa.on_own_read(std::slice::from_ref(&room), &["ZZ".into()], 1_700_000_900_000);
        assert_eq!(state(&inbox, &room), (0, false));
    }

    #[test]
    fn history_sync_counts_win() {
        let (inbox, wa, _, room) = setup();
        wa.history_read_state(&room, Some(0), Some(true));
        assert_eq!(state(&inbox, &room), (0, true));
        wa.history_read_state(&room, Some(7), Some(false));
        assert_eq!(state(&inbox, &room), (7, false));
    }
}
