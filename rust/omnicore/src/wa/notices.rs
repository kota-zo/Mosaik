//! Lines a chat shows for what can't be read here: a message that couldn't be decrypted yet
//! (replaced by the message itself when the sender's phone sends it again), a Meta AI answer
//! or a view once message that WhatsApp keeps for the phone, and a change of the chat's
//! disappearing messages timer.

use serde_json::{Value, json};
use wacore::types::events::{DecryptFailMode, UndecryptableMessage, UnavailableType};
use wacore::types::message::{BotEditType, MessageCategory};

use whatsapp_rust::prelude::wa;

use super::{Incoming, NET, Wa};
use crate::inbox::{Inbox, NewMessage};

/// Meta AI's own account (WhatsApp's "muse" bot): the answers it writes in a chat with it are
/// encrypted for the phone only.
const META_AI: &str = "1807055946647697@bot";

/// What marks a stand-in for a message not read yet.
const PENDING: &str = "com.omnichat.wa_undecryptable";

/// What WhatsApp told about a message it couldn't hand over.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Unreadable<'a> {
    pub chat: &'a str,
    pub sender: &'a str,
    pub from_me: bool,
    /// WhatsApp says the failure is not to be shown, or it is the phone talking to its devices.
    pub hidden: bool,
    pub view_once: bool,
    /// A bot answer to a message (`<meta target_id>`), and which part of it this is.
    pub bot_target: bool,
    pub bot_edit: Option<BotEditType>,
}

/// The stand-in a chat shows (None: nothing to show).
pub(super) fn unreadable_content(u: &Unreadable) -> Option<Value> {
    // Statuses are shown as stories: nothing to stand in for there.
    if u.hidden || u.chat == "status@broadcast" {
        return None;
    }
    let meta_ai = !u.from_me && u.sender == META_AI && u.bot_target;
    // A Meta AI answer comes in parts (first, the ones after, the last): one line for it.
    if meta_ai && u.bot_edit.is_some_and(|e| e != BotEditType::First) {
        return None;
    }
    let body = if meta_ai {
        "This Meta AI message can only be viewed in WhatsApp on your phone."
    } else if u.view_once && u.from_me {
        "You sent a view once message from another device."
    } else if u.view_once {
        "View once message: open WhatsApp on your phone to see it."
    } else {
        "This message couldn't be decrypted on this phone yet."
    };
    Some(json!({ "msgtype": "m.notice", "body": body, "com.omnichat.unsupported": true, PENDING: true }))
}

impl Wa {
    /// A message WhatsApp couldn't decrypt here: a line in its chat, until the sender's phone
    /// sends it again (WhatsApp asks it to: see `ingest`).
    pub(super) fn on_unreadable(&self, e: &UndecryptableMessage) {
        let info = &e.info;
        let (chat, sender) = (info.source.chat.to_non_ad_string(), info.source.sender.to_non_ad_string());
        let u = Unreadable {
            chat: &chat,
            sender: &sender,
            from_me: info.source.is_from_me,
            hidden: e.decrypt_fail_mode == DecryptFailMode::Hide || info.category == MessageCategory::Peer,
            view_once: e.unavailable_type == UnavailableType::ViewOnce,
            bot_target: info.meta_info.as_ref().and_then(|m| m.target_id.as_ref()).is_some_and(|t| !t.is_empty()),
            bot_edit: info.bot_info.as_ref().and_then(|b| b.edit_type),
        };
        log::info!("whatsapp: a message couldn't be decrypted (unavailable: {}, {:?})", e.is_unavailable, e.unavailable_type);
        let Some(content) = unreadable_content(&u) else { return };
        let id = info.id.to_string();
        self.unreadable_in(&chat, &id, &sender, u.from_me, info.source.is_group, info.timestamp.as_millis(), content);
    }

