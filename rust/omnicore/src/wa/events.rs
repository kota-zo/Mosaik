//! WhatsApp events, pinned messages and group invites, both ways.
//!
//! - Events: one received or sent keeps its secret (its `messageSecret`) and creator here; the
//!   answers people give ("going", "not going", "maybe": `encEventResponseMessage`, sealed with
//!   that secret) are opened and counted on the event's card. The user creates events and
//!   answers them as WhatsApp's app does (whatsapp-rust's events feature).
//! - Pins: "pin for everyone" for 24 hours, 7 days or 30 days, and its end; the chat keeps
//!   which messages are pinned, from the pins sent here and those seen in the chat.
//! - Group invites: an invite of a group the user may invite to, sent to a chat as WhatsApp's
//!   invite card (a `groupInviteMessage`, with the group's link code).

use rusqlite::params;
use serde_json::{Value, json};
use whatsapp_rust::prelude::{Jid, SendRequest, wa};

use super::{Incoming, NET, Wa, err};
use crate::engine::EngineError;
use crate::inbox::{Inbox, ME};

type R<T> = Result<T, EngineError>;

/// "going", "not_going", "maybe" (and back to WhatsApp's types).
/// A received pin's length for [`Wa::note_pin`]: none said is 0 (WhatsApp's 7 days), an
/// explicit 0 is "always" (-1).
pub(super) fn pin_secs(said: Option<u32>) -> i64 {
    match said {
        Some(0) => -1,
        Some(s) => s as i64,
        None => 0,
    }
}

pub(crate) fn answer_name(t: wa::message::event_response_message::EventResponseType) -> &'static str {
    use wa::message::event_response_message::EventResponseType as T;
    match t {
        T::GOING => "going",
        T::NOT_GOING => "not_going",
        T::MAYBE => "maybe",
        _ => "",
    }
}

fn answer_type(name: &str) -> Option<wa::message::event_response_message::EventResponseType> {
    use wa::message::event_response_message::EventResponseType as T;
    match name {
        "going" => Some(T::GOING),
        "not_going" => Some(T::NOT_GOING),
        "maybe" => Some(T::MAYBE),
        _ => None,
    }
}

/// Sets `who`'s answer on an event content (an empty answer takes it away); counts kept with it.
pub(crate) fn set_answer(content: &mut Value, who: &str, answer: &str, ts: i64) -> bool {
    let Some(ev) = content.get_mut("com.omnichat.event") else { return false };
    let answers = ev.as_object_mut().map(|o| o.entry("answers").or_insert_with(|| json!({}))).and_then(Value::as_object_mut);
    let Some(answers) = answers else { return false };
    // An older answer than the one kept is not the person's latest.
    let kept = answers.get(who).and_then(|a| a["ts"].as_i64());
    if kept.is_some_and(|t| t > ts) {
        return false;
    }
    // The same answer given again (or a withdrawal) still moves its time: a late older answer
    // must not win over it. A withdrawal stays as an empty answer with its time.
    let same = answers.get(who).and_then(|a| a["a"].as_str()).unwrap_or("") == answer;
    if same && kept.is_none_or(|t| t == ts) {
        return false;
    }
    answers.insert(who.to_string(), json!({ "a": answer, "ts": ts }));
    let count = |k: &str| answers.values().filter(|a| a["a"] == k).count();
    let counts = json!({ "going": count("going"), "not_going": count("not_going"), "maybe": count("maybe") });
    ev["counts"] = counts;
    ev["mine"] = ev["answers"].get(ME).and_then(|a| a["a"].as_str()).map(|s| json!(s)).unwrap_or(json!(""));
    true
}

