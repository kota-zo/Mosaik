//! What the phone syncs to its linked devices besides messages: its settings (read receipts,
//! typing, link previews), its block list, the account's keys, "read the storage service
//! again", answers to message requests, view-once media opened, what was deleted for the user
//! only, and the sticker packs installed. Applied here as the phone did it.

use rusqlite::params;
use serde_json::{Value, json};

use super::content::{self, ConversationId, Sync};
use super::recv::{group_portal, msg_id};
use super::store::{Ident, Kind, b64};
use super::{NET, Signal, storage};

/// MessageRequestResponse types.
pub const MRR_ACCEPT: u64 = 1;
pub const MRR_DELETE: u64 = 2;
pub const MRR_BLOCK: u64 = 3;
pub const MRR_BLOCK_AND_DELETE: u64 = 4;
pub const MRR_SPAM: u64 = 5;
pub const MRR_BLOCK_AND_SPAM: u64 = 6;

impl Signal {
    pub(super) async fn apply_settings_sync(&self, s: &Sync, ts: u64) {
        if let Some(c) = &s.configuration {
            if let Some(mut a) = self.store.account()
                && a.read_receipts != c.read_receipts {
                    a.read_receipts = c.read_receipts;
                    self.store.set_account(&a);
                }
            self.store.put("cfg.typing", if c.typing_indicators { b"1" } else { b"0" });
            self.store.put("cfg.previews", if c.link_previews { b"1" } else { b"0" });
        }
        if let Some(pool) = s.keys.as_ref().filter(|p| storage::master_key_from_pool(p).is_some())
            && let Some(mut a) = self.store.account()
            && a.account_entropy_pool != *pool {
                a.account_entropy_pool = pool.clone();
                self.store.set_account(&a);
                // A new key: everything read again with it.
                self.store.put("st.manifest", b"{}");
                self.queue_storage_sync();
            }
        // 2: the storage service changed.
        if s.fetch_latest == Some(2) {
            self.queue_storage_sync();
        }
        if let Some(b) = &s.blocked {
            self.apply_block_list(b);
        }
        if let Some((aci, group_id, kind)) = &s.message_request {
            self.apply_request_answer(aci, group_id, *kind);
        }
        for (author, ts) in &s.view_once_open {
            self.view_once_opened_elsewhere(author, *ts);
        }
        if let Some(d) = &s.delete_for_me {
            self.apply_delete_for_me(d, ts);
        }
        for (id, key, installed) in &s.sticker_packs {
            if *installed {
                self.want_sticker_pack(id, key);
            }
        }
    }

    /// A chat a DeleteForMe or message request points at, when it is here.
    /// The phone changed our number: its sync message carries the new phone-number identity
    /// and its pre-keys (the envelope says the new PNI). We take them, forget the group
    /// credentials (they name the old PNI) and upload one-time pre-keys for the new identity.
    pub(super) fn change_number(&self, pni: &str, pc: &content::PniChange) {
        let Some(mut a) = self.store.account() else { return };
        let (Some(reg), Some(number)) = (pc.registration_id, pc.number.clone()) else {
            log::warn!("signal: number change without its keys, ignored");
            return;
        };
        if pni.is_empty() || pc.identity_private.len() != 32 || pc.identity_public.is_empty() || pc.signed_prekey.is_none() {
            log::warn!("signal: number change without its keys, ignored");
            return;
        }
        if pni == a.pni && reg == a.pni_registration_id {
            return;
        }
        let saved = pc.signed_prekey.iter().try_for_each(|(id, key)| self.store.put_prekey(Ident::Pni, Kind::Signed, *id, key, false));
        let saved = saved.and_then(|_| pc.kyber_prekey.iter().try_for_each(|(id, key)| self.store.put_prekey(Ident::Pni, Kind::Kyber, *id, key, true)));
        if let Err(e) = saved {
            log::warn!("signal: number change not saved: {e}");
            return;
        }
        log::info!("signal: our number changed (new phone-number identity)");
        a.pni = pni.to_string();
        a.pni_private = b64(&pc.identity_private);
        a.pni_public = b64(&pc.identity_public);
        a.pni_registration_id = reg;
        a.number = number;
        self.store.set_account(&a);
        self.store.put("group_auth", b"{}");
        self.changed();
        let me = self.clone();
        let private = pc.identity_private.clone();
        tokio::spawn(async move {
            let Ok(conn) = me.conn() else { return };
            let refill = async {
                let key = super::crypto::private_key(&private)?;
                super::keys::refill(&conn, &me.store, Ident::Pni, &key).await
            };
            if let Err(e) = refill.await {
                log::warn!("signal: pre-keys for the new number: {e}");
            }
        });
    }