    fn unreadable_in(&self, chat: &str, id: &str, sender: &str, from_me: bool, group: bool, ts: i64, content: Value) {
        let (chat, group) = super::chat_shown(chat, sender, from_me, group);
        let Some(room) = self.room(chat, group, "") else { return };
        // Already here (read, or already waiting): nothing to add.
        if self.inbox.event_of(&room, id).is_some() {
            return;
        }
        self.inbox.add_message(NET, NewMessage {
            room: &room,
            remote_id: id,
            remote_sender: if from_me { "" } else { sender },
            mine: from_me,
            ts,
            content,
            status: "sent",
            live: false, // the message itself notifies when it comes
        });
    }

    /// "Shared the recent messages with Ana, Bo": the people the group's history was sent to,
    /// five at most by name (as mautrix-whatsapp), by the name known here, else their number.
    pub(super) fn history_notice(&self, n: &wa::message::MessageHistoryNotice) -> Value {
        let to = n.message_history_metadata.as_option().map(|m| m.history_receivers.as_slice()).unwrap_or_default();
        let names: Vec<String> = to.iter().take(5).filter_map(|jid| self.person(jid)).collect();
        let more = to.len() - names.len();
        if names.is_empty() {
            return json!({ "msgtype": "m.notice", "body": "Shared the recent messages with new members" });
        }
        let names = names.join(", ");
        if more == 0 {
            crate::said::notice("Shared the recent messages with %1$s", &[&names])
        } else {
            crate::said::notice("Shared the recent messages with %1$s and %2$s more", &[&names, &more.to_string()])
        }
    }

    /// A person's name: the address book's, else the one they gave, else their phone number.
    fn person(&self, jid: &str) -> Option<String> {
        let jid = super::identity::bare_jid(jid);
        let other = self.alias(&jid);
        let ids = || std::iter::once(jid.as_str()).chain(other.as_deref());
        let known = Some(self.best_name(&jid, "")).filter(|n| !n.is_empty()).or_else(|| {
            let db = self.inbox.db();
            ids().find_map(|j| {
                db.query_row("SELECT displayname FROM profile WHERE user_id=?", [Inbox::user_id(NET, j)], |r| r.get::<_, String>(0)).ok().filter(|n| !n.is_empty())
            })
        });
        known.or_else(|| ids().find_map(|j| j.strip_suffix("@s.whatsapp.net")).map(|n| format!("+{n}")))
    }

    /// The message a stand-in was waiting for came: the stand-in goes, so that the message
    /// takes its place (and a reaction or an edit that couldn't be read leaves no line).
    pub(super) fn drop_pending(&self, room: &str, id: &str) {
        let Some(event) = self.inbox.event_of(room, id) else { return };
        let pending = self
            .inbox
            .db()
            .query_row("SELECT json_extract(content, '$.\"com.omnichat.wa_undecryptable\"') FROM event WHERE event_id=?", [&event], |r| r.get::<_, Option<bool>>(0))
            .ok()
            .flatten()
            .unwrap_or(false);
        if !pending {
            return;
        }
        self.inbox.hide_events(std::slice::from_ref(&event));
        let _ = self.inbox.db().execute("DELETE FROM rs_message WHERE room_id=? AND remote_id=?", rusqlite::params![room, id]);
    }

