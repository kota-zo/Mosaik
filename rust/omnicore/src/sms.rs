//! SMS and MMS: the phone's own messages. Android reads them from its Telephony provider and
//! sends them with its SmsManager; the engine keeps them in the inbox like any network ("sms"),
//! so they sit in the same list, folders and search as the rest.
//!
//! By default Mosaik is not the phone's SMS app: the phone's own app still notifies and keeps
//! them, so the app doesn't notify SMS and reading one here doesn't mark it read there. Made the
//! phone's SMS app (an option), Mosaik receives, stores, notifies and marks them read itself.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::inbox::NewMessage;

type R<T> = Result<T, EngineError>;

pub const NET: &str = "sms";
/// The one "account": this phone.
pub const LOGIN: &str = "phone";
const ENABLED: &str = "sms.enabled";

/// Sends an SMS from the phone. `addresses_json`: the chat's numbers (JSON array). The app
/// answers with [`Engine::sms_sent`].
#[uniffi::export(with_foreign)]
pub trait SmsSender: Send + Sync {
    fn send(&self, event_id: String, addresses_json: String, text: String);
    /// The phone's conversation (its thread ID) was read here. Only Mosaik as the phone's SMS
    /// app writes it down; otherwise the phone's SMS app keeps its own "read".
    fn mark_read(&self, thread: String);
}

static SENDER: Mutex<Option<Arc<dyn SmsSender>>> = Mutex::new(None);

/// Whether this build runs where SMS exist (the Android app has registered its sender).
pub fn available() -> bool {
    SENDER.lock().unwrap().is_some()
}

/// The chat for one conversation of the phone ("t:" + its thread ID there).
fn portal(thread: &str) -> String {
    format!("t:{thread}")
}

/// A chat read here: told to the phone (see [`SmsSender::mark_read`]).
pub(crate) fn mark_read(portal: &str) {
    let Some(thread) = portal.strip_prefix("t:") else { return };
    if let Some(s) = SENDER.lock().unwrap().clone() {
        s.mark_read(thread.to_string());
    }
}

/// Hands a text to the phone; a group (MMS) can't be sent as SMS without writing to each
/// person apart, which isn't what a group message is.
pub(crate) fn dispatch(engine: &Engine, room: &str, event: &str, text: &str) {
    let addresses: Vec<String> = engine
        .inbox
        .setting(&format!("sms.addr.{room}"))
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let sender = SENDER.lock().unwrap().clone();
    match sender {
        _ if addresses.is_empty() => engine.inbox.sent(event, None, Some("This chat has no phone number.")),
        None => engine.inbox.sent(event, None, Some("SMS are not available on this device.")),
        Some(s) => s.send(event.to_string(), json!(addresses).to_string(), text.to_string()),
    }
}

#[uniffi::export]
impl Engine {
    /// The app's sender, set at start on a phone.
    pub fn sms_set_sender(&self, sender: Arc<dyn SmsSender>) {
        *SENDER.lock().unwrap() = Some(sender);
    }

    pub fn sms_enabled(&self) -> bool {
        self.inbox.setting(ENABLED).as_deref() == Some("1")
    }

    /// Turns SMS on (the app has the permissions and imports them next) or off (the chats leave
    /// the inbox; the phone keeps its SMS).
    pub fn sms_enable(&self, on: bool) {
        self.inbox.set_setting(ENABLED, if on { "1" } else { "0" });
        if !on {
            self.inbox.delete_account_rooms(NET, LOGIN, false);
        }
        self.inbox.emit("accounts", "", "", NET, None);
    }