    fn room_of_conversation(&self, c: &ConversationId) -> Option<String> {
        if !c.group_id.is_empty() {
            self.room_of_portal(&group_portal(&c.group_id))
        } else if !c.aci.is_empty() {
            self.room_of_portal(&c.aci)
        } else {
            None
        }
    }

    /// The phone's whole block list: chats here blocked (or no more) as there.
    fn apply_block_list(&self, b: &content::Blocked) {
        self.store.put("blocked", json!({ "acis": b.acis, "groups": b.groups.iter().map(|g| b64(g)).collect::<Vec<_>>() }).to_string().as_bytes());
        let Some(me) = self.me() else { return };
        let rooms: Vec<(String, String)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare("SELECT room_id, portal_id FROM room WHERE network=? AND login_id=?") else { return };
            st.query_map(params![NET, me], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
        };
        let groups: Vec<String> = b.groups.iter().map(|g| group_portal(g)).collect();
        for (room, portal) in rooms {
            let blocked = b.acis.contains(&portal) || groups.contains(&portal);
            self.set_blocked_here(&room, blocked);
        }
    }

    /// Whether the chat shows as blocked here (its info offers to unblock).
    pub(super) fn set_blocked_here(&self, room: &str, blocked: bool) {
        let key = format!("blocked.{room}");
        if (self.inbox.setting(&key).as_deref() == Some("1")) != blocked {
            self.inbox.set_setting(&key, if blocked { "1" } else { "" });
            self.inbox.emit("room", room, "", NET, None);
        }
    }

