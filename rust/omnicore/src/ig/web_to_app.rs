//! An account that ran on instagram.com and is now logged in as the app (ig/native_sync.rs)
//! keeps its chats, which hold the web client's messages next to the app's:
//!
//! - People: the web stores each by their messaging fbid (`sender_fbid`), the app by their
//!   Instagram pk, so one person was two senders. The app's thread users give both (`pk` and
//!   `interop_messaging_user_fbid`), and the web kept each person's pk with their profile
//!   (`extra.igid`, from its threads' `users`): the web's id of each person of a chat becomes
//!   the app's one there (messages, poll voters, reactions, receipts, members), once. The
//!   account's own fbid becomes the user ([ME]).
//! - Messages: the web's ids are `mid.…`, the app's item ids digits, so history read again by
//!   the app came twice. An app item that is a web message already here takes it over (the
//!   message gets the item's id, which reacting, editing and unsending take now); copies stored
//!   twice before are folded into the web's one, once. A pair is only taken when certain: same
//!   chat, same sender, same kind and words, within [SAME_TIME_MS], and alone of its kind there.

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use super::native::direct::{NItem, NThread};
use super::native_sync::native_content;
use super::{Ig, NET};
use crate::inbox::{HIDDEN, Inbox, ME};

/// Two copies of one message have the same time, give or take this much.
const SAME_TIME_MS: i64 = 2_000;

/// Set per chat once every person stored in the chat was looked at (later reads only look at
/// its members, which is cheap).
const PEOPLE_DONE: &str = "ig.web_people.";

/// Set per chat once its copies stored twice were folded (done again when people moved).
const COPIES_DONE: &str = "ig.web_copies.";

/// What tells two copies of a message apart from two messages: (msgtype, words). Polls, their
/// lines, hidden lines and view-once media are never paired (each client keeps them its way).
fn kind_of(c: &Value) -> Option<(String, String)> {
    let o = c.as_object()?;
    if o.keys().any(|k| k.starts_with("org.matrix.msc3381.poll") || k.starts_with("com.omnichat.ig_poll") || k == HIDDEN || k == "com.omnichat.view_once") {
        return None;
    }
    let msgtype = c.get("msgtype").and_then(Value::as_str)?.to_string();
    let body = c.get("body").and_then(Value::as_str).unwrap_or("").to_string();
    match msgtype.as_str() {
        "m.text" | "m.notice" | "m.emote" if !body.is_empty() => Some((msgtype, body)),
        "m.image" | "m.video" | "m.audio" | "m.file" => Some((msgtype, String::new())),
        _ => None,
    }
}

/// Whether two contents, `apart` ms from each other, are the same message's (see [kind_of]).
/// A file has no words to tell it from the next one sent: only at the very same time (when in
/// doubt, both are kept).
fn same_kind(a: &Value, b: &Value, apart: i64) -> bool {
    matches!((kind_of(a), kind_of(b)), (Some(x), Some(y)) if x == y && (apart == 0 || !x.1.is_empty()))
}

/// An app id (digits only).
fn app_id(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
}

fn put(pairs: &mut Vec<(String, String)>, old: String, new: String) {
    if old != new && !pairs.iter().any(|(o, _)| *o == old) {
        pairs.push((old, new));
    }
}

impl Ig {
    /// A thread read by the app: the people the web client stored in its chat by their fbid
    /// become the app's (pk), and the messages stored by both are kept once, each once.
    pub(super) fn web_to_app(&self, room: &str, t: &NThread) {
        let moved = self.web_people_to_app(room, t);
        let key = format!("{COPIES_DONE}{room}");
        if moved || self.inbox.setting(&key).is_none() {
            let folded = self.fold_web_copies(room);
            if folded > 0 {
                log::info!("instagram (app): {folded} message(s) read by both clients kept once");
            }
            self.inbox.set_setting(&key, "1");
        }
    }

