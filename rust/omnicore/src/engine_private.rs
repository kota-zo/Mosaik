// The private space's API (Extra Privacy): see private_space.rs. Everything here but the
// knock answers only while a session is open; opening one needs the plan and the way in the
// user chose. Without the plan the private chats stay where they are, hidden.

use rusqlite::params;
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::private_space::{IDLE_CHOICES, conf, same, set_conf, valid_gesture};

type R<T> = Result<T, EngineError>;

fn closed() -> EngineError {
    EngineError::msg("private space closed")
}

impl Engine {
    /// Refuses what concerns a private chat while no session is open: as if the chat didn't exist.
    pub(crate) fn private_guard(&self, room: &str) -> R<()> {
        if self.inbox.private.hidden(room) { Err(EngineError::msg("no such chat")) } else { Ok(()) }
    }

    /// Whether a call's arguments name a private chat: the chat itself, one of its messages, or a
    /// photo, video or voice note of it. For a caller that never opens the space (mosaik-mcp):
    /// the answer is the same while a session is open. JSON kept in a string is looked into.
    pub fn names_private(&self, args: &Value) -> bool {
        self.inbox.private.any() && self.names_private_in("", args)
    }

    fn names_private_in(&self, key: &str, v: &Value) -> bool {
        match v {
            Value::Object(o) => o.iter().any(|(k, x)| self.names_private_in(k, x)),
            Value::Array(a) => a.iter().any(|x| self.names_private_in(key, x)),
            Value::String(s) => {
                // As the engine reads an ID: exactly. Longer ones aren't IDs.
                if s.is_empty() {
                    return false;
                }
                if self.inbox.private.has(s) || (s.len() < 512 && self.inbox.private.has(&self.event_room(s.clone()))) {
                    return true;
                }
                if key == "uri" && self.inbox.private_media(s) {
                    return true;
                }
                s.starts_with(['[', '{']) && serde_json::from_str::<Value>(s).is_ok_and(|j| self.names_private_in(key, &j))
            }
            _ => false,
        }
    }

    /// Takes what concerns a private chat out of an answer, whatever the session (see
    /// `names_private`): the entries of a list, an object, or the chat's ID given alone.
    pub fn leave_private_out(&self, v: &mut Value) {
        if self.inbox.private.any() {
            self.leave_private_out_of(v);
        }
    }

    fn leave_private_out_of(&self, v: &mut Value) {
        let private = |x: &Value| {
            let one = |s: &Value| s.as_str().is_some_and(|s| self.inbox.private.has(s));
            one(x) || ["room_id", "chat_id", "id"].iter().any(|k| one(&x[*k]))
        };
        if private(v) {
            *v = Value::Null;
            return;
        }
        match v {
            Value::Object(o) => {
                o.retain(|k, x| !self.inbox.private.has(k) && !private(x));
                o.values_mut().for_each(|x| self.leave_private_out_of(x));
            }
            Value::Array(a) => {
                a.retain(|x| !private(x));
                a.iter_mut().for_each(|x| self.leave_private_out_of(x));
            }
            _ => {}
        }
    }

    fn private_session(&self) -> R<()> {
        if self.inbox.private.open_now() { Ok(()) } else { Err(closed()) }
    }

    pub(crate) fn hidden_account(&self, network: &str, login: &str) -> bool {
        self.inbox.private.account_hidden(network, login)
    }

    pub(crate) fn route_login(&self, network: &str, private: bool) -> R<()> {
        if private {
            self.private_session()?;
            self.paid_allowed("private")?;
        } else if !self.hidden_account(network, "") {
            return Ok(());
        }
        let current = self.network_list(!private)?;
        let existing: Vec<String> = current.as_array().into_iter().flatten().filter(|n| n["id"] == network)
            .flat_map(|n| n["logins"].as_array().into_iter().flatten())
            .filter_map(|a| a["id"].as_str().map(str::to_owned)).collect();
        let db = self.inbox.db();
        crate::private_space::route_login(&db, network, &existing, private)?;
        self.inbox.private.load_accounts(&db)?;
        Ok(())
    }

