//! What the user does to a Signal chat from Mosaik besides writing in it, told to the people
//! concerned and to the account's other devices as Signal's apps do: message requests
//! (accept, delete, block), blocking, deleting for the user only, and mentions.

use serde_json::json;

use super::content::{self, Range};
use super::crypto::Res;
use super::send::{Target, now, split_id, target};
use super::storage::{Change, Local};
use super::store::{b64, unb64};
use super::sync::{MRR_ACCEPT, MRR_BLOCK, MRR_DELETE};
use super::{NET, Signal};
use crate::tt::pb;

/// The ACI of a person's user ID in the inbox ("@signal_<aci>:…").
pub fn aci_of_user(user_id: &str) -> Option<String> {
    let rest = user_id.strip_prefix(&format!("@{NET}_"))?;
    Some(rest.split(':').next()?.to_string()).filter(|a| a.len() == 36)
}

/// The text with each "@Name" of `mentions` (name, ACI) replaced by Signal's placeholder and a
/// mention range (the rest as `markers_to_ranges` makes it).
pub fn with_mentions(text: &str, mentions: &[(String, String)]) -> (String, Vec<Range>) {
    let (mut body, mut ranges) = content::markers_to_ranges(text);
    for (name, aci) in mentions {
        let at = format!("@{name}");
        let Some(pos) = body.find(&at) else { continue };
        let start = body[..pos].encode_utf16().count() as u32;
        let removed = at.encode_utf16().count() as u32;
        body.replace_range(pos..pos + at.len(), "\u{FFFC}");
        // The style ranges after it move back.
        for r in ranges.iter_mut() {
            if r.start > start {
                r.start = r.start.saturating_sub(removed - 1);
            } else if r.start + r.length > start {
                r.length = r.length.saturating_sub(removed - 1);
            }
        }
        ranges.push(Range { start, length: 1, mention: aci.clone(), style: 0 });
    }
    (body, ranges)
}

fn conversation(portal: &str) -> Vec<u8> {
    let mut c = Vec::new();
    match target(portal) {
        Target::Person(aci) => pb::bytes(&mut c, 4, &content::uuid_bytes(&aci)),
        Target::Group(g) => pb::bytes(&mut c, 2, &unb64(g.trim_start_matches("group:"))),
    }
    c
}

fn addressable(author: &str, ts: u64) -> Vec<u8> {
    let mut a = Vec::new();
    pb::bytes(&mut a, 4, &content::uuid_bytes(author));
    pb::num(&mut a, 3, ts);
    a
}

/// SyncMessage.MessageRequestResponse.
pub fn request_response(portal: &str, kind: u64) -> Vec<u8> {
    let mut r = Vec::new();
    match target(portal) {
        Target::Person(aci) => pb::bytes(&mut r, 5, &content::uuid_bytes(&aci)),
        Target::Group(g) => pb::bytes(&mut r, 3, &unb64(g.trim_start_matches("group:"))),
    }
    pb::num(&mut r, 4, kind);
    r
}

/// SyncMessage.Blocked: every person and group blocked.
pub fn blocked_list(acis: &[String], groups: &[Vec<u8>]) -> Vec<u8> {
    let mut b = Vec::new();
    let ts = now();
    for a in acis {
        let mut e = Vec::new();
        pb::bytes(&mut e, 1, &content::uuid_bytes(a));
        pb::num(&mut e, 2, ts);
        pb::bytes(&mut b, 6, &e);
        pb::bytes(&mut b, 3, a.as_bytes());
    }
    for g in groups {
        let mut e = Vec::new();
        pb::bytes(&mut e, 1, g);
        pb::num(&mut e, 2, ts);
        pb::bytes(&mut b, 7, &e);
    }
    b
}

/// SyncMessage.DeleteForMe of some messages of a chat.
pub fn delete_messages(portal: &str, ids: &[(String, u64)]) -> Vec<u8> {
    let mut m = Vec::new();
    pb::bytes(&mut m, 1, &conversation(portal));
    for (author, ts) in ids {
        pb::bytes(&mut m, 2, &addressable(author, *ts));
    }
    let mut d = Vec::new();
    pb::bytes(&mut d, 1, &m);
    d
}