    /// (web user id, app user id) of the chat's people known both ways. `full`: every sender,
    /// reacting person and reader stored in the chat too, not only its members.
    fn web_people(&self, room: &str, t: &NThread, full: bool) -> Vec<(String, String)> {
        let mut pairs: Vec<(String, String)> = Vec::new();
        // The app's own word: the person's fbid next to their pk.
        for u in &t.users {
            if !u.fbid.is_empty() && u.fbid != u.pk && app_id(&u.pk) {
                put(&mut pairs, Inbox::user_id(NET, &u.fbid), Inbox::user_id(NET, &u.pk));
            }
        }
        // The web's word: each person's pk kept with their profile; a person kept with no pk,
        // by their username when it is exactly one of the thread's users'.
        let ids: Vec<(String, String, String)> = {
            let db = self.inbox.db();
            let sql = if full {
                "SELECT p.user_id, coalesce(json_extract(p.extra, '$.igid'), ''), coalesce(json_extract(p.extra, '$.username'), '') FROM profile p
                  WHERE p.user_id IN (SELECT user_id FROM member WHERE room_id=?1 UNION SELECT sender FROM event WHERE room_id=?1
                                      UNION SELECT sender FROM reaction WHERE room_id=?1 UNION SELECT user_id FROM receipt WHERE room_id=?1)"
            } else {
                "SELECT p.user_id, coalesce(json_extract(p.extra, '$.igid'), ''), coalesce(json_extract(p.extra, '$.username'), '') FROM member m
                  JOIN profile p ON p.user_id=m.user_id WHERE m.room_id=?1"
            };
            match db.prepare(sql) {
                Ok(mut st) => st
                    .query_map([room], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
                    .map(|rows| rows.flatten().collect())
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            }
        };
        for (uid, igid, username) in ids {
            let pk = if app_id(&igid) {
                igid
            } else if !username.is_empty() {
                let same: Vec<&str> = t.users.iter().filter(|u| u.username == username).map(|u| u.pk.as_str()).collect();
                match same.as_slice() {
                    [pk] if app_id(pk) => pk.to_string(),
                    _ => continue,
                }
            } else {
                continue;
            };
            put(&mut pairs, uid, Inbox::user_id(NET, &pk));
        }
        // The account's own fbid (the web's "me"): the user.
        if let Some(own) = self.inbox.setting(&self.skey("fbid")).filter(|f| app_id(f) && Some(f.as_str()) != self.me().as_deref()) {
            put(&mut pairs, Inbox::user_id(NET, &own), ME.to_string());
        }
        pairs
    }

    /// Moves the web's people of a chat to the app's ids (see [Ig::web_people]): at the chat's
    /// first read, then whenever one of them is a member again. True when something moved.
    fn web_people_to_app(&self, room: &str, t: &NThread) -> bool {
        let key = format!("{PEOPLE_DONE}{room}");
        let full = self.inbox.setting(&key).is_none();
        let mut moved = false;
        for (old, new) in self.web_people(room, t, full) {
            let member: bool = self
                .inbox
                .db()
                .query_row("SELECT EXISTS (SELECT 1 FROM member WHERE room_id=? AND user_id=?)", params![room, old], |r| r.get(0))
                .unwrap_or(false);
            if (full || member) && self.move_person(room, &old, &new) {
                moved = true;
            }
        }
        if full {
            self.inbox.set_setting(&key, "1");
        }
        if moved {
            log::info!("instagram (app): the people of a chat read by the web client take their app id");
            self.inbox.emit("room", room, "", NET, None);
        }
        moved
    }

    /// One person of a chat known under another id from now on (`new` may be [ME]): their
    /// messages, their name in polls, reactions, receipts and membership. True when anything
    /// moved.
    fn move_person(&self, room: &str, old: &str, new: &str) -> bool {
        let me = new == ME;
        let new_remote = if me { "" } else { new.strip_prefix(&format!("@{NET}_")).and_then(|s| s.split(':').next()).unwrap_or("") };
        let mut db = self.inbox.db();
        let done = (|| -> rusqlite::Result<usize> {
            let tx = db.transaction()?;
            let mut n = 0;
            let in_room = "(SELECT event_id FROM event WHERE room_id=?1)";
            n += tx.execute(
                "UPDATE rs_message SET remote_sender=?3 WHERE room_id=?1 AND event_id IN (SELECT event_id FROM event WHERE room_id=?1 AND sender=?2)",
                params![room, old, new_remote],
            )?;
            n += tx.execute("UPDATE event SET sender=?3 WHERE room_id=?1 AND sender=?2", params![room, old, new])?;
            // Poll voters name people by their id, as JSON strings.
            n += tx.execute(
                "UPDATE event SET content=replace(content, '\"' || ?2 || '\"', '\"' || ?3 || '\"') WHERE room_id=?1 AND instr(content, '\"' || ?2 || '\"')>0",
                params![room, old, new],
            )?;
            // A reaction both ids made to one message: the app's (as it is now) stays.
            n += tx.execute(
                "DELETE FROM reaction WHERE room_id=?1 AND sender=?2 AND target IN (SELECT target FROM reaction WHERE room_id=?1 AND sender=?3)",
                params![room, old, new],
            )?;
            n += tx.execute("UPDATE reaction SET sender=?3 WHERE room_id=?1 AND sender=?2", params![room, old, new])?;
            if !me {
                // The later of both receipts.
                tx.execute(
                    "INSERT INTO receipt (room_id, user_id, event_id, ts) SELECT room_id, ?3, event_id, ts FROM receipt WHERE room_id=?1 AND user_id=?2
                     ON CONFLICT (room_id, user_id) DO UPDATE SET event_id=excluded.event_id, ts=excluded.ts WHERE excluded.ts>receipt.ts",
                    params![room, old, new],
                )?;
                tx.execute(&format!("UPDATE OR IGNORE msg_receipt SET user_id=?3 WHERE user_id=?2 AND event_id IN {in_room}"), params![room, old, new])?;
                tx.execute(
                    "INSERT OR IGNORE INTO member (room_id, user_id, membership, displayname, avatar)
                     SELECT room_id, ?3, membership, displayname, avatar FROM member WHERE room_id=?1 AND user_id=?2",
                    params![room, old, new],
                )?;
            }
            n += tx.execute("DELETE FROM receipt WHERE room_id=?1 AND user_id=?2", params![room, old])?;
            n += tx.execute(&format!("DELETE FROM msg_receipt WHERE user_id=?2 AND event_id IN {in_room}"), params![room, old])?;
            n += tx.execute("DELETE FROM member WHERE room_id=?1 AND user_id=?2", params![room, old])?;
            tx.commit()?;
            Ok(n)
        })();
        match done {
            Ok(n) => n > 0,
            Err(e) => {
                log::warn!("instagram (app): moving a person of a chat to their app id failed: {e}");
                false
            }
        }
    }

    /// An app item not stored under its id that is a web message here: that message takes the
    /// item's id (and its sender's). True when one did. The item's own `message_id` when it is
    /// the web's one; otherwise the one stored web message of the same sender, kind and words
    /// within [SAME_TIME_MS] (of several, the one at the very same time).
    pub(super) fn adopt_web_copy(&self, room: &str, it: &NItem, me: &str) -> bool {
        let mine = !me.is_empty() && it.user_id == me;
        let remote_sender = if mine { "" } else { it.user_id.as_str() };
        for k in ["message_id", "mid"] {
            if let Some(ev) = it.raw.get(k).and_then(Value::as_str).filter(|m| m.starts_with("mid.")).and_then(|m| self.inbox.event_of(room, m)) {
                return self.rebind(room, &ev, &it.item_id, remote_sender);
            }
        }
        if it.ts_ms <= 0 || !app_id(&it.item_id) {
            return false;
        }
        let Some(content) = native_content(it) else { return false };
        if kind_of(&content).is_none() {
            return false;
        }
        let sender = if mine { ME.to_string() } else { Inbox::user_id(NET, &it.user_id) };
        let found: Vec<(String, String, i64)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT e.event_id, e.content, e.ts FROM event e JOIN rs_message m ON m.event_id=e.event_id
                  WHERE e.room_id=?1 AND e.sender=?2 AND e.ts BETWEEN ?3 AND ?4 AND e.redacted=0 AND e.state_key IS NULL AND m.remote_id LIKE 'mid.%'",
            ) else {
                return false;
            };
            st.query_map(params![room, sender, it.ts_ms - SAME_TIME_MS, it.ts_ms + SAME_TIME_MS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        };
        let same: Vec<(String, i64)> = found
            .into_iter()
            .filter(|(_, c, ts)| serde_json::from_str::<Value>(c).is_ok_and(|c| same_kind(&c, &content, ts - it.ts_ms)))
            .map(|(ev, _, ts)| (ev, ts))
            .collect();
        let pick = match same.as_slice() {
            [(ev, _)] => Some(ev.clone()),
            _ => match same.iter().filter(|(_, ts)| *ts == it.ts_ms).collect::<Vec<_>>().as_slice() {
                [(ev, _)] => Some(ev.clone()),
                _ => None,
            },
        };
        pick.is_some_and(|ev| self.rebind(room, &ev, &it.item_id, remote_sender))
    }

    /// A stored message known by an app item's id from now on.
    fn rebind(&self, room: &str, event: &str, item_id: &str, remote_sender: &str) -> bool {
        self.inbox
            .db()
            .execute(
                "UPDATE rs_message SET remote_id=?3, remote_sender=CASE WHEN ?4<>'' THEN ?4 ELSE remote_sender END
                  WHERE room_id=?1 AND event_id=?2 AND NOT EXISTS (SELECT 1 FROM rs_message WHERE room_id=?1 AND remote_id=?3)",
                params![room, event, item_id, remote_sender],
            )
            .unwrap_or(0)
            > 0
    }

    /// Messages stored twice, by the web client and by the app: each pair, when certain (one
    /// web message and one app item of the same sender, kind and words within [SAME_TIME_MS],
    /// neither with another match), is kept once: the web's message (replies, stars and the
    /// user's choices point at it) with the app's id and reactions. Returns how many went.
    pub(super) fn fold_web_copies(&self, room: &str) -> usize {
        let rows: Vec<(String, String, String, String, String, i64)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT w.event_id, w.content, a.event_id, a.content, am.remote_id, a.ts-w.ts FROM rs_message wm
                   JOIN event w ON w.event_id=wm.event_id
                   JOIN event a ON a.room_id=w.room_id AND a.sender=w.sender AND a.type=w.type AND a.ts BETWEEN w.ts-?2 AND w.ts+?2
                   JOIN rs_message am ON am.event_id=a.event_id
                  WHERE wm.room_id=?1 AND wm.remote_id LIKE 'mid.%' AND am.remote_id GLOB '[0-9]*' AND am.remote_id NOT GLOB '*[^0-9]*'
                    AND w.redacted=0 AND a.redacted=0 AND w.state_key IS NULL AND a.state_key IS NULL",
            ) else {
                return 0;
            };
            st.query_map(params![room, SAME_TIME_MS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        };
        let pairs: Vec<(String, String, String)> = rows
            .into_iter()
            .filter(|(_, wc, _, ac, _, apart)| match (serde_json::from_str::<Value>(wc), serde_json::from_str::<Value>(ac)) {
                (Ok(w), Ok(a)) => same_kind(&w, &a, *apart),
                _ => false,
            })
            .map(|(w, _, a, _, id, _)| (w, a, id))
            .collect();
        let alone = |p: &&(String, String, String)| pairs.iter().filter(|q| q.0 == p.0).count() == 1 && pairs.iter().filter(|q| q.1 == p.1).count() == 1;
        let certain: Vec<(String, String, String)> = pairs.iter().filter(alone).cloned().collect();
        let mut folded = 0;
        for (keep, gone, id) in certain {
            if self.fold_copy(room, &keep, &gone, &id) {
                folded += 1;
                self.inbox.emit("event_update", room, &gone, NET, None);
                self.inbox.emit("event_update", room, &keep, NET, None);
            }
        }
        if folded > 0 {
            self.inbox.emit("room", room, "", NET, None);
        }
        folded
    }

    /// The app's copy `gone` (item id `id`) folded into the web's `keep`.
    fn fold_copy(&self, room: &str, keep: &str, gone: &str, id: &str) -> bool {
        let mut db = self.inbox.db();
        let done = (|| -> rusqlite::Result<()> {
            let tx = db.transaction()?;
            let sender: Option<String> = tx.query_row("SELECT remote_sender FROM rs_message WHERE event_id=?", [gone], |r| r.get(0)).optional()?;
            tx.execute("DELETE FROM rs_message WHERE event_id=?", [gone])?;
            tx.execute(
                "UPDATE rs_message SET remote_id=?2, remote_sender=CASE WHEN ?3<>'' THEN ?3 ELSE remote_sender END WHERE event_id=?1",
                params![keep, id, sender.unwrap_or_default()],
            )?;
            // The app's reactions are the ones as they are now.
            tx.execute("DELETE FROM reaction WHERE target=?1 AND sender IN (SELECT sender FROM reaction WHERE target=?2)", params![keep, gone])?;
            tx.execute("UPDATE reaction SET target=?1 WHERE target=?2", params![keep, gone])?;
            tx.execute("UPDATE receipt SET event_id=?1 WHERE event_id=?2", params![keep, gone])?;
            tx.execute("UPDATE OR IGNORE msg_receipt SET event_id=?1 WHERE event_id=?2", params![keep, gone])?;
            tx.execute("DELETE FROM msg_receipt WHERE event_id=?", [gone])?;
            for t in ["hidden", "starred", "deleted_kept"] {
                tx.execute(&format!("UPDATE OR IGNORE {t} SET event_id=?1 WHERE event_id=?2"), params![keep, gone])?;
                tx.execute(&format!("DELETE FROM {t} WHERE event_id=?"), [gone])?;
            }
            // Replies to the app's copy point at the one kept.
            tx.execute(
                "UPDATE event SET content=replace(content, '\"' || ?2 || '\"', '\"' || ?3 || '\"') WHERE room_id=?1 AND instr(content, '\"' || ?2 || '\"')>0",
                params![room, gone, keep],
            )?;
            tx.execute("DELETE FROM event WHERE event_id=?", [gone])?;
            tx.execute("UPDATE room SET last_event=?2 WHERE room_id=?1 AND last_event=?3", params![room, keep, gone])?;
            tx.commit()
        })();
        match done {
            Ok(()) => true,
            Err(e) => {
                log::warn!("instagram (app): keeping a message read by both clients once failed: {e}");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::super::native::direct::parse_inbox;
    use super::*;
    use crate::inbox::NewMessage;

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    const MY_PK: &str = "1111";
    const MY_FBID: &str = "17840000000001";
    const TID: &str = "340282366841710300949128100000000001";
    const V2: &str = "17890000000000001";
    /// Seconds of the first message.
    const T0: i64 = 1_765_600_000;

    /// An account that ran on the web (its own fbid kept), now logged in as the app, with the
    /// web's chat already here: the room the app's thread falls into.
    fn account(name: &str) -> (std::path::PathBuf, Ig, String) {
        let dir = std::env::temp_dir().join(format!("omni-ig-web2app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, 0);
        ig.inbox.set_setting(&ig.skey("user_id"), MY_PK);
        ig.inbox.set_setting(&ig.skey("fbid"), MY_FBID);
        ig.set_native_mode(true);
        let (room, _) = ig.inbox.room_for(NET, MY_PK, &format!("{V2}|{TID}"), false, "Friends");
        (dir, ig, room)
    }

    /// A person as the web client keeps them: by fbid, with their pk and username (when given).
    fn web_person(ig: &Ig, room: &str, fbid: &str, name: &str, igid: &str, username: &str) -> String {
        let uid = Inbox::user_id(NET, fbid);
        ig.inbox.set_profile(&uid, name, "");
        ig.inbox.set_member(room, &uid, name, "");
        ig.inbox
            .db()
            .execute("UPDATE profile SET extra=json_set(extra, '$.igid', ?, '$.username', ?) WHERE user_id=?", rusqlite::params![igid, username, uid])
            .unwrap();
        uid
    }

    /// A message as the web client stores it (`sender` its fbid, "" for the user).
    fn web_message(ig: &Ig, room: &str, mid: &str, sender: &str, ts_ms: i64, content: Value) -> String {
        let mine = sender.is_empty();
        ig.inbox
            .add_message(NET, NewMessage { room, remote_id: mid, remote_sender: sender, mine, ts: ts_ms, content, status: "sent", live: false })
            .unwrap()
    }

    fn text(body: &str) -> Value {
        json!({ "msgtype": "m.text", "body": body })
    }

    fn item(id: u64, user: &str, ts_ms: i64, body: Value) -> Value {
        let mut v = json!({ "item_id": id.to_string(), "user_id": user, "timestamp": ts_ms * 1000 });
        v.as_object_mut().unwrap().extend(body.as_object().unwrap().clone());
        v
    }

    /// The app's thread: Alice (who gives her fbid), Bob (who doesn't), Carol (who gives hers).
    fn thread(items: Vec<Value>) -> Value {
        json!({
            "thread_id": TID, "thread_v2_id": V2, "thread_title": "Friends", "is_group": true,
            "users": [
                { "pk": 2222, "username": "alice", "full_name": "Alice", "interop_messaging_user_fbid": 17840000000002i64 },
                { "pk": "3333", "username": "bob", "full_name": "Bob" },
                { "pk": "4444", "username": "carol", "full_name": "Carol", "interop_messaging_user_fbid": "17840000000004" }
            ],
            "last_activity_at": (T0 + 100) * 1_000_000, "items": items, "has_older": false
        })
    }

    fn read(ig: &Ig, items: Vec<Value>) {
        let page = parse_inbox(&json!({ "inbox": { "threads": [thread(items)], "has_older": false }, "viewer": { "pk": MY_PK, "username": "me" } }));
        ig.store_native_inbox(&page, false);
    }

    /// (sender, body, remote id) of the room's messages, oldest first.
    fn messages(ig: &Ig, room: &str) -> Vec<(String, String, String)> {
        let db = ig.inbox.db();
        let mut st = db
            .prepare(
                "SELECT e.sender, coalesce(json_extract(e.content, '$.body'), ''), m.remote_id FROM event e JOIN rs_message m ON m.event_id=e.event_id
                  WHERE e.room_id=? AND e.state_key IS NULL ORDER BY e.ts, e.rowid",
            )
            .unwrap();
        st.query_map([room], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().flatten().collect()
    }

    fn uid(id: &str) -> String {
        Inbox::user_id(NET, id)
    }

    #[test]
    fn two_files_sent_close_together_are_not_one() {
        let photo = |u: &str| json!({ "msgtype": "m.image", "body": "photo", "url": u });
        assert!(same_kind(&photo("a"), &photo("b"), 0));
        assert!(!same_kind(&photo("a"), &photo("b"), 1_500));
        let words = json!({ "msgtype": "m.text", "body": "hello" });
        assert!(same_kind(&words, &words, 1_500));
    }

    #[test]
    fn the_webs_people_take_their_app_id() {
        let (dir, ig, room) = account("people");
        let ms = |s: i64| (T0 + s) * 1000;
        // Alice: pk kept by the web; Bob: only his username; Carol: no longer a member, known
        // by the app's fbid; Dan: no way to know him.
        let alice_web = web_person(&ig, &room, "17840000000002", "Alice", "2222", "alice");
        let bob_web = web_person(&ig, &room, "17840000000003", "Bob", "", "bob");
        let dan_web = web_person(&ig, &room, "17840000000005", "Dan", "", "dan");
        let carol_web = uid("17840000000004");
        let photo = web_message(&ig, &room, "mid.$a", "17840000000003", ms(1), json!({ "msgtype": "m.image", "body": "photo", "url": "mxc://x/y" }));
        web_message(&ig, &room, "mid.$b", "17840000000002", ms(2), text("hello"));
        web_message(&ig, &room, "mid.$c", "17840000000004", ms(3), text("yo"));
        web_message(&ig, &room, "mid.$d", "17840000000005", ms(4), text("hey"));
        // A poll whose voters the web named by fbid, and a line of the user's own fbid.
        web_message(&ig, &room, "mid.$e", "17840000000002", ms(5), json!({ "msgtype": "m.text", "body": "poll",
            "com.omnichat.ig_poll": { "who": { "Oui": [alice_web, ME] } } }));
        ig.inbox.db().execute("UPDATE event SET sender=? WHERE event_id=(SELECT event_id FROM rs_message WHERE remote_id='mid.$e')", [uid(MY_FBID)]).unwrap();
        ig.inbox.react(NET, &room, "mid.$a", "17840000000002", false, "❤️", ms(6));
        ig.inbox.receipt_upto(NET, &room, "17840000000002", ms(4));

        read(&ig, vec![item(9, "2222", ms(50), json!({ "item_type": "text", "text": "new" }))]);

        let m = messages(&ig, &room);
        let senders: Vec<&str> = m.iter().map(|(s, _, _)| s.as_str()).collect();
        assert_eq!(senders, vec![uid("3333").as_str(), uid("2222").as_str(), uid("4444").as_str(), dan_web.as_str(), ME, uid("2222").as_str()]);
        let remote: String = ig.inbox.db().query_row("SELECT remote_sender FROM rs_message WHERE remote_id='mid.$b'", [], |r| r.get(0)).unwrap();
        assert_eq!(remote, "2222");
        let members: Vec<String> = {
            let db = ig.inbox.db();
            let mut st = db.prepare("SELECT user_id FROM member WHERE room_id=? ORDER BY user_id").unwrap();
            st.query_map([&room], |r| r.get(0)).unwrap().flatten().collect()
        };
        assert!(!members.contains(&alice_web) && !members.contains(&bob_web) && !members.contains(&carol_web), "{members:?}");
        assert!(members.contains(&dan_web), "an unknown person stays");
        let reactor: String = ig.inbox.db().query_row("SELECT sender FROM reaction WHERE target=?", [&photo], |r| r.get(0)).unwrap();
        assert_eq!(reactor, uid("2222"));
        let readers: Vec<String> = {
            let db = ig.inbox.db();
            let mut st = db.prepare("SELECT user_id FROM receipt WHERE room_id=?").unwrap();
            st.query_map([&room], |r| r.get(0)).unwrap().flatten().collect()
        };
        assert_eq!(readers, vec![uid("2222")]);
        let poll: String = ig.inbox.db().query_row("SELECT content FROM event WHERE event_id=(SELECT event_id FROM rs_message WHERE remote_id='mid.$e')", [], |r| r.get(0)).unwrap();
        let poll: Value = serde_json::from_str(&poll).unwrap();
        assert_eq!(poll["com.omnichat.ig_poll"]["who"]["Oui"], json!([uid("2222"), ME]));

        // Read again: nothing more moves, nothing doubles.
        read(&ig, vec![item(9, "2222", ms(50), json!({ "item_type": "text", "text": "new" }))]);
        assert_eq!(messages(&ig, &room), m);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_message_read_by_both_clients_is_kept_once() {
        let (dir, ig, room) = account("copies");
        let ms = |s: i64| (T0 + s) * 1000;
        web_person(&ig, &room, "17840000000002", "Alice", "2222", "alice");
        let hello = web_message(&ig, &room, "mid.$a", "17840000000002", ms(1), text("hello"));
        let mine = web_message(&ig, &room, "mid.$b", "", ms(2), text("hi Alice"));
        let pic = web_message(&ig, &room, "mid.$c", "17840000000002", ms(3), json!({ "msgtype": "m.image", "body": "photo", "url": "mxc://x/y" }));
        // Two "ok" a second apart: which the app's one is isn't certain.
        web_message(&ig, &room, "mid.$d", "17840000000002", ms(10), text("ok"));
        web_message(&ig, &room, "mid.$e", "17840000000002", ms(11), text("ok"));
        // A message the app's item names by its web id, words changed since.
        let named = web_message(&ig, &room, "mid.$f", "17840000000002", ms(20), text("before"));
        // A copy the app stored before this fix: Alice's "hello" under her pk, with a
        // reaction and a reply to it.
        let copy = ig
            .inbox
            .add_message(NET, NewMessage { room: &room, remote_id: "1", remote_sender: "2222", mine: false, ts: ms(1) + 300, content: text("hello"), status: "sent", live: false })
            .unwrap();
        ig.inbox.react(NET, &room, "1", "", true, "👍", ms(5));
        let reply = ig
            .inbox
            .add_message(NET, NewMessage { room: &room, remote_id: "2", remote_sender: "", mine: true, ts: ms(6), content: json!({ "msgtype": "m.text", "body": "re", "m.relates_to": { "m.in_reply_to": { "event_id": copy } } }), status: "sent", live: false })
            .unwrap();

        read(&ig, vec![
            item(8, "2222", ms(20), json!({ "item_type": "text", "text": "after", "message_id": "mid.$f" })),
            item(7, "2222", ms(10) + 500, json!({ "item_type": "text", "text": "ok" })),
            item(4, "2222", ms(3), json!({ "item_type": "media", "media": { "media_type": 1, "image_versions2": { "candidates": [{ "url": "https://example.invalid/p.jpg", "width": 1, "height": 1 }] } } })),
            item(3, MY_PK, ms(2) + 400, json!({ "item_type": "text", "text": "hi Alice" })),
            item(2, MY_PK, ms(6), json!({ "item_type": "text", "text": "re" })),
            item(1, "2222", ms(1) + 300, json!({ "item_type": "text", "text": "hello", "reactions": { "emojis": [{ "sender_id": MY_PK, "emoji": "👍", "timestamp": ms(5) * 1000 }] } })),
        ]);

        assert_eq!(ig.inbox.event_of(&room, "1").as_deref(), Some(hello.as_str()), "the stored copy folded into the web's");
        assert_eq!(ig.inbox.event_of(&room, "3").as_deref(), Some(mine.as_str()));
        assert_eq!(ig.inbox.event_of(&room, "4").as_deref(), Some(pic.as_str()));
        assert_eq!(ig.inbox.event_of(&room, "8").as_deref(), Some(named.as_str()), "by its web id");
        assert!(ig.inbox.event_of(&room, "mid.$a").is_none());
        let gone: bool = ig.inbox.db().query_row("SELECT EXISTS (SELECT 1 FROM event WHERE event_id=?)", [&copy], |r| r.get(0)).unwrap();
        assert!(!gone);
        let reaction: (String, String) = ig.inbox.db().query_row("SELECT sender, key FROM reaction WHERE target=?", [&hello], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(reaction, (ME.to_string(), "👍".to_string()));
        let rel: String = ig.inbox.db().query_row("SELECT json_extract(content, '$.\"m.relates_to\".\"m.in_reply_to\".event_id') FROM event WHERE event_id=?", [&reply], |r| r.get(0)).unwrap();
        assert_eq!(rel, hello);
        let bodies: Vec<String> = messages(&ig, &room).into_iter().map(|(_, b, _)| b).collect();
        assert_eq!(bodies, vec!["hello", "hi Alice", "photo", "re", "ok", "ok", "ok", "after"], "the uncertain \"ok\" is not taken");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