    fn gesture(&self) -> Option<String> {
        conf(&self.inbox.db(), "gesture")
    }
}

#[uniffi::export]
impl Engine {
    /// Sets the private space up with its way in (see `private_space::valid_gesture`). Extra
    /// Privacy. Once set up, a new set-up changes nothing (and says nothing about it): the way
    /// in changes from inside the space only.
    pub fn private_setup(&self, gesture: String) -> R<()> {
        self.paid_allowed("private")?;
        if !valid_gesture(&gesture) {
            return Err(EngineError::msg("unknown way in"));
        }
        if self.gesture().is_none() {
            set_conf(&self.inbox.db(), "gesture", &gesture)?;
        }
        Ok(())
    }

    /// Whether this is the way in (the app then asks for the phone's authentication).
    pub fn private_knock(&self, gesture: String) -> bool {
        self.gesture().is_some_and(|g| same(&g, &gesture))
    }

    /// Opens a session, after the way in and the phone's authentication. Extra Privacy.
    pub fn private_open(&self, gesture: String) -> R<()> {
        if !self.private_knock(gesture) {
            return Err(closed());
        }
        self.paid_allowed("private")?;
        self.inbox.private.start();
        Ok(())
    }

    /// The user is still in the space: the session goes on. False once it has ended.
    pub fn private_touch(&self) -> bool {
        self.inbox.private.touch()
    }

    /// Ends the session (the app left the screen, the user closed the space).
    pub fn private_close(&self) {
        self.inbox.private.end();
    }

    /// The private chats, as `list_rooms` gives chats. Open session only.
    pub fn private_rooms(&self) -> R<String> {
        self.private_session()?;
        self.rooms_json_in("", i64::MAX, None, "", true)
    }

    /// Moves a chat into the private space or back to the inbox. Open session only.
    pub fn private_move(&self, room_id: String, private: bool) -> R<()> {
        self.private_session()?;
        self.paid_allowed("private")?;
        if !private && self.inbox.portal(&room_id).is_some_and(|(n, id, _)| self.hidden_account(&n, &id)) {
            return Err(closed());
        }
        {
            let db = self.inbox.db();
            if private {
                db.execute("INSERT OR IGNORE INTO private_room (room_id, ts) VALUES (?1, ?2)", params![room_id, crate::inbox::now_ms()])?;
            } else {
                db.execute("DELETE FROM private_room WHERE room_id=?", [&room_id])?;
            }
        }
        if private {
            // The inbox and the computer forget it: told as a deleted chat, before the flag hides
            // its changes.
            self.inbox.emit("room_deleted", &room_id, "", "", None);
            self.inbox.private.set_room(&room_id, true);
        } else {
            self.inbox.private.set_room(&room_id, false);
            self.inbox.emit("room", &room_id, "", "", None);
        }
        Ok(())
    }

    /// The space's settings: `{gesture, notify: "none"|"neutral", idle_secs, idle_choices}`.
    /// Open session only.
    pub fn private_settings(&self) -> R<String> {
        self.private_session()?;
        Ok(json!({
            "gesture": self.gesture().unwrap_or_default(),
            "networks": self.network_list(true)?,
            "notify": self.inbox.private.notify(),
            "idle_secs": self.inbox.private.idle_secs(),
            "idle_choices": IDLE_CHOICES,
        })
        .to_string())
    }

