//! Older messages of a chat, asked of the phone ("history sync on demand", as WhatsApp Web
//! does): a peer request anchored on the oldest message here, answered later by a history
//! sync of type ON_DEMAND holding the messages before it.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;
use whatsapp_rust::prelude::wa;

use super::{Wa, err};
use crate::engine::EngineError;
use crate::older::{Gate, oldest_here};

/// Messages asked for at once (what WhatsApp Web asks for).
const PAGE: i32 = 50;

static GATE: LazyLock<Gate> = LazyLock::new(|| Gate::new(Duration::from_secs(5)));

/// Requests waiting for the phone's answer: request ID → (room, wake-up).
static WAITING: LazyLock<Mutex<HashMap<String, (String, oneshot::Sender<()>)>>> = LazyLock::new(Default::default);

fn waiting() -> std::sync::MutexGuard<'static, HashMap<String, (String, oneshot::Sender<()>)>> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

fn key(room: &str) -> String {
    format!("wa.older.{room}")
}

/// A message the phone looks for, to send the ones before it.
#[derive(Debug, PartialEq)]
struct Anchor {
    id: String,
    me: bool,
    ts: i64,
}

impl Anchor {
    fn parse(s: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(s).ok()?;
        Some(Self { id: v["id"].as_str()?.to_string(), me: v["me"].as_bool().unwrap_or(false), ts: v["ts"].as_i64()? })
    }

    fn save(&self) -> String {
        json!({ "id": self.id, "me": self.me, "ts": self.ts }).to_string()
    }

    /// The older of two.
    fn oldest(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(a), Some(b)) => Some(if b.ts < a.ts { b } else { a }),
            (a, b) => a.or(b),
        }
    }
}

/// The oldest message of an answer (even one not shown here): the next page starts there.
fn oldest_in(conversations: &[wa::Conversation]) -> Option<Anchor> {
    let all = conversations.iter().flat_map(|c| c.messages.iter()).filter_map(|hm| {
        let wmi = hm.message.as_option()?;
        let k = wmi.key.as_option()?;
        let id = k.id.clone().filter(|id| !id.is_empty())?;
        Some(Anchor { id, me: k.from_me.unwrap_or(false), ts: wmi.message_timestamp.unwrap_or(0) as i64 * 1000 })
    });
    all.fold(None, |a, b| Anchor::oldest(a, Some(b)))
}

impl Wa {
    /// The chat was scrolled up past its oldest message here: the phone is asked for the
    /// messages before it (one request at a time per chat, a few seconds apart).
    pub(crate) fn want_older(&self, room: &str) {
        if self.inbox.setting(&key(room)).is_some_and(|c| c.is_empty()) {
            return;
        }
        let (me, room2) = (self.clone(), room.to_string());
        GATE.run(room, async move {
            if let Err(e) = me.ask_older(&room2).await {
                log::warn!("whatsapp older messages: {e}");
            }
        });
    }

    async fn ask_older(&self, room: &str) -> Result<(), EngineError> {
        let (_, _, chat) = self.inbox.portal(room).ok_or_else(|| err("unknown chat"))?;
        // Statuses have no history on the phone to ask for; a channel's is on the server.
        if chat.ends_with("@broadcast") {
            return Ok(());
        }
        if chat.ends_with("@newsletter") {
            return self.channel_older(room, &chat).await;
        }
        let saved = self.inbox.setting(&key(room)).and_then(|s| Anchor::parse(&s));
        let here = oldest_here(&self.inbox, room).map(|(id, me, ts)| Anchor { id, me, ts });
        let Some(a) = Anchor::oldest(saved, here) else { return Ok(()) };
        let client = self.client()?;
        let jid = Self::jid(&chat)?;
        // Known before sending: the answer can come before the send returns.
        let id = client.generate_message_id();
        let (tx, rx) = oneshot::channel();
        waiting().insert(id.as_str().to_string(), (room.to_string(), tx));
        if let Err(e) = client.fetch_message_history_with_id(&jid, &a.id, a.me, a.ts, PAGE, &id).await {
            waiting().remove(id.as_str());
            return Err(err(e));
        }
        // The phone may be off: without an answer the chat can ask again (after the gap).
        if tokio::time::timeout(Duration::from_secs(30), rx).await.is_err() {
            log::info!("whatsapp older messages: no answer from the phone");
        }
        waiting().remove(id.as_str());
        Ok(())
    }