    /// Whether a person is on the phone's block list.
    pub(super) fn is_blocked(&self, aci: &str) -> bool {
        let v: serde_json::Value = self.store.get("blocked").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        v["acis"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(aci))) || self.store.contact(aci)["blocked"].as_bool() == Some(true)
    }

    /// A message request answered on the phone.
    fn apply_request_answer(&self, aci: &str, group_id: &[u8], kind: u64) {
        let c = ConversationId { aci: aci.to_string(), group_id: group_id.to_vec() };
        let Some(room) = self.room_of_conversation(&c) else { return };
        if !aci.is_empty() {
            let mut k = self.store.contact(aci);
            if k.is_null() {
                k = json!({});
            }
            k["accepted"] = json!(kind == MRR_ACCEPT);
            if matches!(kind, MRR_BLOCK | MRR_BLOCK_AND_DELETE | MRR_BLOCK_AND_SPAM) {
                k["blocked"] = json!(true);
            } else if kind == MRR_ACCEPT {
                k["blocked"] = json!(false);
            }
            self.store.set_contact(aci, &k);
        }
        self.inbox.set_request(&room, false);
        match kind {
            MRR_ACCEPT => self.set_blocked_here(&room, false),
            MRR_BLOCK => self.set_blocked_here(&room, true),
            MRR_DELETE | MRR_SPAM => self.clear_chat(&room),
            MRR_BLOCK_AND_DELETE | MRR_BLOCK_AND_SPAM => {
                self.set_blocked_here(&room, true);
                self.clear_chat(&room);
            }
            _ => {}
        }
    }

    /// A chat's messages gone from here, and the chat out of the list until a new message.
    pub(super) fn clear_chat(&self, room: &str) {
        self.remove_messages(room, None);
        let _ = self.inbox.db().execute("DELETE FROM setting WHERE key=?", [format!("listed.{room}")]);
        self.inbox.emit("room", room, "", NET, None);
    }

    /// Removes a chat's messages (those up to `upto` ms, or all), their reactions and files.
    pub(super) fn remove_messages(&self, room: &str, upto: Option<i64>) {
        let upto = upto.unwrap_or(i64::MAX);
        let files: Vec<String> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare("SELECT COALESCE(json_extract(content, '$.url'), '') FROM event WHERE room_id=?1 AND state_key IS NULL AND ts<=?2") else { return };
            st.query_map(params![room, upto], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().filter(|u| !u.is_empty()).collect()).unwrap_or_default()
        };
        for f in files {
            if let Some(path) = self.inbox.media_file(&f) {
                let _ = std::fs::remove_file(path);
            }
        }
        let db = self.inbox.db();
        // All or nothing: a failed step rolls the others back (the transaction is dropped).
        let removed = db.unchecked_transaction().and_then(|tx| {
            tx.execute("DELETE FROM reaction WHERE room_id=?1 AND target IN (SELECT event_id FROM event WHERE room_id=?1 AND state_key IS NULL AND ts<=?2)", params![room, upto])?;
            tx.execute("DELETE FROM rs_message WHERE room_id=?1 AND event_id IN (SELECT event_id FROM event WHERE room_id=?1 AND state_key IS NULL AND ts<=?2)", params![room, upto])?;
            tx.execute("DELETE FROM event WHERE room_id=?1 AND state_key IS NULL AND ts<=?2", params![room, upto])?;
            tx.execute(
                "UPDATE room SET last_event=COALESCE((SELECT event_id FROM event WHERE room_id=?1 AND state_key IS NULL ORDER BY ts DESC LIMIT 1), ''),
                     last_ts=COALESCE((SELECT MAX(ts) FROM event WHERE room_id=?1 AND state_key IS NULL), 0),
                     unread=MIN(unread, (SELECT COUNT(*) FROM event WHERE room_id=?1 AND state_key IS NULL AND sender<>?2)),
                     marked_unread=0
                 WHERE room_id=?1",
                params![room, crate::inbox::ME],
            )?;
            tx.commit()
        });
        drop(db);
        if let Err(e) = removed {
            log::warn!("signal: a chat's messages couldn't be removed: {e}");
        }
        self.inbox.emit("hidden", room, "", NET, None);
        self.inbox.emit("room", room, "", NET, None);
    }

    /// One message gone from here (all its parts: an album's photos too), with its files.
    /// False when it couldn't be removed (its disappearing timer then stays, to try again).
    pub(super) fn remove_message(&self, room: &str, id: &str) -> bool {
        let events: Vec<(String, String)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT m.event_id, COALESCE(json_extract(e.content, '$.url'), '') FROM rs_message m JOIN event e ON e.event_id=m.event_id
                 WHERE m.room_id=?1 AND (m.remote_id=?2 OR m.remote_id LIKE ?2 || '/%')",
            ) else { return false };
            let Ok(rows) = st.query_map(params![room, id], |r| Ok((r.get(0)?, r.get(1)?))) else { return false };
            rows.flatten().collect()
        };
        if events.is_empty() {
            return true;
        }
        let mut gone = true;
        for (ev, url) in &events {
            let db = self.inbox.db();
            let removed = db.unchecked_transaction().and_then(|tx| {
                tx.execute("DELETE FROM reaction WHERE target=?", [ev])?;
                tx.execute("DELETE FROM rs_message WHERE event_id=?", [ev])?;
                tx.execute("DELETE FROM event WHERE event_id=?", [ev])?;
                tx.commit()
            });
            drop(db);
            match removed {
                Ok(()) => {
                    if !url.is_empty()
                        && let Some(path) = self.inbox.media_file(url) {
                            let _ = std::fs::remove_file(path);
                        }
                }
                Err(e) => {
                    log::warn!("signal: a message couldn't be removed: {e}");
                    gone = false;
                }
            }
        }
        let _ = self.inbox.db().execute(
            "UPDATE room SET last_event=COALESCE((SELECT event_id FROM event WHERE room_id=?1 AND state_key IS NULL AND redacted=0 ORDER BY ts DESC LIMIT 1), '')
             WHERE room_id=?1 AND last_event NOT IN (SELECT event_id FROM event WHERE room_id=?1)",
            [room],
        );
        self.inbox.emit("hidden", room, &events[0].0, NET, None);
        self.inbox.emit("room", room, "", NET, None);
        gone
    }

    /// Deleted on the phone for the user only: here too. `ts`: when the phone said so.
    pub(super) fn apply_delete_for_me(&self, d: &content::DeleteForMe, ts: u64) {
        for (conv, messages) in &d.messages {
            let Some(room) = self.room_of_conversation(conv) else { continue };
            for (author, ts) in messages {
                self.remove_message(&room, &msg_id(author, *ts));
            }
        }
        for (conv, newest) in &d.chats {
            let Some(room) = self.room_of_conversation(conv) else { continue };
            // Up to the newest message the phone had: newer ones came after the deletion and
            // stay (a delayed or replayed delete never takes them). Without a list, up to when
            // the phone deleted it.
            let upto = newest.iter().map(|(_, t)| *t).max().unwrap_or(ts);
            if upto == 0 {
                continue;
            }
            self.remove_messages(&room, Some(upto as i64));
            let left: i64 = self.inbox.db().query_row("SELECT COUNT(*) FROM event WHERE room_id=? AND state_key IS NULL", [&room], |r| r.get(0)).unwrap_or(0);
            if left == 0 {
                self.clear_chat(&room);
            }
        }
        for del in &d.attachments {
            let Some(room) = self.room_of_conversation(&del.conversation) else { continue };
            let (author, ts) = &del.message;
            let id = msg_id(author, *ts);
            // An album is one event per file (`id`, `id/1`, …): the file goes by its own identity,
            // never by position.
            let rows: Vec<(String, String)> = {
                let db = self.inbox.db();
                let Ok(mut st) = db.prepare(
                    "SELECT m.remote_id, COALESCE(json_extract(e.content, '$.url'), '') FROM rs_message m JOIN event e ON e.event_id=m.event_id \
                     WHERE m.room_id=?1 AND (m.remote_id=?2 OR m.remote_id LIKE ?2 || '/%')",
                ) else {
                    continue;
                };
                st.query_map(params![room, id], |r| Ok((r.get(0)?, r.get(1)?))).map(|r| r.flatten().collect()).unwrap_or_default()
            };
            let sources: Vec<(String, String, Value)> =
                rows.into_iter().map(|(rid, url)| { let s = self.inbox.media_source(&url).map(|(_, s)| s).unwrap_or(Value::Null); (rid, url, s) }).collect();
            let Some((rid, url)) = attachment_to_delete(del, &sources) else {
                log::info!("signal: an attachment delete matched no single file of {id}");
                continue;
            };
            // The file goes; a caption stays as text.
            if let Some(path) = self.inbox.media_file(&url) {
                let _ = std::fs::remove_file(path);
            }
            self.inbox.update_content(&room, &rid, |c| {
                let caption = c["filename"].as_str().map(|f| c["body"].as_str() != Some(f)).unwrap_or(false);
                let body = if caption { c["body"].as_str().unwrap_or_default().to_string() } else { String::new() };
                *c = if body.is_empty() { json!({ "msgtype": "m.notice", "body": "Attachment deleted", "com.omnichat.unsupported": true }) } else { json!({ "msgtype": "m.text", "body": body }) };
                true
            });
        }
    }
}