    /// Changes some of the space's settings (`{gesture?, notify?, idle_secs?}`). Open session only.
    pub fn set_private_settings(&self, settings_json: String) -> R<()> {
        self.private_session()?;
        let v: Value = serde_json::from_str(&settings_json).map_err(|e| EngineError::msg(e.to_string()))?;
        // All checked first, then written together: a refused value changes nothing.
        let gesture = v["gesture"].as_str();
        if gesture.is_some_and(|g| !valid_gesture(g)) {
            return Err(EngineError::msg("unknown way in"));
        }
        let notify = v["notify"].as_str().map(|n| if n == "neutral" { "neutral" } else { "none" });
        let idle = v["idle_secs"].as_u64();
        if idle.is_some_and(|s| !IDLE_CHOICES.contains(&s)) {
            return Err(EngineError::msg("unknown delay"));
        }
        {
            let mut db = self.inbox.db();
            let tx = db.transaction()?;
            if let Some(g) = gesture {
                set_conf(&tx, "gesture", g)?;
            }
            if let Some(n) = notify {
                set_conf(&tx, "notify", n)?;
            }
            if let Some(s) = idle {
                set_conf(&tx, "idle", &s.to_string())?;
            }
            tx.commit()?;
        }
        if let Some(n) = notify {
            self.inbox.private.set_notify(n);
        }
        if let Some(s) = idle {
            self.inbox.private.set_idle(s);
        }
        Ok(())
    }