impl Wa {
    fn events_table(&self) {
        let _ = self.inbox.db().execute_batch(
            "CREATE TABLE IF NOT EXISTS wa_event (remote_id TEXT NOT NULL, room_id TEXT NOT NULL, chat TEXT NOT NULL, creator TEXT NOT NULL,
                 from_me INTEGER NOT NULL, secret BLOB NOT NULL, PRIMARY KEY (room_id, remote_id));
             CREATE TABLE IF NOT EXISTS wa_pin (room_id TEXT NOT NULL, remote_id TEXT NOT NULL, until_ms INTEGER NOT NULL, ts INTEGER NOT NULL,
                 PRIMARY KEY (room_id, remote_id));",
        );
    }

    // ---- Events ----

    /// An event received or sent from another device: its secret and creator kept (the first
    /// one under an ID stays, as for polls).
    pub(super) fn event_in(&self, room: &str, m: &Incoming) {
        let secret = m.message.message_context_info.as_option().and_then(|c| c.message_secret.clone()).unwrap_or_default();
        if secret.len() != 32 {
            return;
        }
        self.events_table();
        let creator = if m.from_me { self.me().unwrap_or_default() } else { m.sender.to_string() };
        let _ = self.inbox.db().execute(
            "INSERT OR IGNORE INTO wa_event (remote_id, room_id, chat, creator, from_me, secret) VALUES (?,?,?,?,?,?)",
            params![m.id, room, m.chat, creator, m.from_me, secret],
        );
    }

    /// An answer to an event: opened with the event's secret, counted on its card.
    pub(super) async fn event_answer_in(&self, room: &str, responder: &str, from_me: bool, r: &wa::message::EncEventResponseMessage, ts: i64) {
        let Some(target) = r.event_creation_message_key.as_option().and_then(|k| k.id.clone()) else { return };
        self.events_table();
        let row: Option<(String, Vec<u8>)> = self
            .inbox
            .db()
            .query_row("SELECT creator, secret FROM wa_event WHERE room_id=? AND remote_id=?", params![room, target], |x| Ok((x.get(0)?, x.get(1)?)))
            .ok();
        let Some((creator, secret)) = row else {
            log::info!("whatsapp event answer: event {target} not here");
            return;
        };
        let (Some(payload), Some(iv)) = (r.enc_payload.as_deref(), r.enc_iv.as_deref()) else { return };
        let Ok(client) = self.client() else { return };
        // Sealed with the creator's and the responder's addresses in the form the chat used.
        let creators = Self::address_forms(&client, &creator).await;
        let responders = Self::address_forms(&client, responder).await;
        let mut opened = None;
        'found: for c in &creators {
            for v in &responders {
                if let Ok(resp) = wacore::event::decrypt_event_response_with_secret(payload, iv, &secret, &target, &c.to_string(), &v.to_string()) {
                    opened = Some(resp);
                    break 'found;
                }
            }
        }
        let Some(resp) = opened else {
            log::warn!("whatsapp event answer: can't open an answer to {target}");
            return;
        };
        let answer = resp.response.map(answer_name).unwrap_or_default();
        let who = if from_me { ME.to_string() } else { Inbox::user_id(NET, &super::identity::bare_jid(responder)) };
        let ts = resp.timestamp_ms.unwrap_or(ts);
        self.inbox.update_content(room, &target, |c| set_answer(c, &who, answer, ts));
    }

    /// Creates an event in a chat (times in ms; 0: none). Returns its message ID.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_event(&self, room: &str, chat: &str, name: &str, description: &str, start_ms: i64, end_ms: i64, place: &str, call: bool) -> R<String> {
        let client = self.client()?;
        let location = (!place.trim().is_empty()).then(|| {
            let mut l = wa::message::LocationMessage::default();
            l.name = Some(place.trim().to_string());
            l
        });
        let params = whatsapp_rust::EventCreationParams::builder()
            .name(name.trim().to_string())
            .maybe_description((!description.trim().is_empty()).then(|| description.trim().to_string()))
            .maybe_start_time((start_ms > 0).then_some(start_ms / 1000))
            .maybe_end_time((end_ms > 0).then_some(end_ms / 1000))
            .maybe_location(location)
            .is_scheduled_call(call)
            .build();
        let created = client.events().create(Self::jid(chat)?, params).await.map_err(err)?;
        let id = created.send_result().message_id.to_string();
        self.events_table();
        // It is sent: a failure here must not say otherwise (it would be sent again).
        if let Err(e) = self.inbox.db().execute(
            "INSERT OR REPLACE INTO wa_event (remote_id, room_id, chat, creator, from_me, secret) VALUES (?,?,?,?,1,?)",
            params![id, room, chat, created.creator().to_string(), created.secret().as_bytes().to_vec()],
        ) {
            log::warn!("whatsapp: keeping an event's secret failed: {e}");
        }
        Ok(id)
    }

    /// Answers an event ("going", "not_going", "maybe").
    pub async fn answer_event(&self, room: &str, chat: &str, event_remote: &str, answer: &str) -> R<()> {
        let kind = answer_type(answer).ok_or_else(|| err("unknown answer"))?;
        self.events_table();
        let (creator, secret): (String, Vec<u8>) = self
            .inbox
            .db()
            .query_row("SELECT creator, secret FROM wa_event WHERE room_id=? AND remote_id=?", params![room, event_remote], |x| Ok((x.get(0)?, x.get(1)?)))
            .map_err(|_| err("This event can't be answered from here."))?;
        let client = self.client()?;
        let creator_jid: Jid = creator.parse().map_err(|e| err(format!("{e:?}")))?;
        client.events().respond_raw(Self::jid(chat)?, event_remote, &creator_jid, &secret, kind, None).await.map_err(err)?;
        self.inbox.update_content(room, event_remote, |c| set_answer(c, ME, answer, crate::inbox::now_ms()));
        Ok(())
    }

    // ---- Pins ----

    /// Pins (`days` 1, 7 or 30) or unpins a message for everyone in the chat.
    pub async fn pin_message(&self, room: &str, chat: &str, remote: &str, sender: &str, mine: bool, pin: bool, days: u32) -> R<()> {
        use wa::message::pin_in_chat_message::Type;
        let client = self.client()?;
        let mut p = wa::message::PinInChatMessage::default();
        p.key = self.key(chat, remote, sender, mine).into();
        p.r#type = Some(if pin { Type::PIN_FOR_ALL } else { Type::UNPIN_FOR_ALL });
        p.sender_timestamp_ms = Some(crate::inbox::now_ms());
        let mut m = wa::Message::default();
        m.pin_in_chat_message = p.into();
        let secs = days.clamp(1, 30) * 86_400;
        if pin {
            m.message_context_info.get_or_insert_default().message_add_on_duration_in_secs = Some(secs);
        }
        client.send(SendRequest::new(&Self::jid(chat)?, m)).await.map_err(err)?;
        self.note_pin(room, remote, pin, crate::inbox::now_ms(), if pin { secs as i64 } else { 0 });
        Ok(())
    }

    /// A pin (or its end) seen or sent: the chat's pinned messages kept here.
    /// `secs`: see [`pin_secs`].
    pub(super) fn note_pin(&self, room: &str, remote: &str, pin: bool, ts: i64, secs: i64) {
        self.events_table();
        let db = self.inbox.db();
        if pin {
            // Without a length: WhatsApp's own default, 7 days. A length of 0 said explicitly
            // (`secs` < 0 here) is WhatsApp's "always": pinned until unpinned.
            let until = if secs < 0 { i64::MAX } else { ts + if secs > 0 { secs } else { 7 * 86_400 } * 1000 };
            Self::pin_state(&db, room, remote, until, ts);
        } else {
            // An unpin stays as an ended pin with its time, so an older pin seen later (a
            // history sync, a late delivery) can't bring the message back.
            Self::pin_state(&db, room, remote, 0, ts);
        }
    }

    /// Keeps a message's pin state unless a newer one (pin or unpin) is already kept.
    fn pin_state(db: &rusqlite::Connection, room: &str, remote: &str, until: i64, ts: i64) {
        let _ = db.execute(
            "INSERT INTO wa_pin (room_id, remote_id, until_ms, ts) VALUES (?1,?2,?3,?4)
             ON CONFLICT (room_id, remote_id) DO UPDATE SET until_ms=excluded.until_ms, ts=excluded.ts WHERE excluded.ts >= wa_pin.ts",
            params![room, remote, until, ts],
        );
    }

    /// The chat's pinned messages (their WhatsApp IDs), newest pin first, ended ones left out.
    pub fn pinned(&self, room: &str) -> Vec<String> {
        self.events_table();
        let db = self.inbox.db();
        let Ok(mut q) = db.prepare("SELECT remote_id FROM wa_pin WHERE room_id=? AND until_ms>? ORDER BY ts DESC") else { return vec![] };
        q.query_map(params![room, crate::inbox::now_ms()], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    // ---- Group invites ----

    /// Sends `to_chat` an invite card to the group `group` (its link code, valid 3 days).
    pub async fn send_group_invite(&self, to_chat: &str, group: &str, group_name: &str) -> R<String> {
        let client = self.client()?;
        let gjid = Self::jid(group)?;
        let link = client.groups().get_invite_link(&gjid, false).await.map_err(err)?;
        let code = link.rsplit('/').next().unwrap_or(&link).to_string();
        if code.is_empty() {
            return Err(err("This group has no invite link."));
        }
        let mut g = wa::message::GroupInviteMessage::default();
        g.group_jid = Some(group.to_string());
        g.invite_code = Some(code);
        g.invite_expiration = Some(crate::inbox::now_ms() / 1000 + 3 * 86_400);
        g.group_name = Some(group_name.to_string());
        let mut m = wa::Message::default();
        m.group_invite_message = g.into();
        let sent = client.send(SendRequest::new(&Self::jid(to_chat)?, m)).await.map_err(err)?;
        Ok(sent.message_id.to_string())
    }

    // ---- Business answers ----

    /// Answers a business message with one of the answers it offers (answers.rs).
    pub async fn answer_business(&self, chat: &str, target: &str, target_sender: &str, answer: &Value) -> R<String> {
        let client = self.client()?;
        let m = super::answers::response(answer, chat, target, target_sender).ok_or_else(|| err("This answer can't be sent."))?;
        let sent = client.send(SendRequest::new(&Self::jid(chat)?, m)).await.map_err(err)?;
        Ok(sent.message_id.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pin's length: 24 hours, 7 days, 30 days, none said (7 days), or "always" (explicit 0).
    #[test]
    fn pins_last_as_long_as_said() {
        let dir = std::env::temp_dir().join(format!("omni-wa-pins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(&dir, std::sync::Arc::new(Quiet)).unwrap());
        let wa = Wa::new(inbox, dir.clone(), 0);
        let old = crate::inbox::now_ms() - 10 * 86_400_000;
        wa.note_pin("!r", "DEFAULT", true, old, 0);
        wa.note_pin("!r", "MONTH", true, old, 30 * 86_400);
        wa.note_pin("!r", "ALWAYS", true, old - 1000, pin_secs(Some(0)));
        assert_eq!(wa.pinned("!r"), vec!["MONTH".to_string(), "ALWAYS".to_string()]);
        assert_eq!((pin_secs(None), pin_secs(Some(86_400))), (0, 86_400));
        wa.note_pin("!r", "ALWAYS", false, old, 0);
        assert_eq!(wa.pinned("!r"), vec!["MONTH".to_string()]);
        // Pinned at 100, unpinned at 300, the pin of 200 seen late: stays unpinned.
        let t = crate::inbox::now_ms() - 1000;
        wa.note_pin("!r", "LATE", true, t + 100, 0);
        wa.note_pin("!r", "LATE", false, t + 300, 0);
        wa.note_pin("!r", "LATE", true, t + 200, 0);
        assert_eq!(wa.pinned("!r"), vec!["MONTH".to_string()]);
        // A newer pin after the unpin counts again.
        wa.note_pin("!r", "LATE", true, t + 400, 0);
        assert_eq!(wa.pinned("!r"), vec!["LATE".to_string(), "MONTH".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn answers_are_counted_on_the_card() {
        let mut c = json!({ "msgtype": "m.text", "com.omnichat.event": { "name": "Party" } });
        assert!(set_answer(&mut c, "@wa_1", "going", 10));
        assert!(set_answer(&mut c, ME, "maybe", 11));
        assert!(set_answer(&mut c, "@wa_2", "going", 12));
        assert_eq!(c["com.omnichat.event"]["counts"], json!({ "going": 2, "not_going": 0, "maybe": 1 }));
        assert_eq!(c["com.omnichat.event"]["mine"], "maybe");
        // An older answer of the same person changes nothing; a newer one replaces it.
        assert!(!set_answer(&mut c, "@wa_1", "not_going", 5));
        assert!(set_answer(&mut c, "@wa_1", "not_going", 20));
        assert_eq!(c["com.omnichat.event"]["counts"], json!({ "going": 1, "not_going": 1, "maybe": 1 }));
        // "Going" at 100, again at 300, "maybe" of 200 arriving late: still "going".
        let mut c = json!({ "com.omnichat.event": { "name": "Party" } });
        assert!(set_answer(&mut c, "@wa_3", "going", 100));
        assert!(set_answer(&mut c, "@wa_3", "going", 300));
        assert!(!set_answer(&mut c, "@wa_3", "maybe", 200));
        assert_eq!(c["com.omnichat.event"]["counts"]["going"], 1);
        // A withdrawal at 400 keeps its time: a late "going" of 350 doesn't come back.
        assert!(set_answer(&mut c, "@wa_3", "", 400));
        assert!(!set_answer(&mut c, "@wa_3", "going", 350));
        assert_eq!(c["com.omnichat.event"]["counts"], json!({ "going": 0, "not_going": 0, "maybe": 0 }));
        // Withdrawing an answer never given: nothing.
        assert!(!set_answer(&mut c, "@wa_4", "", 10));
        // Not an event: nothing.
        assert!(!set_answer(&mut json!({ "body": "x" }), "@wa_1", "going", 1));
    }
}