    /// The chat's disappearing messages timer changed: a line says to what (as Signal's).
    pub(super) fn timer_changed(&self, room: &str, m: &Incoming, secs: u32) {
        self.inbox.add_message(NET, NewMessage {
            room,
            remote_id: m.id,
            remote_sender: if m.from_me { "" } else { m.sender },
            mine: m.from_me,
            ts: m.ts,
            content: crate::signal::expire::notice_content(secs),
            status: "sent",
            live: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use crate::inbox::{ChangeListener, Inbox};
    use whatsapp_rust::prelude::wa;

    struct Sink(Mutex<Vec<String>>);
    impl ChangeListener for Sink {
        fn on_change(&self, change_json: String) {
            self.0.lock().unwrap().push(change_json);
        }
    }

    fn base<'a>() -> Unreadable<'a> {
        Unreadable { chat: "41790000001@s.whatsapp.net", sender: "41790000001@s.whatsapp.net", from_me: false, hidden: false, view_once: false, bot_target: false, bot_edit: None }
    }

    fn body(u: &Unreadable) -> Option<String> {
        unreadable_content(u).map(|c| c["body"].as_str().unwrap().to_string())
    }

    #[test]
    fn stand_ins_say_why() {
        assert_eq!(body(&base()).as_deref(), Some("This message couldn't be decrypted on this phone yet."));
        assert_eq!(body(&Unreadable { hidden: true, ..base() }), None);
        assert_eq!(body(&Unreadable { chat: "status@broadcast", ..base() }), None);
        assert_eq!(body(&Unreadable { view_once: true, ..base() }).as_deref(), Some("View once message: open WhatsApp on your phone to see it."));
        assert_eq!(body(&Unreadable { view_once: true, from_me: true, ..base() }).as_deref(), Some("You sent a view once message from another device."));
        // Meta AI: its first part says the phone shows it, the later parts add nothing.
        let ai = Unreadable { chat: META_AI, sender: META_AI, bot_target: true, ..base() };
        assert_eq!(body(&ai).as_deref(), Some("This Meta AI message can only be viewed in WhatsApp on your phone."));
        assert_eq!(body(&Unreadable { bot_edit: Some(BotEditType::First), ..ai }).as_deref(), Some("This Meta AI message can only be viewed in WhatsApp on your phone."));
        assert_eq!(body(&Unreadable { bot_edit: Some(BotEditType::Inner), ..ai }), None);
        assert_eq!(body(&Unreadable { bot_edit: Some(BotEditType::Last), ..ai }), None);
        // Not an answer to a message: the usual line.
        assert_eq!(body(&Unreadable { bot_target: false, ..ai }).as_deref(), Some("This message couldn't be decrypted on this phone yet."));
    }

    /// The stand-in waits quietly, then the message sent again takes its place (and notifies).
    #[test]
    fn the_message_replaces_its_stand_in() {
        let dir = std::env::temp_dir().join(format!("omni-wa-notices-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let inbox = Arc::new(Inbox::open(&dir, sink.clone()).unwrap());
        inbox.set_setting("wa.me", "33600000000@s.whatsapp.net");
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        let chat = "41790000001@s.whatsapp.net";
        let (room, _) = inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", chat, true, "Pseudo");
        wa.unreadable_in(chat, "3EB0AAAA", chat, false, false, 1_700_000_000_000, unreadable_content(&base()).unwrap());
        assert!(inbox.event_of(&room, "3EB0AAAA").is_some());
        let unread: i64 = inbox.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(unread, 0, "the stand-in doesn't count as unread");
        // Asked again (WhatsApp retries): still one.
        wa.unreadable_in(chat, "3EB0AAAA", chat, false, false, 1_700_000_000_000, unreadable_content(&base()).unwrap());
        let shown = |inbox: &Inbox| -> Vec<String> {
            let db = inbox.db();
            let mut st = db.prepare("SELECT json_extract(content, '$.body') FROM event WHERE room_id=? AND event_id NOT IN (SELECT event_id FROM hidden) ORDER BY ts").unwrap();
            st.query_map([&room], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(shown(&inbox), vec!["This message couldn't be decrypted on this phone yet.".to_string()]);
        let mut msg = wa::Message::default();
        msg.conversation = Some("salut".into());
        wa.ingest(Incoming { chat, id: "3EB0AAAA", sender: chat, from_me: false, group: false, push_name: "", ts: 1_700_000_000_000, message: &msg, live: true });
        assert_eq!(shown(&inbox), vec!["salut".to_string()]);
        let unread: i64 = inbox.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(unread, 1);
        // A reaction that couldn't be read: its stand-in goes, no line stays.
        wa.unreadable_in(chat, "3EB0BBBB", chat, false, false, 1_700_000_001_000, unreadable_content(&base()).unwrap());
        let mut r = wa::message::ReactionMessage::default();
        r.key = wa.key(chat, "3EB0AAAA", chat, false).into();
        r.text = Some("👍".into());
        let mut msg = wa::Message::default();
        msg.reaction_message = r.into();
        wa.ingest(Incoming { chat, id: "3EB0BBBB", sender: chat, from_me: false, group: false, push_name: "", ts: 1_700_000_001_000, message: &msg, live: true });
        assert_eq!(shown(&inbox), vec!["salut".to_string()]);
        // A timer change: a line saying so.
        let mut p = wa::message::ProtocolMessage::default();
        p.r#type = Some(wa::message::protocol_message::Type::EphemeralSetting);
        p.ephemeral_expiration = Some(604_800);
        let mut msg = wa::Message::default();
        msg.protocol_message = p.into();
        wa.ingest(Incoming { chat, id: "3EB0CCCC", sender: chat, from_me: false, group: false, push_name: "", ts: 1_700_000_002_000, message: &msg, live: true });
        assert_eq!(shown(&inbox), vec!["salut".to_string(), "Disappearing messages set to 1 week".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Messages to a broadcast list: the user's own in the list's chat, someone else's in the
    /// chat with them. And who a group's history was shared with.
    #[test]
    fn broadcast_lists_and_shared_history() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("omnicore-wa-lists-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let me = "33600000000@s.whatsapp.net";
        inbox.set_setting("wa.me", me);
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        let (list, ana) = ("1700000000@broadcast", "41790000001@s.whatsapp.net");
        let mut msg = wa::Message::default();
        msg.conversation = Some("bonne année".into());
        let to_list = |id: &'static str, sender: &'static str, from_me: bool| Incoming { chat: list, id, sender, from_me, group: true, push_name: "", ts: 1_700_000_000_000, message: &msg, live: true };
        wa.ingest(to_list("3EB0AAAA", me, true));
        let own = wa.room_of(list).unwrap();
        assert!(inbox.event_of(&own, "3EB0AAAA").is_some());
        let row: (String, bool, i64) = inbox.db().query_row("SELECT name, is_dm, unread FROM room WHERE room_id=?", [&own], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(row, ("Broadcast list".into(), false, 0));
        // Its name on the phone, then kept.
        assert_eq!(wa.room(list, false, "Famille"), Some(own.clone()));
        assert_eq!(wa.room(list, false, ""), Some(own.clone()));
        let name: String = inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [&own], |r| r.get(0)).unwrap();
        assert_eq!(name, "Famille");
        wa.ingest(to_list("3EB0BBBB", ana, false));
        assert!(inbox.event_of(&own, "3EB0BBBB").is_none());
        let dm = wa.room_of(ana).unwrap();
        assert!(inbox.event_of(&dm, "3EB0BBBB").is_some() && inbox.is_dm(&dm));
        assert!(Wa::jid(list).is_err() && Wa::jid("status@broadcast").is_ok(), "nothing is sent to a list");
        assert_eq!(wa.room("location@broadcast", false, ""), None);

        let notice = |to: &[&str]| {
            let mut d = wa::message::MessageHistoryMetadata::default();
            d.history_receivers = to.iter().map(|j| j.to_string()).collect();
            let mut n = wa::message::MessageHistoryNotice::default();
            n.message_history_metadata = d.into();
            wa.history_notice(&n)["body"].as_str().unwrap().to_string()
        };
        inbox.db().execute("INSERT INTO wa_contact (slot, jid, name) VALUES (0, ?, 'Ana')", [ana]).unwrap();
        assert_eq!(notice(&[ana, "41790000002@s.whatsapp.net"]), "Shared the recent messages with Ana, +41790000002");
        // Someone known by neither a name nor a number is only counted.
        assert_eq!(notice(&[ana, "123456@lid"]), "Shared the recent messages with Ana and 1 more");
        assert_eq!(notice(&["123456@lid"]), "Shared the recent messages with new members");
        assert_eq!(notice(&[]), "Shared the recent messages with new members");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