    /// Adds messages read from the phone; known ones are skipped. `messages_json`:
    /// `[{id ("sms:12" / "mms:3"), thread, addresses: [number], names: {number: name}, from
    /// (sender's number, "" for ours), mine, ts (ms), body, read}]`. Returns how many were new.
    pub fn sms_import(&self, messages_json: String) -> R<u32> {
        let list: Vec<Value> = serde_json::from_str(&messages_json).map_err(|e| EngineError::msg(e.to_string()))?;
        if !self.sms_enabled() {
            return Ok(0);
        }
        let mut added = 0;
        for m in list {
            let (Some(id), Some(thread)) = (m["id"].as_str(), m["thread"].as_str()) else { continue };
            let addresses: Vec<String> = m["addresses"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            if addresses.is_empty() {
                continue;
            }
            let name_of = |n: &str| m["names"][n].as_str().filter(|s| !s.is_empty()).unwrap_or(n).to_string();
            // A message without the contacts' names keeps the chat's name as it is.
            let named = addresses.iter().any(|a| m["names"][a].as_str().is_some_and(|s| !s.is_empty()));
            let current: Option<String> = if named {
                None
            } else {
                self.inbox
                    .db()
                    .query_row("SELECT name FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, LOGIN, portal(thread)], |r| r.get(0))
                    .ok()
            };
            let name = current.unwrap_or_else(|| addresses.iter().map(|a| name_of(a)).collect::<Vec<_>>().join(", "));
            let (room, created) = self.inbox.room_for(NET, LOGIN, &portal(thread), addresses.len() == 1, &name);
            if room.is_empty() {
                // Not stored: the app keeps its place and hands these over again.
                return Err(EngineError::msg("This chat couldn't be saved."));
            }
            if created || self.inbox.setting(&format!("sms.addr.{room}")).is_none() {
                self.inbox.set_setting(&format!("sms.addr.{room}"), &json!(addresses).to_string());
            }
            let mine = m["mine"].as_bool().unwrap_or(false);
            let from = m["from"].as_str().unwrap_or("").to_string();
            let from = if mine { String::new() } else if from.is_empty() { addresses[0].clone() } else { from };
            if !mine {
                self.inbox.set_profile(&crate::inbox::Inbox::user_id(NET, &from), &name_of(&from), "");
            }
            let content = json!({ "msgtype": "m.text", "body": m["body"].as_str().unwrap_or("") });
            let new = self.inbox.add_message(NET, NewMessage {
                room: &room, remote_id: id, remote_sender: &from, mine,
                ts: m["ts"].as_i64().unwrap_or(0), content, status: if mine { "sent" } else { "" },
                // Unread on the phone: unread here too (the app doesn't notify SMS, the phone's
                // own SMS app does).
                live: !mine && !m["read"].as_bool().unwrap_or(true),
            });
            if new.is_some() {
                added += 1;
            }
        }
        Ok(added)
    }

    /// The chat of a phone conversation, made if new (a number written to from Mosaik, or an
    /// "sms:" link): `thread` is the phone's thread ID, `names_json` {number: name}.
    pub fn sms_open(&self, thread: String, addresses_json: String, names_json: String) -> R<String> {
        let addresses: Vec<String> = serde_json::from_str(&addresses_json).map_err(|e| EngineError::msg(e.to_string()))?;
        if addresses.is_empty() || thread.is_empty() {
            return Err(EngineError::msg("This chat has no phone number."));
        }
        let names: Value = serde_json::from_str(&names_json).unwrap_or(Value::Null);
        let name = addresses.iter().map(|a| names[a].as_str().filter(|s| !s.is_empty()).unwrap_or(a).to_string()).collect::<Vec<_>>().join(", ");
        let (room, created) = self.inbox.room_for(NET, LOGIN, &portal(&thread), addresses.len() == 1, &name);
        if room.is_empty() {
            return Err(EngineError::msg("This chat couldn't be saved."));
        }
        if created || self.inbox.setting(&format!("sms.addr.{room}")).is_none() {
            self.inbox.set_setting(&format!("sms.addr.{room}"), &json!(addresses).to_string());
        }
        for a in &addresses {
            let n = names[a].as_str().filter(|s| !s.is_empty()).unwrap_or(a);
            self.inbox.set_profile(&crate::inbox::Inbox::user_id(NET, a), n, "");
        }
        Ok(room)
    }

    /// The phone's answer to a send: its ID for the message ("sms:…"), or why it failed.
    pub fn sms_sent(&self, event_id: String, remote_id: String, error: String) {
        if error.is_empty() {
            self.inbox.sent(&event_id, Some(&remote_id), None);
        } else {
            self.inbox.sent(&event_id, None, Some(&error));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }
    struct Out(Mutex<Vec<(String, String, String)>>);
    impl SmsSender for Out {
        fn send(&self, event_id: String, addresses_json: String, text: String) {
            self.0.lock().unwrap().push((event_id, addresses_json, text));
        }
        fn mark_read(&self, _: String) {}
    }

    #[test]
    fn sms_import_and_send() {
        let dir = std::env::temp_dir().join(format!("omnicore-sms-{}-{}", std::process::id(), crate::inbox::now_ms()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Quiet)).unwrap();
        let msgs = json!([
            { "id": "sms:1", "thread": "7", "addresses": ["+41790000001"], "names": { "+41790000001": "Alice" }, "mine": false, "ts": 1000, "body": "Salut", "read": false },
            { "id": "sms:2", "thread": "7", "addresses": ["+41790000001"], "mine": true, "ts": 2000, "body": "Coucou" },
            { "id": "mms:3", "thread": "8", "addresses": ["+41790000001", "+41790000002"], "from": "+41790000002", "mine": false, "ts": 3000, "body": "Groupe" },
        ])
        .to_string();
        // Off: nothing comes in.
        assert_eq!(e.sms_import(msgs.clone()).unwrap(), 0);
        e.sms_enable(true);
        assert_eq!(e.sms_import(msgs.clone()).unwrap(), 3);
        assert_eq!(e.sms_import(msgs).unwrap(), 0, "known messages are skipped");
        let rooms: Value = serde_json::from_str(&e.list_rooms(String::new(), 0, false).unwrap()).unwrap();
        let alice = rooms.as_array().unwrap().iter().find(|r| r["name"] == "Alice").expect("Alice's chat");
        let group = rooms.as_array().unwrap().iter().find(|r| r["is_dm"] == false).expect("the group");

        let out = Arc::new(Out(Mutex::new(vec![])));
        e.sms_set_sender(out.clone());
        let ev = e.send_text(alice["id"].as_str().unwrap().into(), "Ça va ?".into(), String::new()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let sent = out.0.lock().unwrap().clone();
        assert_eq!(sent, vec![(ev.clone(), r#"["+41790000001"]"#.to_string(), "Ça va ?".to_string())]);
        e.sms_sent(ev, "sms:9".into(), String::new());
        // A group goes to the app with all its numbers (sent as one MMS there, or refused).
        let _ = e.send_text(group["id"].as_str().unwrap().into(), "x".into(), String::new()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(out.0.lock().unwrap()[1].1, r#"["+41790000001","+41790000002"]"#);

        // A new number: its chat is made, then found again.
        let r1 = e.sms_open("42".into(), r#"["+41790000009"]"#.into(), r#"{"+41790000009":"Zoé"}"#.into()).unwrap();
        assert_eq!(e.sms_open("42".into(), r#"["+41790000009"]"#.into(), "{}".into()).unwrap(), r1);

        e.sms_enable(false);
        let rooms: Value = serde_json::from_str(&e.list_rooms(String::new(), 0, false).unwrap()).unwrap();
        assert!(rooms.as_array().unwrap().iter().all(|r| r["network"] != NET));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