    /// Removes the private space: its chats go back to the inbox, its way in and settings go.
    /// Open session only (the plan isn't needed to leave).
    pub fn private_remove(&self) -> R<()> {
        self.private_session()?;
        let rooms = self.inbox.private.rooms();
        {
            let db = self.inbox.db();
            let tx = db.unchecked_transaction()?;
            tx.execute_batch("DELETE FROM private_room; DELETE FROM private_conf; DELETE FROM private_account;")?;
            tx.commit()?;
            self.inbox.private.load(&db)?;
        }
        self.inbox.private.end();
        for r in rooms {
            self.inbox.emit("room", &r, "", "", None);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::engine::Engine;
    use crate::inbox::{ChangeListener, NewMessage};
    use crate::premium::with_tier;
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Collect(Mutex<Vec<String>>);
    impl ChangeListener for Collect {
        fn on_change(&self, c: String) {
            self.0.lock().unwrap().push(c);
        }
    }

    fn engine() -> (Arc<Engine>, Arc<Collect>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("omnicore-private-{}", crate::engine::session_id()));
        let sink = Arc::new(Collect::default());
        let e = Engine::open(dir.to_string_lossy().into(), sink.clone()).unwrap();
        (e, sink, dir)
    }

    fn msg<'a>(room: &'a str, id: &'a str, text: &str) -> NewMessage<'a> {
        NewMessage { room, remote_id: id, remote_sender: "33611111111@s.whatsapp.net", mine: false, ts: crate::inbox::now_ms(), content: json!({ "msgtype": "m.text", "body": text }), status: "", live: true }
    }

    fn ids(list: &str) -> Vec<String> {
        serde_json::from_str::<Vec<Value>>(list).unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn every_android_entry_opens_only_with_the_selected_gesture() {
        let (e, _, dir) = engine();
        with_tier("privacy", || {
            e.private_setup("title".into()).unwrap();
            let mut current = "title";
            for next in ["about", "row:notifications", "row:privacy", "row:chats", "row:messages",
                         "row:storage", "row:devices", "row:help", "row:labs",
                         "version:5", "version:6", "version:7", "version:8", "version:9", "title"] {
                assert!(e.private_knock(current.into()));
                e.private_open(current.into()).unwrap();
                e.set_private_settings(json!({"gesture": next}).to_string()).unwrap();
                e.private_close();
                assert!(!e.private_knock(current.into()));
                assert!(e.private_open(current.into()).is_err());
                current = next;
            }
        });
        drop(e);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unreadable_account_rules_do_not_clear_privacy() {
        let (e, _, dir) = engine();
        {
            let db = e.inbox.db();
            crate::private_space::route_login(&db, "discord", &[], true).unwrap();
            e.inbox.private.load(&db).unwrap();
            db.execute_batch("DROP TABLE private_account").unwrap();
            assert!(e.inbox.private.load(&db).is_err());
            assert!(e.hidden_account("discord", "hidden"));
        }
        drop(e);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn private_login_hides_the_first_sync_and_future_chats() {
        let (e, _, dir) = engine();
        assert!(e.route_login("discord", true).is_err());
        with_tier("privacy", || {
            e.private_setup("version:7".into()).unwrap();
            e.private_open("version:7".into()).unwrap();
            crate::private_space::route_login(&e.inbox.db(), "discord", &["public".into()], true).unwrap();
            e.inbox.private.load_accounts(&e.inbox.db()).unwrap();
            assert!(e.hidden_account("discord", "hidden"));
            assert!(!e.hidden_account("discord", "public"));
            assert!(!e.hidden_account("telegram", "hidden"));
            let (room, _) = e.inbox.room_for("discord", "hidden", "one", true, "One");
            e.inbox.add_message("discord", msg(&room, "a", "private"));
            assert_eq!(ids(&e.private_rooms().unwrap()), [room.clone()]);
            assert!(e.private_move(room.clone(), false).is_err());
            let (channel, _) = e.inbox.room_for("discord", "hidden", "server-chat", false, "Channel");
            e.inbox.db().execute("UPDATE room SET server='Community' WHERE room_id=?1", [&channel]).unwrap();
            assert!(ids(&e.private_rooms().unwrap()).contains(&channel));
            e.private_close();
            e.inbox.private.load(&e.inbox.db()).unwrap();
            assert!(e.inbox.private.hidden(&room));
            assert!(ids(&e.list_rooms("discord".into(), 10, false).unwrap()).is_empty());
            assert!(!e.inbox.private.has(&e.inbox.room_for("discord", "public", "two", true, "Two").0));
            e.route_login("discord", false).unwrap();
            assert!(e.hidden_account("discord", "hidden"));
            assert!(!e.hidden_account("discord", "next"));
            assert!(e.inbox.private.has(&e.inbox.room_for("discord", "hidden", "three", true, "Three").0));
            assert!(!e.inbox.private.has(&e.inbox.room_for("discord", "next", "four", true, "Four").0));
            assert!(e.inbox.private.has(&e.inbox.room_for("discord", "hidden", "five", true, "Five").0));
        });
        drop(e);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn private_chats_stay_out_of_everything_else() {
        let (e, sink, dir) = engine();
        let (secret, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33611111111@s.whatsapp.net", true, "Secret");
        let (open, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Open");
        e.inbox.add_message("whatsapp", msg(&secret, "s1", "rendezvous caché"));
        e.inbox.add_message("whatsapp", msg(&open, "o1", "rendezvous public"));
        with_tier("privacy", || {
            // Set up, then a wrong way in and a right one.
            assert!(e.private_setup("nope".into()).is_err());
            e.private_setup("row:about".into()).unwrap();
            // A second set-up changes nothing.
            e.private_setup("title".into()).unwrap();
            assert!(!e.private_knock("title".into()));
            assert!(e.private_knock("row:about".into()));
            assert!(e.private_open("title".into()).is_err());
            assert!(e.private_rooms().is_err());
            e.private_open("row:about".into()).unwrap();
            e.private_move(secret.clone(), true).unwrap();
            assert_eq!(ids(&e.private_rooms().unwrap()), vec![secret.clone()]);
            e.private_close();
        });
        // Closed: nowhere outside, nothing readable.
        let all = ids(&e.list_rooms(String::new(), 0, false).unwrap());
        assert!(all.contains(&open) && !all.contains(&secret));
        assert_eq!(e.get_room(secret.clone()).unwrap(), "{}");
        assert!(e.timeline(secret.clone(), 0, 20).is_err());
        assert!(e.room_info(secret.clone()).is_err());
        assert!(e.export_chat(secret.clone()).is_err());
        let found = e.search("rendezvous".into(), 50).unwrap();
        assert!(found.contains(&open) && !found.contains(&secret), "{found}");
        let found = e.search_messages("rendezvous".into(), String::new(), 0, 50).unwrap();
        assert!(found.contains(&open) && !found.contains(&secret), "{found}");
        assert!(e.search_messages("rendezvous".into(), secret.clone(), 0, 50).is_err());
        assert!(e.search("Secret".into(), 50).unwrap() == "[]");
        // A new message: no change names the chat; by default not even a neutral one.
        sink.0.lock().unwrap().clear();
        e.inbox.add_message("whatsapp", msg(&secret, "s2", "encore"));
        assert!(sink.0.lock().unwrap().iter().all(|c| !c.contains(&secret)), "{:?}", sink.0.lock().unwrap());
        assert!(!sink.0.lock().unwrap().iter().any(|c| c.contains("private_notify")));
        // Neutral notifications, set inside the space.
        with_tier("privacy", || {
            e.private_open("row:about".into()).unwrap();
            e.set_private_settings(r#"{"notify":"neutral","idle_secs":30}"#.into()).unwrap();
            assert!(e.set_private_settings(r#"{"idle_secs":7}"#.into()).is_err());
            // Open: the space's own screens hear its changes, marked private.
            sink.0.lock().unwrap().clear();
            e.inbox.add_message("whatsapp", msg(&secret, "s3", "dans l'espace"));
            assert!(sink.0.lock().unwrap().iter().filter(|c| c.contains(&secret)).all(|c| c.contains("\"private\":true")));
            assert!(e.timeline(secret.clone(), 0, 20).is_ok());
            e.private_close();
        });
        sink.0.lock().unwrap().clear();
        e.inbox.add_message("whatsapp", msg(&secret, "s4", "dehors"));
        let got = sink.0.lock().unwrap().clone();
        assert!(got.iter().all(|c| !c.contains(&secret) && !c.contains("dehors")));
        assert!(got.iter().any(|c| c == r#"{"kind":"private_notify"}"#), "{got:?}");
        // The plan ended: the chats stay hidden and the space doesn't open.
        with_tier("", || {
            assert!(e.private_open("row:about".into()).is_err());
            assert!(!ids(&e.list_rooms(String::new(), 0, false).unwrap()).contains(&secret));
        });
        // Statistics leave it out.
        with_tier("premium", || {
            let stats = e.activity_stats(30, "{\"groups\":true}".into()).unwrap();
            assert!(!stats.contains(&secret), "{stats}");
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_caller_that_never_opens_the_space_reaches_nothing_of_it() {
        let (e, _, dir) = engine();
        let (secret, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33611111111@s.whatsapp.net", true, "Secret");
        let (open, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Open");
        let photo = json!({ "msgtype": "m.image", "body": "photo.jpg", "url": "mxc://omni.local/hidden" });
        e.inbox.add_message("whatsapp", NewMessage { content: photo, ..msg(&secret, "s1", "") });
        e.inbox.add_message("whatsapp", msg(&open, "o1", "public"));
        let event = |room: &str| e.inbox.db().query_row("SELECT event_id FROM event WHERE room_id=?", [room], |r| r.get::<_, String>(0)).unwrap();
        let (hidden, shown) = (event(&secret), event(&open));
        // No private space: nothing is held back.
        assert!(!e.names_private(&json!({ "room_id": secret })));
        with_tier("privacy", || {
            e.private_setup("title".into()).unwrap();
            e.private_open("title".into()).unwrap();
            e.private_move(secret.clone(), true).unwrap();
            // The session is open here: held back all the same.
            for a in [
                json!({ "room_id": secret }),
                json!({ "event_id": hidden }),
                json!({ "event_id": hidden, "to_room_id": open }),
                json!({ "args": { "poll_event_id": hidden } }),
                json!({ "chat_ids": [open, secret] }),
                json!({ "event_ids_json": json!([shown, hidden]).to_string() }),
                json!({ "uri": "mxc://omni.local/hidden" }),
            ] {
                assert!(e.names_private(&a), "{a}");
            }
            for a in [json!({ "room_id": open, "event_id": shown }), json!({ "text": format!("see {secret}") }), json!({ "text": "[not json" }), json!({ "uri": "mxc://omni.local/other" }), Value::Null] {
                assert!(!e.names_private(&a), "{a}");
            }
            let mut v = json!({ "reminders": [{ "room_id": secret, "text": "call" }, { "room_id": open, "text": "ok" }], "chat": { "chat_id": secret, "name": "Secret" }, "n": 2 });
            e.leave_private_out(&mut v);
            assert_eq!(v, json!({ "reminders": [{ "room_id": open, "text": "ok" }], "n": 2 }));
            let mut alone = json!(secret);
            e.leave_private_out(&mut alone);
            assert!(alone.is_null());
        });
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sessions_end_by_themselves() {
        let (e, _, dir) = engine();
        with_tier("privacy", || {
            e.private_setup("version:7".into()).unwrap();
            e.private_open("version:7".into()).unwrap();
            assert!(e.private_touch());
            assert!(e.private_settings().is_ok());
            e.inbox.private.expire_now();
            assert!(e.private_settings().is_err());
            assert!(!e.private_touch());
            // Leaving needs no plan, but an open session.
            e.private_open("version:7".into()).unwrap();
        });
        e.private_remove().unwrap();
        assert!(!e.private_knock("version:7".into()));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_computer_never_gets_a_private_chat() {
        let (e, _, dir) = engine();
        let (secret, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33611111111@s.whatsapp.net", true, "Secret");
        let heard: Arc<Mutex<Vec<String>>> = Arc::default();
        let h = heard.clone();
        e.inbox.set_tap(Arc::new(move |c: &str| h.lock().unwrap().push(c.to_string())));
        with_tier("privacy", || {
            e.private_setup("about".into()).unwrap();
            e.private_open("about".into()).unwrap();
            e.private_move(secret.clone(), true).unwrap();
        });
        heard.lock().unwrap().clear();
        // Even with the session open, nothing of it goes to the computer.
        e.inbox.add_message("whatsapp", msg(&secret, "s1", "pour le téléphone seul"));
        assert!(heard.lock().unwrap().is_empty(), "{:?}", heard.lock().unwrap());
        assert!(!e.inbox.shared_room(&secret));
        assert!(e.link_rooms_shared().iter().all(|(r, _, _)| r != &secret));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_say_nothing_of_it() {
        let (e, _, dir) = engine();
        let (secret, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33611111111@s.whatsapp.net", true, "Secret Name");
        let log = format!("start\nopened {secret}\nsync 33611111111@s.whatsapp.net\nrenamed Secret Name\nend");
        // Without a private space, the log is left as it is.
        assert_eq!(e.inbox.without_private(&log), log);
        with_tier("privacy", || {
            e.private_setup("title".into()).unwrap();
            e.private_open("title".into()).unwrap();
            e.private_move(secret.clone(), true).unwrap();
        });
        e.private_close();
        assert_eq!(e.inbox.without_private(&log), "start\nend");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn calls_of_a_private_chat_ring_only_as_the_space_says() {
        use crate::private_space::CallShow;
        let (e, sink, dir) = engine();
        let login = "33600000000@s.whatsapp.net";
        let (secret, _) = e.inbox.room_for("whatsapp", login, "33611111111@s.whatsapp.net", true, "Secret");
        let (open, _) = e.inbox.room_for("whatsapp", login, "33622222222@s.whatsapp.net", true, "Open");
        let (ig_secret, _) = e.inbox.room_for("instagram", "1000", "340282366841710300949128123456789", true, "Insta");
        e.inbox.set_member(&ig_secret, &crate::inbox::Inbox::user_id("instagram", "17841400000000001"), "Insta", "");
        // The chat of a call is found by its ID on the network, or by the person in it.
        assert_eq!(e.inbox.dm_room_of("whatsapp", login, &["nobody@lid".into(), "33611111111@s.whatsapp.net".into()], ""), secret);
        assert_eq!(e.inbox.dm_room_of("instagram", "1000", &[], "17841400000000001"), ig_secret);
        assert_eq!(e.inbox.dm_room_of("instagram", "1000", &[], "999"), "");
        let heard: Arc<Mutex<Vec<String>>> = Arc::default();
        let h = heard.clone();
        e.inbox.set_tap(Arc::new(move |c: &str| h.lock().unwrap().push(c.to_string())));
        let call = || json!({ "id": "wa:1", "network": "whatsapp", "state": "ringing", "name": "Secret Person", "room": secret, "emojis": "🐶🐱🐭🐹" });
        let calls = |sink: &Collect| sink.0.lock().unwrap().iter().filter(|c| c.contains("\"kind\":\"call\"")).cloned().collect::<Vec<_>>();
        // Not private: as before, to the app and the computer.
        assert_eq!(e.inbox.private.call_show(&open), CallShow::Normal);
        assert_eq!(e.inbox.private.call_show(""), CallShow::Normal);
        e.inbox.emit_call("whatsapp", CallShow::Normal, call());
        assert_eq!(calls(&sink).len(), 1);
        assert_eq!(heard.lock().unwrap().len(), 1);
        with_tier("privacy", || {
            e.private_setup("about".into()).unwrap();
            e.private_open("about".into()).unwrap();
            e.private_move(secret.clone(), true).unwrap();
            e.private_move(ig_secret.clone(), true).unwrap();
            // Open: it rings with its name, for the app alone.
            assert_eq!(e.inbox.private.call_show(&secret), CallShow::Private);
        });
        sink.0.lock().unwrap().clear();
        heard.lock().unwrap().clear();
        e.inbox.emit_call("whatsapp", CallShow::Private, call());
        let got = calls(&sink);
        assert!(got.len() == 1 && got[0].contains("Secret Person") && got[0].contains("\"private\":true"), "{got:?}");
        // Closed, no notification chosen: nothing anywhere.
        e.private_close();
        assert_eq!(e.inbox.private.call_show(&secret), CallShow::Silent);
        assert_eq!(e.inbox.private.call_show(&ig_secret), CallShow::Silent);
        sink.0.lock().unwrap().clear();
        e.inbox.emit_call("whatsapp", CallShow::Silent, call());
        assert!(calls(&sink).is_empty());
        // Neutral notifications: it rings as "Mosaik", nothing of the person.
        with_tier("privacy", || {
            e.private_open("about".into()).unwrap();
            e.set_private_settings(r#"{"notify":"neutral"}"#.into()).unwrap();
            e.private_close();
        });
        assert_eq!(e.inbox.private.call_show(&secret), CallShow::Neutral);
        e.inbox.emit_call("whatsapp", CallShow::Neutral, call());
        let got = calls(&sink);
        assert!(got.len() == 1 && got[0].contains("\"name\":\"Mosaik\"") && !got[0].contains("Secret") && !got[0].contains(secret.as_str()) && !got[0].contains("🐶"), "{got:?}");
        // The computer heard none of the private ones.
        assert!(heard.lock().unwrap().is_empty(), "{:?}", heard.lock().unwrap());
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Suggestions (contacts, people search) leave a closed private chat out, name and ID
    /// included, and an account named but not here gives no one, not every account's people.
    #[test]
    fn suggestions_keep_private_chats_and_unknown_accounts_out() {
        let (e, _, dir) = engine();
        let (secret, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33611111111@s.whatsapp.net", true, "Secret");
        let (open, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Open");
        let people = |list: String| serde_json::from_str::<Vec<Value>>(&list).unwrap().iter().map(|p| p["dm_room_mxid"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
        assert_eq!(people(e.contacts("whatsapp".into()).unwrap()).len(), 2);
        with_tier("privacy", || {
            e.private_setup("row:about".into()).unwrap();
            e.private_open("row:about".into()).unwrap();
            e.private_move(secret.clone(), true).unwrap();
            e.private_close();
        });
        let all = people(e.contacts("whatsapp".into()).unwrap());
        assert!(all.contains(&open) && !all.contains(&secret), "{all:?}");
        let found = people(e.search_users("whatsapp".into(), "Secret".into()).unwrap());
        assert!(found.is_empty(), "{found:?}");
        // An account named but not logged in here: nobody, never all accounts.
        assert_eq!(e.contacts_as("whatsapp".into(), "33699999999@s.whatsapp.net".into()).unwrap(), "[]");
        assert_eq!(e.search_users_as("whatsapp".into(), "33699999999@s.whatsapp.net".into(), "Open".into()).unwrap(), "[]");
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