    /// A history sync came: when it answers one of these requests, where the next page starts
    /// is kept ("" when the phone had nothing older).
    pub(super) fn older_answer(&self, session: Option<&str>, on_demand: bool, conversations: &[wa::Conversation]) {
        let Some((room, tx)) = session.and_then(|s| waiting().remove(s)) else { return };
        if on_demand {
            self.inbox.set_setting(&key(&room), &oldest_in(conversations).map(|a| a.save()).unwrap_or_default());
        }
        let _ = tx.send(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use crate::inbox::{ChangeListener, Inbox};

    struct Sink(Mutex<Vec<String>>);
    impl ChangeListener for Sink {
        fn on_change(&self, change_json: String) {
            self.0.lock().unwrap().push(change_json);
        }
    }

    fn msg(chat: &str, id: &str, from_me: bool, secs: u64, text: &str) -> wa::HistorySyncMsg {
        let mut k = wa::MessageKey::default();
        k.remote_jid = Some(chat.into());
        k.from_me = Some(from_me);
        k.id = Some(id.into());
        let mut m = wa::Message::default();
        if !text.is_empty() {
            m.conversation = Some(text.into());
        }
        let mut wmi = wa::WebMessageInfo::default();
        wmi.key = k.into();
        wmi.message = m.into();
        wmi.message_timestamp = Some(secs);
        let mut hm = wa::HistorySyncMsg::default();
        hm.message = wmi.into();
        hm
    }

    #[test]
    fn anchors() {
        let a = Anchor { id: "3EB0AAAA".into(), me: true, ts: 2_000 };
        assert_eq!(Anchor::parse(&a.save()), Some(Anchor { id: "3EB0AAAA".into(), me: true, ts: 2_000 }));
        assert_eq!(Anchor::parse(""), None);
        let b = Anchor { id: "3EB0BBBB".into(), me: false, ts: 1_000 };
        assert_eq!(Anchor::oldest(Some(a), Some(b)).map(|x| x.id), Some("3EB0BBBB".into()));
        assert_eq!(Anchor::oldest(None, None), None);
    }

    /// An ON_DEMAND answer (newest first, as the phone sends it): messages added without
    /// notifications, the chat's unread count and archive left alone, the cursor at the
    /// oldest message of the answer.
    #[test]
    fn on_demand_answer_is_stored_quietly() {
        let dir = std::env::temp_dir().join(format!("omni-wa-older-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let inbox = Arc::new(Inbox::open(&dir, sink.clone()).unwrap());
        inbox.set_setting("wa.me", "33600000000@s.whatsapp.net");
        let wa = Wa::new(inbox.clone(), dir.clone(), 0);
        let chat = "41790000001@s.whatsapp.net";
        let (room, _) = inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", chat, true, "Pseudo");
        // Newer messages here, three of them unread.
        let _ = inbox.db().execute("UPDATE room SET unread=3, last_ts=1800000000000 WHERE room_id=?", [&room]);
        let mut c = wa::Conversation::default();
        c.id = chat.into();
        c.unread_count = Some(9);
        c.archived = Some(true);
        c.messages = vec![msg(chat, "3EB0CCCC", true, 1_700_000_300, "réponse"), msg(chat, "3EB0BBBB", false, 1_700_000_200, "salut"), msg(chat, "3EB0AAAA", false, 1_700_000_100, "")];
        let (tx, _rx) = oneshot::channel();
        waiting().insert("REQ1".into(), (room.clone(), tx));
        sink.0.lock().unwrap().clear();
        wa.history_conversation(&c, true);
        wa.older_answer(Some("REQ1"), true, std::slice::from_ref(&c));
        assert!(!sink.0.lock().unwrap().iter().any(|e| e.contains("\"notify\"")), "no notification for old messages");
        let (unread, tags): (i64, String) = inbox.db().query_row("SELECT unread, tags FROM room WHERE room_id=?", [&room], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((unread, tags.as_str()), (3, "[]"));
        assert_eq!(crate::older::count(&inbox, &room), 2);
        assert_eq!(oldest_here(&inbox, &room), Some(("3EB0BBBB".into(), false, 1_700_000_200_000)));
        // The next request starts before the oldest message of the answer, even one not shown.
        assert_eq!(inbox.setting(&key(&room)).and_then(|s| Anchor::parse(&s)), Some(Anchor { id: "3EB0AAAA".into(), me: false, ts: 1_700_000_100_000 }));
        // An answer with nothing older: the start of the chat.
        let (tx, _rx) = oneshot::channel();
        waiting().insert("REQ2".into(), (room.clone(), tx));
        wa.older_answer(Some("REQ2"), true, &[]);
        assert_eq!(inbox.setting(&key(&room)).as_deref(), Some(""));
        // A history sync no request waits for changes nothing.
        wa.older_answer(Some("OTHER"), true, &[]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