/// SyncMessage.DeleteForMe of a whole chat (up to its newest messages, as the phone checks).
pub fn delete_conversation(portal: &str, newest: &[(String, u64)]) -> Vec<u8> {
    let mut c = Vec::new();
    pb::bytes(&mut c, 1, &conversation(portal));
    for (author, ts) in newest {
        pb::bytes(&mut c, 2, &addressable(author, *ts));
    }
    pb::num(&mut c, 3, 1);
    let mut d = Vec::new();
    pb::bytes(&mut d, 2, &c);
    d
}

impl Signal {
    /// Whether a group is on the block list.
    pub(super) fn is_group_blocked(&self, gid: &[u8]) -> bool {
        let v: serde_json::Value = self.store.get("blocked").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let g = b64(gid);
        v["groups"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(g.as_str())))
    }

    /// The first message of someone in a new one-to-one chat: a message request unless the
    /// user knows them (accepted, in their contacts, a chat of the phone's list, or written to
    /// from here). Decided once per chat, and only once the storage service was read (before,
    /// nothing says who is known).
    pub(super) fn maybe_request(&self, room: &str, sender: &str) {
        let key = format!("req.{room}");
        if self.store.get(&key).is_some() {
            return;
        }
        if Local(&self.store).manifest().version == 0 {
            return;
        }
        self.store.put(&key, b"1");
        let c = self.store.contact(sender);
        let known = c["accepted"].as_bool() == Some(true)
            || c["name"].as_str().is_some_and(|n| !n.is_empty())
            || self.inbox.setting(&format!("listed.{room}")).is_some()
            || self
                .inbox
                .db()
                .query_row("SELECT EXISTS (SELECT 1 FROM event WHERE room_id=? AND sender=? AND state_key IS NULL)", rusqlite::params![room, crate::inbox::ME], |r| r.get::<_, bool>(0))
                .unwrap_or(false);
        if !known {
            self.inbox.set_request(room, true);
        }
    }

    async fn sync_to_phone(&self, field: u32, inner: &[u8]) {
        let Some(me) = self.me() else { return };
        if let Err(e) = self.send_content(&me, &content::content_sync(field, inner), now(), false).await {
            log::info!("signal: not told to the phone: {e}");
        }
    }

    /// Writes a chat's record on the storage service (logged when it can't be).
    async fn storage_try(&self, portal: &str, changes: &[Change]) {
        if let Err(e) = self.storage_change(portal, changes).await {
            log::info!("signal storage: {e}");
        }
    }

    // ---- Message requests ----

    /// Accepts a message request: the person may see we read them, gets our profile (name and
    /// picture), and the phone knows.
    pub async fn accept_request(&self, portal: &str) -> Res<()> {
        if let Target::Person(aci) = target(portal) {
            let mut c = self.store.contact(&aci);
            if c.is_null() {
                c = json!({});
            }
            c["accepted"] = json!(true);
            c["blocked"] = json!(false);
            self.store.set_contact(&aci, &c);
            // Our profile key, so they see our name and picture.
            let ts = now();
            let mut d = Vec::new();
            pb::num(&mut d, 4, u64::from(content::FLAG_PROFILE_KEY_UPDATE));
            pb::bytes(&mut d, 6, &self.profile_key());
            pb::num(&mut d, 7, ts);
            content::add_timer(&mut d, self.chat_timer(&aci));
            if let Err(e) = self.send_data(&aci, &d, ts).await {
                log::info!("signal: profile not shared: {e}");
            }
        }
        self.sync_to_phone(14, &request_response(portal, MRR_ACCEPT)).await;
        self.storage_try(portal, &[Change::Whitelisted(true)]).await;
        if let Some(room) = self.room_of_portal(portal) {
            self.inbox.set_request(&room, false);
        }
        Ok(())
    }

    /// Opens (making it if needed) the one-to-one chat with someone: by their Signal ID (the
    /// app's "@signal_<id>:…", "PNI:<uuid>" or the bare UUID), or by the phone number of a
    /// person known here (contacts synced from the phone, people written with). Numbers of
    /// people not known here would need Signal's contact discovery service, not done yet.
    pub fn start_chat(&self, who: &str) -> Res<String> {
        let who = who.trim();
        let id = who.strip_prefix("@signal_").and_then(|r| r.split(':').next()).unwrap_or(who);
        let id = match id.strip_prefix("PNI_") {
            Some(u) => format!("PNI:{u}"),
            None => id.to_string(),
        };
        let peer = if let Some(sid) = super::zkgroup::ServiceId::parse(&id) {
            sid.text()
        } else {
            let digits: String = who.trim_start_matches("tel:").chars().filter(char::is_ascii_digit).collect();
            if digits.len() < 5 {
                return Err("This isn't a Signal user.".into());
            }
            self.store
                .contacts()
                .into_iter()
                .find(|(_, c)| c["number"].as_str().is_some_and(|n| n.chars().filter(char::is_ascii_digit).collect::<String>() == digits))
                .map(|(aci, _)| aci)
                .ok_or("This number isn't one of your Signal contacts.")?
        };
        // Our own ID opens Note to Self, as on the phone.
        self.dm_room(&peer).ok_or_else(|| "Signal isn't connected right now.".to_string())
    }

    /// A chat's newest messages (author, sent time), as a deletion of it points at them.
    pub fn newest_of(&self, room: &str) -> Vec<(String, u64)> {
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare(
            "SELECT m.remote_id FROM rs_message m JOIN event e ON e.event_id=m.event_id WHERE m.room_id=? AND m.remote_id NOT LIKE '%/%' ORDER BY e.ts DESC LIMIT 5",
        ) else {
            return vec![];
        };
        st.query_map([room], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().filter_map(|id| split_id(&id)).collect()).unwrap_or_default()
    }

    /// Deletes a chat for the user only: a message request declined (the phone deletes it
    /// too), or a chat deleted (DeleteForMe: the phone deletes it up to the same messages).
    pub async fn delete_chat(&self, portal: &str, request: bool, newest: &[(String, u64)]) -> Res<()> {
        if request {
            self.sync_to_phone(14, &request_response(portal, MRR_DELETE)).await;
        } else if !newest.is_empty() {
            self.sync_to_phone(22, &delete_conversation(portal, newest)).await;
        }
        Ok(())
    }

    /// Messages deleted for the user only: on the phone too.
    pub async fn delete_for_me(&self, portal: &str, remote_ids: &[String]) -> Res<()> {
        let ids: Vec<(String, u64)> = remote_ids.iter().filter_map(|id| split_id(id)).collect();
        if !ids.is_empty() {
            self.sync_to_phone(22, &delete_messages(portal, &ids)).await;
        }
        Ok(())
    }

    // ---- Blocking ----

    /// Blocks or unblocks a person or a group: on the phone's block list (and the storage
    /// service), a message request answered so.
    pub async fn set_blocked(&self, portal: &str, block: bool) -> Res<()> {
        let mut v: serde_json::Value = self.store.get("blocked").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| json!({}));
        let mut acis: Vec<String> = v["acis"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        let mut groups: Vec<String> = v["groups"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        let (list, item) = match target(portal) {
            Target::Person(aci) => {
                let mut c = self.store.contact(&aci);
                if c.is_null() {
                    c = json!({});
                }
                c["blocked"] = json!(block);
                if block {
                    c["accepted"] = json!(false);
                }
                self.store.set_contact(&aci, &c);
                (&mut acis, aci)
            }
            Target::Group(g) => (&mut groups, g.trim_start_matches("group:").to_string()),
        };
        list.retain(|x| *x != item);
        if block {
            list.push(item);
        }
        v["acis"] = json!(acis);
        v["groups"] = json!(groups);
        self.store.put("blocked", v.to_string().as_bytes());
        let room = self.room_of_portal(portal);
        if block && room.as_deref().is_some_and(|r| self.inbox.is_request(r)) {
            self.sync_to_phone(14, &request_response(portal, MRR_BLOCK)).await;
        }
        let group_ids: Vec<Vec<u8>> = groups.iter().map(|g| unb64(g)).collect();
        self.sync_to_phone(6, &blocked_list(&acis, &group_ids)).await;
        let mut changes = vec![Change::Blocked(block)];
        if block {
            changes.push(Change::Whitelisted(false));
        }
        self.storage_try(portal, &changes).await;
        if let Some(room) = room {
            self.inbox.set_request(&room, false);
            self.set_blocked_here(&room, block);
        }
        Ok(())
    }

    // ---- Mentions ----

    /// A text mentioning people (`mentions`: "@Name" as written, with the person's user ID).
    pub async fn send_text_mentioning(&self, portal: &str, text: &str, reply: Option<(String, String)>, mentions: &[(String, String)]) -> Res<String> {
        let list: Vec<(String, String)> = mentions.iter().filter_map(|(name, uid)| Some((name.clone(), aci_of_user(uid)?))).collect();
        if list.is_empty() {
            return self.send_text(portal, text, reply).await;
        }
        let (body, ranges) = with_mentions(text, &list);
        self.send_text_ranges(portal, &body, ranges, reply).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::Inbox;

    #[test]
    fn mentions_and_sync_messages() {
        let aci = "11111111-1111-1111-1111-111111111111";
        assert_eq!(aci_of_user(&Inbox::user_id(NET, aci)).as_deref(), Some(aci));
        assert_eq!(aci_of_user("@whatsapp_123:omni.local"), None);
        let (body, ranges) = with_mentions("hi @Ana Lopez, *look*", &[("Ana Lopez".into(), aci.into())]);
        assert_eq!(body, "hi \u{FFFC}, look");
        let m = ranges.iter().find(|r| !r.mention.is_empty()).unwrap();
        assert_eq!((m.start, m.length, m.mention.as_str()), (3, 1, aci));
        let b = ranges.iter().find(|r| r.style == 1).unwrap();
        assert_eq!(&body.encode_utf16().collect::<Vec<_>>()[b.start as usize..(b.start + b.length) as usize], &"look".encode_utf16().collect::<Vec<_>>()[..]);
        // The rendering gives the name back.
        let (plain, _) = content::render(&body, &ranges, &|_| "Ana Lopez".into());
        assert_eq!(plain, "hi @Ana Lopez, look");

        let r = request_response(aci, MRR_ACCEPT);
        let m = pb::Msg::parse(&r);
        assert_eq!((m.bytes(5).len(), m.num(4)), (16, 1));
        let d = delete_messages(aci, &[(aci.into(), 42)]);
        let s = content::parse_sync(&{
            let mut sm = Vec::new();
            pb::bytes(&mut sm, 22, &d);
            sm
        });
        let dfm = s.delete_for_me.unwrap();
        assert_eq!(dfm.messages[0].0.aci, aci);
        assert_eq!(dfm.messages[0].1, vec![(aci.to_string(), 42)]);
        let d = delete_conversation("group:AAEC", &[(aci.into(), 7)]);
        let s = content::parse_sync(&{
            let mut sm = Vec::new();
            pb::bytes(&mut sm, 22, &d);
            sm
        });
        let dfm = s.delete_for_me.unwrap();
        assert_eq!((dfm.chats[0].0.group_id.clone(), dfm.chats[0].1.clone()), (vec![0, 1, 2], vec![(aci.to_string(), 7)]));
        let b = blocked_list(&[aci.into()], &[vec![9; 32]]);
        let s = content::parse_sync(&{
            let mut sm = Vec::new();
            pb::bytes(&mut sm, 6, &b);
            sm
        });
        assert_eq!(s.blocked.unwrap(), content::Blocked { acis: vec![aci.into()], groups: vec![vec![9; 32]] });
    }

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    #[test]
    fn several_accounts_each_with_its_own_store() {
        use crate::signal::store::Account;
        let dir = std::env::temp_dir().join(format!("omnicore-sgmulti-{}", crate::engine::session_id()));
        let open = || crate::engine::Engine::open(dir.to_string_lossy().into(), std::sync::Arc::new(Quiet)).unwrap();
        let (a, b) = ("11111111-1111-1111-1111-111111111111", "22222222-2222-2222-2222-222222222222");
        let e = open();
        // The first account in signal.sqlite, as before; a second one in signal-1.sqlite.
        e.sg.main().store.set_account(&Account { aci: a.into(), device_id: 2, ..Default::default() });
        let second = e.sg.free();
        assert_eq!(second.slot, 1);
        assert!(!second.paired(), "a new slot doesn't see the first account's store");
        second.store.set_account(&Account { aci: b.into(), device_id: 3, ..Default::default() });
        assert!(dir.join("signal.sqlite").exists() && dir.join("signal-1.sqlite").exists());
        // Someone both accounts talk to: one chat each, each answered from its own account.
        let peer = "33333333-3333-3333-3333-333333333333";
        let (ra, _) = e.inbox.room_for(NET, a, peer, true, "Ana");
        let (rb, _) = e.inbox.room_for(NET, b, peer, true, "Ana");
        assert_ne!(ra, rb);
        assert_eq!(e.sg_of(&ra).me().as_deref(), Some(a));
        assert_eq!(e.sg_of(&rb).me().as_deref(), Some(b));
        // The same account linked twice: the copy is unlinked and its slot forgotten.
        let again = e.sg.free();
        again.store.set_account(&Account { aci: b.into(), device_id: 4, ..Default::default() });
        assert!(e.finish_login(NET, again.slot).is_err());
        assert!(!again.paired());
        assert_eq!(e.sg.paired().len(), 2);
        drop(e);

        let e = open();
        assert_eq!(e.sg.paired().len(), 2);
        // Logging out the second one leaves the first, its store and its chats.
        e.logout(NET.into(), b.into()).unwrap();
        assert_eq!(e.sg.paired().len(), 1);
        assert_eq!(e.sg.main().me().as_deref(), Some(a));
        assert!(e.inbox.portal(&rb).is_none());
        assert!(e.inbox.portal(&ra).is_some());
        assert_eq!(e.inbox.setting("slots.signal").as_deref(), Some("0"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn requests_and_disappearing_messages_here() {
        use crate::inbox::NewMessage;
        let dir = std::env::temp_dir().join(format!("omnicore-sgact-{}", crate::inbox::now_ms()));
        let e = crate::engine::Engine::open(dir.to_string_lossy().into(), std::sync::Arc::new(Quiet)).unwrap();
        let sg = e.sg.main();
        let (stranger, friend) = ("22222222-2222-2222-2222-222222222222", "33333333-3333-3333-3333-333333333333");
        let (r1, _) = e.inbox.room_for(NET, "me", stranger, true, "");
        let (r2, _) = e.inbox.room_for(NET, "me", friend, true, "Ana");
        sg.store.set_contact(friend, &json!({ "name": "Ana" }));
        // Before the storage service is read, nobody is a request.
        sg.maybe_request(&r1, stranger);
        assert!(!e.inbox.is_request(&r1));
        Local(&sg.store).set_manifest(&crate::signal::storage::Manifest { version: 3, ..Default::default() });
        sg.maybe_request(&r1, stranger);
        sg.maybe_request(&r2, friend);
        assert!(e.inbox.is_request(&r1));
        assert!(!e.inbox.is_request(&r2));
        // Theirs disappears once read, 1 s after.
        let id = crate::signal::recv::msg_id(friend, 1000);
        e.inbox.add_message(NET, NewMessage { room: &r2, remote_id: &id, remote_sender: friend, mine: false, ts: 1000, content: json!({ "msgtype": "m.text", "body": "hi" }), status: "", live: false });
        sg.note_expiring(&r2, &id, 1, false, 1000, 0);
        sg.sweep_expired();
        assert!(e.inbox.event_of(&r2, &id).is_some());
        sg.read_until(&r2, 2000);
        std::thread::sleep(std::time::Duration::from_millis(1100));
        sg.sweep_expired();
        assert!(e.inbox.event_of(&r2, &id).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