/// Which of a message's files (remote ID, media URI, download source) a delete names: by the
/// sender's attachment ID, else by digest or file hash. Without any of them, only a message with
/// a single file; nothing when it can't be told.
fn attachment_to_delete(d: &content::AttachmentDelete, files: &[(String, String, Value)]) -> Option<(String, String)> {
    let by = |key: &str, want: &[u8]| -> Option<(String, String)> {
        if want.is_empty() {
            return None;
        }
        let want = b64(want);
        let mut hit = files.iter().filter(|(_, _, s)| s[key].as_str() == Some(want.as_str()));
        let first = hit.next()?;
        hit.next().is_none().then(|| (first.0.clone(), first.1.clone()))
    };
    if !d.client_uuid.is_empty() || !d.digest.is_empty() || !d.plaintext_hash.is_empty() {
        return by("cu", &d.client_uuid).or_else(|| by("digest", &d.digest)).or_else(|| by("ph", &d.plaintext_hash));
    }
    match files {
        [(rid, url, _)] => Some((rid.clone(), url.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(rid: &str, cu: &[u8], digest: &[u8]) -> (String, String, Value) {
        (rid.into(), format!("mxc://x/{rid}"), json!({ "cu": b64(cu), "digest": b64(digest) }))
    }

    /// Deleting the second photo of an album takes that one, not the first.
    #[test]
    fn an_album_attachment_delete_takes_its_own_file() {
        let album = [file("m", b"u0", b"d0"), file("m/1", b"u1", b"d1"), file("m/2", b"u2", b"d2")];
        let del = |cu: &[u8], digest: &[u8]| content::AttachmentDelete { client_uuid: cu.to_vec(), digest: digest.to_vec(), ..Default::default() };
        assert_eq!(attachment_to_delete(&del(b"u1", b""), &album).map(|r| r.0).as_deref(), Some("m/1"));
        assert_eq!(attachment_to_delete(&del(b"", b"d2"), &album).map(|r| r.0).as_deref(), Some("m/2"));
        // An unknown ID falls back on the digest; nothing known matches nothing.
        assert_eq!(attachment_to_delete(&del(b"zz", b"d1"), &album).map(|r| r.0).as_deref(), Some("m/1"));
        assert_eq!(attachment_to_delete(&del(b"zz", b"zz"), &album), None);
        // No identity at all: only a single file can be meant.
        assert_eq!(attachment_to_delete(&del(b"", b""), &album), None);
        assert_eq!(attachment_to_delete(&del(b"", b""), &album[..1]).map(|r| r.0).as_deref(), Some("m"));
    }
}
