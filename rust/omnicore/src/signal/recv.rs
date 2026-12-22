//! Receiving: each envelope the chat server delivers is opened (sealed sender, then the 1:1
//! session or the group's sender key), and what it says goes into the inbox: messages with
//! their attachments, reactions, edits, deletions, receipts, typing, and what the user's phone
//! syncs to its linked devices (messages it sent, what was read, the contact list).
//!
//! A message's ID here is "<author ACI>:<sent time in ms>", the pair Signal itself uses to
//! point at a message (replies, reactions, edits, receipts).

use serde_json::{Value, json};
use wacore::libsignal::protocol::KeyPair;

use super::content::{self, Attachment, Content, Data, Envelope};
use super::crypto::{self, Res};
use super::session::{self, LocalKeys, Record};
use super::store::{Ident, NOT_SAVED, b64, unb64};
use super::{NET, Signal, retry, sealed, senderkey, zk};
use crate::inbox::{Inbox, NewMessage};

/// What the chat with a person says when their identity key changed (translated by the app).
pub const SAFETY_NUMBER_CHANGED: &str = "Safety number changed";

/// A message's ID in the inbox.
pub fn msg_id(author: &str, ts: u64) -> String {
    format!("{author}:{ts}")
}

/// Where a peer device's session is kept (sessions with our PNI identity apart).
pub fn addr(ident: Ident, peer: &str, device: u32) -> String {
    match ident {
        Ident::Aci => format!("{peer}.{device}"),
        Ident::Pni => format!("pni/{peer}.{device}"),
    }
}

/// An opened envelope: who sent it (ACI, device) and the Content's bytes.
pub struct Opened {
    pub sender: String,
    pub device: u32,
    pub content: Vec<u8>,
    /// The one-time pre-keys its session used (forgotten once handled).
    pub used: Option<(Ident, session::Used)>,
    /// Sent unencrypted: only a request to send a message again may come that way.
    pub plaintext: bool,
}

/// Why an envelope didn't open, and the request to send back for it, when there is one.
pub struct Unopened {
    pub error: String,
    pub ask: Option<retry::Ask>,
}

impl Unopened {
    fn asking(error: String, ask: retry::Ask) -> Unopened {
        Unopened { error, ask: Some(ask) }
    }
}

impl From<String> for Unopened {
    fn from(error: String) -> Unopened {
        Unopened { error, ask: None }
    }
}

impl Signal {
    pub(super) fn identity(&self, ident: Ident) -> Res<KeyPair> {
        let a = self.store.account().ok_or("not linked")?;
        let private = match ident {
            Ident::Aci => a.aci_private,
            Ident::Pni => a.pni_private,
        };
        session::identity_keypair(&unb64(&private))
    }

    fn registration_id(&self, ident: Ident) -> u32 {
        self.store.account().map(|a| if ident == Ident::Pni { a.pni_registration_id } else { a.aci_registration_id }).unwrap_or(0)
    }

    /// Decrypts a 1:1 message (PreKeySignalMessage or SignalMessage) from a peer device.
    /// `certified`: the identity key the server's certificate gives the sender (sealed
    /// sender), which the session that opens the message must have.
    fn decrypt_session(&self, ident: Ident, sender: &str, device: u32, prekey: bool, body: &[u8], certified: Option<&[u8]>) -> Res<(Vec<u8>, Option<(Ident, session::Used)>)> {
        let id = self.identity(ident)?;
        let a = addr(ident, sender, device);
        let _held = self.session_lock();
        let mut rec = Record::load(&self.store, &a);
        let (plain, used) = if prekey {
            let keys = LocalKeys { store: &self.store, ident, identity: &id, registration_id: self.registration_id(ident) };
            let (plain, used, _) = session::decrypt_prekey(&mut rec, &keys, body)?;
            (plain, Some((ident, used)))
        } else {
            (session::decrypt(&mut rec, body)?, None)
        };
        // The session that opened it is the record's current one now.
        let identity = rec.current.as_ref().map(|s| s.remote_identity.clone()).unwrap_or_default();
        if let Some(c) = certified
            && !crypto::ct_eq(c, &identity) {
                return Err("sealed message: its session's identity isn't the one in the sender's certificate".into());
            }
        if prekey {
            self.note_identity(sender, &identity)?;
        }
        rec.save(&self.store, &a)?;
        Ok((plain, used))
    }

    /// A peer's identity key, as a new session with one of their devices names it. A changed
    /// one (Signal reinstalled, or a new phone) is kept, as Signal's apps do for people not
    /// marked verified, and the chat says the safety number changed. Sessions with their
    /// other devices that still use the old key end: they can't be theirs anymore, and
    /// nothing goes on being sent to a key that isn't the one recorded. Called with the
    /// session lock held.
    pub(super) fn note_identity(&self, peer: &str, key: &[u8]) -> Res<()> {
        if !self.store.set_identity(peer, key)? {
            return Ok(());
        }
        log::info!("signal: a contact's safety number changed");
        for d in self.store.session_devices(peer) {
            let at = addr(Ident::Aci, peer, d);
            if Record::load(&self.store, &at).current.is_some_and(|s| s.remote_identity != key) {
                self.store.remove_session(&at);
            }
        }
        if self.me().as_deref() != Some(peer) {
            self.safety_number_changed(peer);
        }
        Ok(())
    }

    /// Shown in the chat with a person whose identity key changed, as Signal's apps do.
    fn safety_number_changed(&self, peer: &str) {
        let Some(room) = self.dm_room(peer) else { return };
        let ts = crate::inbox::now_ms();
        let id = format!("safety:{peer}:{ts}");
        let content = json!({ "msgtype": "m.notice", "body": SAFETY_NUMBER_CHANGED, "com.omnichat.unsupported": true, "com.omnichat.safety_number": true });
        self.inbox.add_message(NET, NewMessage { room: &room, remote_id: &id, remote_sender: peer, mine: false, ts, content, status: "sent", live: false });
        self.inbox.emit("room", &room, "", NET, None);
    }

    /// The registration ID our session with a peer device remembers (0 when there is none).
    fn known_registration(&self, ident: Ident, sender: &str, device: u32) -> u32 {
        Record::load(&self.store, &addr(ident, sender, device)).remote_registration_id()
    }

    /// Opens an envelope; None for envelopes without a message (or not for us). When a message
    /// from a known device doesn't open, the error carries the request to send back for it.
    pub(super) fn open(&self, env: &Envelope) -> Result<Option<Opened>, Unopened> {
        let ident = if env.destination.starts_with("PNI:") { Ident::Pni } else { Ident::Aci };
        let ts = env.timestamp;
        // `done`: plaintext content, already without its marker and padding.
        let (sender, device, plain, used, done) = match env.kind {
            content::ENV_PREKEY | content::ENV_DOUBLE_RATCHET => {
                let prekey = env.kind == content::ENV_PREKEY;
                let (p, used) = self.decrypt_session(ident, &env.source, env.source_device, prekey, &env.content, None).map_err(|e| {
                    let known = self.known_registration(ident, &env.source, env.source_device);
                    Unopened::asking(e, retry::Ask::session(&env.source, env.source_device, ts, prekey, &env.content, known))
                })?;
                (env.source.clone(), env.source_device, p, used, false)
            }
            content::ENV_SEALED => {
                let id = self.identity(Ident::Aci)?;
                let u = sealed::open(&id, &env.content, &sealed::trust_roots(), env.server_timestamp)?;
                let known = || self.known_registration(Ident::Aci, &u.sender, u.device);
                let (p, used, done) = match u.kind {
                    sealed::TYPE_PREKEY | sealed::TYPE_MESSAGE => {
                        let prekey = u.kind == sealed::TYPE_PREKEY;
                        let (p, used) = self
                            .decrypt_session(Ident::Aci, &u.sender, u.device, prekey, &u.content, Some(&u.identity))
                            .map_err(|e| Unopened::asking(e, retry::Ask::session(&u.sender, u.device, ts, prekey, &u.content, known())))?;
                        (p, used, false)
                    }
                    sealed::TYPE_SENDER_KEY => {
                        let p = senderkey::decrypt(&self.store, &u.sender, u.device, &u.content)
                            .map_err(|e| Unopened::asking(e, retry::Ask::group(&u.sender, u.device, ts, known())))?;
                        (p, None, false)
                    }
                    sealed::TYPE_PLAINTEXT => (plaintext(&u.content), None, true),
                    k => return Err(format!("sealed message type {k}").into()),
                };
                (u.sender, u.device, p, used, done)
            }
            content::ENV_PLAINTEXT => (env.source.clone(), env.source_device, plaintext(&env.content), None, true),
            _ => return Ok(None),
        };
        let content = if done { plain } else { crypto::unpad(&plain).map(<[u8]>::to_vec).unwrap_or(plain) };
        Ok(Some(Opened { sender, device, content, used, plaintext: done }))
    }

    /// One delivered envelope, handled; false when it should stay on the server (it couldn't
    /// be stored here: tried again on the next connection).
    pub(super) async fn handle_envelope(&self, body: &[u8]) -> bool {
        let env = content::parse_envelope(body);
        if env.kind == content::ENV_SERVER_RECEIPT {
            self.delivered(&env.source, &[env.timestamp], env.server_timestamp as i64);
            return true;
        }
        let opened = match self.open(&env) {
            Ok(Some(o)) => o,
            Ok(None) => return true,
            Err(u) if u.error.starts_with(NOT_SAVED) => {
                // Opened, but its keys couldn't be saved here: left on the server, opened again
                // on the next connection (nothing of it was shown).
                log::warn!("signal: a message stays on the server: {}", u.error);
                return false;
            }
            Err(u) => {
                // Acknowledged, so the queue moves on; the sender's device is asked to send it
                // again (with a new session, or its sender key first) when it can be.
                log::warn!("signal: couldn't open a message (type {}): {}", env.kind, u.error);
                if let Some(a) = u.ask.filter(|_| retry::worth_asking(&u.error)) {
                    let me = self.clone();
                    tokio::spawn(async move { me.ask_again(a).await });
                }
                return true;
            }
        };
        let me = self.me().unwrap_or_default();
        let ours = self.store.account().map(|a| a.device_id).unwrap_or(0);
        if opened.sender == me && opened.device == ours {
            return true;
        }
        let mut c = content::parse_content(&opened.content);
        if opened.plaintext {
            // The protocol sends only DecryptionErrorMessages in the clear: messages,
            // reactions or edits that come so are not taken.
            c = Content { decryption_error: c.decryption_error, ..Default::default() };
        }
        if opened.sender == me
            && let Some(pc) = c.sync.as_ref().and_then(|s| s.pni_change.as_ref()) {
                self.change_number(&env.updated_pni, pc);
            }
        let ts = if env.timestamp > 0 { env.timestamp } else { env.server_timestamp };
        self.apply(&opened.sender, opened.device, ts, env.server_timestamp, c).await;
        if let Some((ident, used)) = &opened.used
            && let Err(e) = session::forget_used(&self.store, *ident, used) {
                log::warn!("signal: a used pre-key couldn't be forgotten: {e}");
            }
        true
    }

    async fn apply(&self, sender: &str, device: u32, ts: u64, server_ts: u64, c: Content) {
        let me = self.me().unwrap_or_default();
        if !c.sender_key_distribution.is_empty()
            && let Err(e) = senderkey::process_distribution(&self.store, sender, device, &c.sender_key_distribution) {
                log::warn!("signal: sender key: {e}");
            }
        if let Some(d) = c.data {
            self.apply_data(sender, &d, if d.timestamp > 0 { d.timestamp } else { ts }, None, true).await;
        }
        if let Some((target, d)) = c.edit {
            self.apply_edit(sender, target, &d, None);
        }
        if let Some(r) = c.receipt {
            match r.kind {
                0 => self.delivered(sender, &r.timestamps, server_ts as i64),
                k => self.read_by(sender, &r.timestamps, k == 2, server_ts as i64),
            }
        }
        if let Some(t) = c.typing {
            let room = if t.group_id.is_empty() { self.dm_room(sender) } else { self.group_room_by_id(&t.group_id) };
            if let Some(room) = room {
                let timeout = if t.started { 15_000 } else { 0 };
                self.inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": Inbox::user_id(NET, sender), "timeout_ms": timeout, "type": "text" })));
            }
        }
        if let Some(note) = c.call_note.filter(|_| sender != me && !self.is_blocked(sender)) {
            let body = match note {
                content::CallNote::Ringing { video: false } => "Incoming call",
                content::CallNote::Ringing { video: true } => "Incoming video call",
                content::CallNote::Ended => "Call ended",
            };
            // A call rings on the phone (Mosaik can't answer it): said here, with a notification.
            self.call_line(sender, false, ts, body, matches!(note, content::CallNote::Ringing { .. }));
        }
        if let Some(s) = c.sync.filter(|_| sender == me) {
            self.apply_sync(s, ts).await;
        }
        if !c.decryption_error.is_empty() {
            self.peer_could_not_read(sender, device, &c.decryption_error);
        }
    }

    // ---- Rooms and names ----

    /// The name shown for a person: their name in the phone's contacts, else their profile's,
    /// else their number.
    pub(super) fn name_of(&self, aci: &str) -> String {
        let c = self.store.contact(aci);
        for k in ["name", "profile", "number"] {
            if let Some(n) = c[k].as_str().filter(|n| !n.is_empty()) {
                return n.to_string();
            }
        }
        String::new()
    }

    /// The one-to-one chat with a person, made on first sight.
    pub(super) fn dm_room(&self, peer: &str) -> Option<String> {
        let me = self.me()?;
        let name = self.name_of(peer);
        let (room, created) = self.inbox.room_for(NET, &me, peer, true, &name);
        if created || !name.is_empty() {
            let avatar = self.store.contact(peer)["avatar"].as_str().unwrap_or_default().to_string();
            self.inbox.set_member(&room, &Inbox::user_id(NET, peer), &name, &avatar);
        }
        if created && self.store.contact(peer)["profile"].as_str().is_none_or(str::is_empty) {
            self.want_profile(peer);
        }
        Some(room)
    }

    /// A group's chat, from its master key (made on first sight).
    pub(super) fn group_room(&self, master_key: &[u8], revision: u32) -> Option<String> {
        let me = self.me()?;
        let (gid, _) = zk::group_keys(master_key);
        let portal = group_portal(&gid);
        let g = self.store.group(&portal);
        let newer = g["revision"].as_u64().unwrap_or(0) < u64::from(revision);
        if g.is_null() || newer {
            let mut g = if g.is_null() { json!({}) } else { g };
            g["master"] = json!(b64(master_key));
            g["revision"] = json!(revision);
            self.store.set_group(&portal, &g);
        }
        // Its state from the group server: on first sight, and when a message says it changed.
        if newer || self.store.group(&portal)["fetched"].as_i64().unwrap_or(0) == 0 {
            self.refresh_group(&portal);
        }
        let title = self.store.group(&portal)["title"].as_str().unwrap_or_default().to_string();
        let (room, _) = self.inbox.room_for(NET, &me, &portal, false, if title.is_empty() { "Signal group" } else { &title });
        Some(room)
    }

    fn group_room_by_id(&self, gid: &[u8]) -> Option<String> {
        let me = self.me()?;
        let portal = group_portal(gid);
        if self.store.group(&portal).is_null() {
            return None;
        }
        Some(self.inbox.room_for(NET, &me, &portal, false, "").0)
    }

    /// The room a message is in (searched by its ID among this account's chats: a group
    /// message another account here also got has the same ID in that account's chat).
    pub(super) fn room_of_message(&self, id: &str) -> Option<String> {
        let me = self.me().unwrap_or_default();
        let db = self.inbox.db();
        db.query_row(
            "SELECT m.room_id FROM rs_message m JOIN room r ON r.room_id=m.room_id
             WHERE r.network=?1 AND m.remote_id=?2 AND (r.login_id=?3 OR r.login_id='') LIMIT 1",
            rusqlite::params![NET, id, me],
            |r| r.get(0),
        )
        .ok()
    }

    /// The room of our message `id` that `by` acknowledges: the one they are in, when several of
    /// this account's chats hold a message with that ID (sent in the same millisecond). None
    /// when it can't be told.
    fn room_of_receipt(&self, id: &str, by: &str) -> Option<String> {
        let me = self.me().unwrap_or_default();
        let rooms: Vec<(String, bool)> = {
            let db = self.inbox.db();
            let mut st = db
                .prepare(
                    "SELECT m.room_id, r.portal_id=?4 OR EXISTS (SELECT 1 FROM member p WHERE p.room_id=m.room_id AND p.user_id=?5 AND p.membership='join' AND r.is_dm=0)
                     FROM rs_message m JOIN room r ON r.room_id=m.room_id
                     WHERE r.network=?1 AND m.remote_id=?2 AND (r.login_id=?3 OR r.login_id='')",
                )
                .ok()?;
            st.query_map(rusqlite::params![NET, id, me, by, crate::inbox::Inbox::user_id(NET, by)], |r| Ok((r.get(0)?, r.get(1)?))).ok()?.flatten().collect()
        };
        if let [(only, _)] = rooms.as_slice() {
            return Some(only.clone());
        }
        let mut theirs = rooms.into_iter().filter(|r| r.1);
        let first = theirs.next()?;
        theirs.next().is_none().then_some(first.0)
    }

    // ---- Messages ----

    /// A chat message: from `sender` (us when it is our phone's sync of what it sent, then
    /// `to` is the person it went to).
    pub(super) async fn apply_data(&self, sender: &str, d: &Data, ts: u64, to: Option<&str>, live: bool) {
        let me = self.me().unwrap_or_default();
        let mine = sender == me;
        // Blocked (here or on the phone): nothing of theirs shows, as on the phone.
        if !mine && (self.is_blocked(sender) || (!d.group_master_key.is_empty() && self.is_group_blocked(&zk::group_keys(&d.group_master_key).0))) {
            return;
        }
        if !mine && !d.profile_key.is_empty() {
            self.learn_profile_key(sender, &d.profile_key);
        }
        let room = if !d.group_master_key.is_empty() {
            self.group_room(&d.group_master_key, d.group_revision)
        } else {
            self.dm_room(to.filter(|_| mine).unwrap_or(sender))
        };
        let Some(room) = room else { return };
        if !d.group_master_key.is_empty() {
            if !mine {
                self.inbox.set_member(&room, &Inbox::user_id(NET, sender), &self.name_of(sender), "");
            }
            if !d.group_change.is_empty() {
                self.group_changed(&d.group_master_key, &d.group_change);
            }
        }
        if let Some(r) = &d.reaction {
            let key = if r.remove { "" } else { r.emoji.as_str() };
            self.inbox.react(NET, &room, &msg_id(&r.target_author, r.target_ts), if mine { "" } else { sender }, mine, key, ts as i64);
            return;
        }
        if let Some(target) = d.delete_ts {
            self.inbox.redact(&room, &msg_id(sender, target));
            return;
        }
        if let Some((author, target)) = &d.admin_delete {
            // Someone else's message deleted for everyone: only a group's admins may (Signal's
            // apps check it, the server doesn't), never in a one-to-one chat.
            if !d.group_master_key.is_empty() && !author.is_empty()
                && self.group_state(&group_portal(&zk::group_keys(&d.group_master_key).0)).is_some_and(|s| s.is_admin(sender)) {
                self.inbox.redact(&room, &msg_id(author, *target));
            }
            return;
        }
        if d.vote.is_some() {
            self.apply_vote(&room, sender, mine, d, ts);
            return;
        }
        if let Some(poll_ts) = d.poll_end {
            self.apply_poll_end(&room, sender, poll_ts);
            return;
        }
        if let Some((on, author, target)) = &d.pin {
            // A line in the chat that answers the message pinned or unpinned (when it is here).
            let mut c = json!({ "msgtype": "m.notice", "body": if *on { "Pinned a message" } else { "Unpinned a message" } });
            if let Some(ev) = self.inbox.event_of(&room, &msg_id(author, *target)) {
                c["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
            }
            let remote_sender = if mine { "" } else { sender };
            self.inbox.add_message(NET, NewMessage { room: &room, remote_id: &msg_id(sender, ts), remote_sender, mine, ts: ts as i64, content: c, status: "sent", live: false });
            return;
        }
        let portal = if d.group_master_key.is_empty() { to.filter(|_| mine).unwrap_or(sender).to_string() } else { group_portal(&zk::group_keys(&d.group_master_key).0) };
        let timer_changed = self.note_timer(&portal, d);
        if d.flags & content::FLAG_EXPIRATION_UPDATE != 0 {
            // A change of the chat's timer: shown in it (once: the phone's copy comes too).
            if timer_changed {
                self.timer_changed(&room, sender, mine, ts, d.expire_timer);
            }
            return;
        }
        if d.flags & (content::FLAG_END_SESSION | content::FLAG_PROFILE_KEY_UPDATE) != 0 && d.body.is_empty() && d.attachments.is_empty() {
            return;
        }
        let id = msg_id(sender, ts);
        let mut parts = self.message_contents(&room, d);
        if parts.is_empty() {
            return;
        }
        if !mine && d.group_master_key.is_empty() {
            self.maybe_request(&room, sender);
        }
        // Disappearing: ours from when sent; theirs from when read. A restored message keeps its
        // own timer and start, never the chat's current one.
        let (secs, started) = match d.history_expiry {
            Some((secs, started)) => (secs, if started == 0 && mine { ts } else { started }),
            None => (d.expire_timer, if mine { ts } else { 0 }),
        };
        for i in 0..parts.len() {
            let rid = if i == 0 { id.clone() } else { format!("{id}/{i}") };
            self.note_expiring(&room, &rid, secs, mine, ts, started);
        }
        if let Some(q) = &d.quote
            && let Some(ev) = self.inbox.event_of(&room, &msg_id(&q.author, q.id)) {
                parts[0]["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
            }
        let remote_sender = if mine { String::new() } else { sender.to_string() };
        let long_start = parts[0]["body"].clone();
        for (i, content) in parts.into_iter().enumerate() {
            let rid = if i == 0 { id.clone() } else { format!("{id}/{i}") };
            self.inbox.add_message(NET, NewMessage { room: &room, remote_id: &rid, remote_sender: &remote_sender, mine, ts: ts as i64, content, status: "sent", live: live && !mine });
        }
        // A long text comes as a file: the whole text replaces the start shown meanwhile.
        if let Some(long) = d.attachments.iter().find(|a| a.content_type == content::LONG_TEXT).cloned() {
            let me2 = self.clone();
            let (room2, id2) = (room.clone(), id.clone());
            let (start, ranges) = (long_start, d.ranges.clone());
            tokio::spawn(async move {
                match super::attach::download_at_most(&super::net::shared_http(), &long, super::attach::MAX_LONG_TEXT).await {
                    Ok(text) => {
                        let text = String::from_utf8_lossy(&text).into_owned();
                        // Its spoilers, mentions and styles are said over the whole text.
                        let (body, html) = content::render(&text, &ranges, &|aci| me2.name_of(aci));
                        me2.inbox.update_content(&room2, &id2, |c| {
                            // Edited (or gone) while it downloaded: that is the newer text.
                            if c["body"] != start {
                                return false;
                            }
                            c["body"] = json!(body);
                            if let Some(o) = c.as_object_mut() {
                                o.remove("formatted_body");
                                o.remove("format");
                            }
                            if let Some(h) = html {
                                c["format"] = json!("org.matrix.custom.html");
                                c["formatted_body"] = json!(h);
                            }
                            true
                        });
                    }
                    Err(e) => log::warn!("signal long text: {e}"),
                }
            });
        }
    }

    /// Keeps a chat's disappearing-messages timer as its messages carry it (a newer version
    /// wins; messages from older apps, without a version, only when no versioned one came).
    /// Returns whether the timer changed.
    pub(super) fn note_timer(&self, portal: &str, d: &Data) -> bool {
        let (secs, version) = self.chat_timer(portal);
        if d.expire_timer_version >= version {
            self.store.put(&format!("timer:{portal}"), json!([d.expire_timer, d.expire_timer_version]).to_string().as_bytes());
            return secs != d.expire_timer;
        }
        false
    }

    /// A chat's disappearing-messages timer (seconds, version), by its portal.
    pub fn timer_of(&self, portal: &str) -> (u32, u32) {
        self.chat_timer(portal)
    }

    /// A chat's disappearing-messages timer (seconds, version), for the messages sent from here.
    pub(super) fn chat_timer(&self, portal: &str) -> (u32, u32) {
        let v: Value = self.store.get(&format!("timer:{portal}")).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        (v[0].as_u64().unwrap_or(0) as u32, v[1].as_u64().unwrap_or(0) as u32)
    }

    /// The inbox contents of a message: its text, then one per attachment (the text goes with
    /// the first as its caption).
    fn message_contents(&self, room: &str, d: &Data) -> Vec<Value> {
        let (body, html) = content::render(&d.body, &d.ranges, &|aci| {
            let n = self.name_of(aci);
            if n.is_empty() { "Signal user".into() } else { n }
        });
        let text = |body: &str| {
            let mut c = json!({ "msgtype": "m.text", "body": body });
            if let Some(h) = &html {
                c["format"] = json!("org.matrix.custom.html");
                c["formatted_body"] = json!(h);
            }
            c
        };
        let files: Vec<&Attachment> = d.attachments.iter().filter(|a| a.content_type != content::LONG_TEXT).collect();
        let mut out = Vec::new();
        if let Some(s) = &d.sticker {
            out.extend(self.sticker_content(room, s));
            return out;
        }
        if let Some(p) = &d.poll {
            out.push(super::extras::poll_content(&p.question, &p.options, p.multiple));
            return out;
        }
        for (i, a) in files.iter().enumerate() {
            let caption = if i == 0 { body.as_str() } else { "" };
            let mut c = self.media_content(room, a, caption);
            if i == 0 && let Some(h) = &html {
                c["format"] = json!("org.matrix.custom.html");
                c["formatted_body"] = json!(h);
            }
            if d.view_once {
                // Opened once here (view_once_open), then gone.
                c["com.omnichat.view_once"] = json!("viewed");
            }
            out.push(c);
        }
        if files.is_empty() {
            let mut b = body.clone();
            for c in &d.contacts {
                b.push_str(&format!("{}👤 {c}", if b.is_empty() { "" } else { "\n" }));
            }
            if b.is_empty() {
                let notice = if d.group_call {
                    "Started a group call"
                } else if d.payment {
                    "Sent a payment (open Signal on your phone to see it)"
                } else if d.gift {
                    "Sent a badge (open Signal on your phone to see it)"
                } else if d.poll_vote {
                    return out;
                } else if !d.attachments.is_empty() {
                    // Only the long-text file: its text comes once downloaded.
                    "…"
                } else {
                    return out;
                };
                out.push(json!({ "msgtype": "m.notice", "body": notice }));
                return out;
            }
            let mut c = if html.is_some() && d.contacts.is_empty() { text(&b) } else { json!({ "msgtype": "m.text", "body": b }) };
            if let Some(cards) = self.previews_json(room, d) {
                c["com.beeper.linkpreviews"] = cards;
            }
            out.push(c);
        }
        out
    }

    /// An attachment shown at once, downloaded when first viewed (see `download`).
    pub(super) fn media_content(&self, room: &str, a: &Attachment, caption: &str) -> Value {
        let mime = if a.content_type.is_empty() { "application/octet-stream".to_string() } else { a.content_type.clone() };
        let voice = a.flags & content::FLAG_VOICE != 0;
        let msgtype = match mime.split('/').next().unwrap_or_default() {
            "image" => "m.image",
            "video" => "m.video",
            "audio" => "m.audio",
            _ => "m.file",
        };
        let source = json!({
            "type": "signal", "cdn": a.cdn_number, "id": a.cdn_id.to_string(), "key": a.cdn_key, "k": b64(&a.key),
            "digest": b64(&a.digest), "size": a.size, "mime": mime, "name": a.file_name,
        });
        let mut source = source;
        if !a.plaintext_hash.is_empty() {
            source["ph"] = json!(b64(&a.plaintext_hash));
        }
        // Which file of an album a later "delete this attachment" means (sync.rs).
        if !a.client_uuid.is_empty() {
            source["cu"] = json!(b64(&a.client_uuid));
        }
        let uri = self.inbox.media_later(room, &source);
        let what = if a.file_name.is_empty() { msgtype.trim_start_matches("m.").to_string() } else { a.file_name.clone() };
        let body = if caption.is_empty() { what.clone() } else { caption.to_string() };
        let mut c = json!({ "msgtype": msgtype, "body": body, "url": uri, "filename": what,
                            "info": { "mimetype": mime, "size": a.size, "w": a.width, "h": a.height } });
        if a.duration_s > 0.0 {
            c["info"]["duration"] = json!((a.duration_s * 1000.0) as u64);
        }
        if voice {
            c["org.matrix.msc3245.voice"] = json!({});
        }
        if a.flags & content::FLAG_GIF != 0 {
            c["info"]["fi.mau.gif"] = json!(true);
        }
        c
    }

    /// The file of an attachment, from its source (see `media_content`).
    pub async fn download(&self, source: &Value) -> Res<Vec<u8>> {
        let a = Attachment {
            cdn_number: source["cdn"].as_u64().unwrap_or(0) as u32,
            cdn_id: source["id"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
            cdn_key: source["key"].as_str().unwrap_or_default().to_string(),
            key: unb64(source["k"].as_str().unwrap_or_default()),
            digest: unb64(source["digest"].as_str().unwrap_or_default()),
            size: source["size"].as_u64().unwrap_or(0),
            plaintext_hash: unb64(source["ph"].as_str().unwrap_or_default()),
            ..Default::default()
        };
        super::attach::download(&super::net::shared_http(), &a).await
    }

    fn apply_edit(&self, sender: &str, target: u64, d: &Data, to: Option<&str>) {
        let me = self.me().unwrap_or_default();
        let room = if !d.group_master_key.is_empty() {
            self.group_room(&d.group_master_key, d.group_revision)
        } else {
            self.dm_room(to.filter(|_| sender == me).unwrap_or(sender))
        };
        let Some(room) = room else { return };
        let (body, html) = content::render(&d.body, &d.ranges, &|aci| self.name_of(aci));
        let mut c = json!({ "msgtype": "m.text", "body": body });
        if let Some(h) = html {
            c["format"] = json!("org.matrix.custom.html");
            c["formatted_body"] = json!(h);
        }
        // An edited photo keeps its file: only the caption changes.
        let id = msg_id(sender, target);
        if let Some(ev) = self.inbox.event_of(&room, &id) {
            let old: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&ev], |r| r.get(0)).unwrap_or_default();
            if let Ok(mut o) = serde_json::from_str::<Value>(&old)
                && o["msgtype"] != "m.text" && o.get("url").is_some() {
                    o["body"] = c["body"].clone();
                    c = o;
                }
        }
        self.inbox.edit(&room, &id, c, if d.timestamp > 0 { d.timestamp as i64 } else { crate::inbox::now_ms() });
    }

    /// A line for a one-to-one call in the chat with `peer` (a call of ours when `mine`), once.
    fn call_line(&self, peer: &str, mine: bool, ts: u64, body: &str, live: bool) {
        let Some(room) = self.dm_room(peer) else { return };
        let me = self.me().unwrap_or_default();
        let id = msg_id(if mine { &me } else { peer }, ts);
        if self.inbox.event_of(&room, &id).is_some() {
            return;
        }
        let content = json!({ "msgtype": "m.notice", "body": body });
        self.inbox.add_message(NET, NewMessage { room: &room, remote_id: &id, remote_sender: if mine { "" } else { peer }, mine, ts: ts as i64, content, status: "sent", live });
    }

    // ---- Receipts ----

    fn delivered(&self, by: &str, timestamps: &[u64], ts: i64) {
        let me = self.me().unwrap_or_default();
        for t in timestamps {
            let id = msg_id(&me, *t);
            if let Some(room) = self.room_of_receipt(&id, by) {
                self.inbox.note_receipt(NET, &room, by, &id, "delivered", ts);
                self.inbox.set_status(&room, &id, "delivered");
            }
        }
    }

    fn read_by(&self, by: &str, timestamps: &[u64], viewed: bool, ts: i64) {
        let me = self.me().unwrap_or_default();
        for t in timestamps {
            let id = msg_id(&me, *t);
            if let Some(room) = self.room_of_receipt(&id, by) {
                self.inbox.note_receipt(NET, &room, by, &id, if viewed { "played" } else { "read" }, ts);
                self.inbox.set_status(&room, &id, "delivered");
                self.inbox.receipt(NET, &room, by, &id, ts);
            }
        }
    }

    // ---- What the phone syncs ----

    /// `ts`: when the phone sent this sync message.
    async fn apply_sync(&self, s: content::Sync, ts: u64) {
        if let Some(sent) = &s.sent {
            let to = (!sent.destination.is_empty()).then_some(sent.destination.as_str());
            let me = self.me().unwrap_or_default();
            if let Some(d) = &sent.message {
                let ts = if sent.timestamp > 0 { sent.timestamp } else { d.timestamp };
                self.apply_data(&me, d, ts, to, false).await;
                // When its timer started on the phone (a little after it was sent).
                if sent.expiration_start > 0 && d.expire_timer > 0
                    && let Some(room) = self.room_of_message(&msg_id(&me, ts)) {
                        self.note_expiring(&room, &msg_id(&me, ts), d.expire_timer, true, ts, sent.expiration_start);
                    }
            }
            if let Some((target, d)) = &sent.edit {
                self.apply_edit(&me, *target, d, to);
            }
        }
        // Read on the phone: read here too (its notification goes), and the timers of
        // disappearing messages start.
        for (author, t) in s.read.iter().chain(s.viewed.iter()) {
            if let Some(room) = self.room_of_message(&msg_id(author, *t)) {
                self.inbox.read_elsewhere_upto(&room, *t as i64);
                self.read_until(&room, *t as i64);
            }
        }
        if let Some((peer, at, video)) = &s.call_made {
            self.call_line(peer, true, if *at > 0 { *at } else { ts }, if *video { "Started a video call" } else { "Started a call" }, false);
        }
        self.apply_settings_sync(&s, ts).await;
        if let Some(blob) = s.contacts.clone() {
            let me = self.clone();
            tokio::spawn(async move {
                if let Err(e) = me.contacts_from(&blob).await {
                    log::warn!("signal contacts: {e}");
                }
            });
        }
    }

    /// The phone's contact list (names, numbers, pictures), from its sync attachment. The
    /// people the phone has a chat with (their place in its chat list) get theirs here too.
    async fn contacts_from(&self, blob: &Attachment) -> Res<()> {
        let data = super::attach::download(&super::net::shared_http(), blob).await?;
        let list = content::parse_contacts(&data);
        log::info!("signal: {} contacts from the phone", list.len());
        for d in list {
            let content::ContactDetails { aci, number, name, avatar, inbox_position, expire_timer, expire_timer_version } = d;
            if aci.is_empty() {
                continue;
            }
            if expire_timer_version > 0 || expire_timer > 0 {
                self.note_timer(&aci, &Data { expire_timer, expire_timer_version, ..Default::default() });
            }
            let mut c = self.store.contact(&aci);
            if c.is_null() {
                c = json!({});
            }
            if !name.is_empty() {
                c["name"] = json!(name);
            }
            if !number.is_empty() {
                c["number"] = json!(number);
            }
            if !avatar.is_empty()
                && let Ok((uri, _)) = self.inbox.save_media("", &avatar, "image/jpeg", "avatar.jpg") {
                    c["avatar"] = json!(uri);
                }
            self.store.set_contact(&aci, &c);
            if inbox_position.is_some()
                && let Some(room) = self.dm_room(&aci) {
                    self.list_room(&room, inbox_position);
                }
            self.person_changed(&aci);
        }
        Ok(())
    }

    /// A person's name or picture changed: their chat and their entries follow.
    pub(super) fn person_changed(&self, aci: &str) {
        let name = self.name_of(aci);
        let avatar = self.store.contact(aci)["avatar"].as_str().unwrap_or_default().to_string();
        let user = Inbox::user_id(NET, aci);
        self.inbox.set_profile(&user, &name, &avatar);
        if let Some(me) = self.me() {
            let room: Option<String> = self
                .inbox
                .db()
                .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, me, aci], |r| r.get(0))
                .ok();
            if let Some(room) = room {
                if !name.is_empty() {
                    self.inbox.set_room_field(&room, "name", &name);
                }
                if !avatar.is_empty() {
                    self.inbox.set_room_field(&room, "avatar", &avatar);
                }
                self.inbox.set_member(&room, &user, &name, &avatar);
                self.inbox.emit("room", &room, "", NET, None);
            }
        }
    }

    // ---- Groups ----

    /// A group change that came with a message: the new title at once (when it has one), then
    /// the whole state from the group server.
    fn group_changed(&self, master_key: &[u8], change: &[u8]) {
        if let Ok(p) = super::zkgroup::GroupParams::derive(master_key) {
            self.refresh_group(&group_portal(&p.id));
        }
        let Some(enc) = content::group_change_title(change) else { return };
        let (gid, blob_key) = zk::group_keys(master_key);
        match zk::decrypt_blob(&blob_key, &enc) {
            Ok(b) => {
                let title = content::attribute_title(&b);
                let portal = group_portal(&gid);
                let mut g = self.store.group(&portal);
                if g.is_null() {
                    g = json!({ "master": b64(master_key) });
                }
                g["title"] = json!(title);
                self.store.set_group(&portal, &g);
                if let Some(room) = self.group_room(master_key, 0) {
                    self.inbox.set_room_field(&room, "name", &title);
                    self.inbox.emit("room", &room, "", NET, None);
                }
            }
            Err(e) => log::warn!("signal group title: {e}"),
        }
    }
}

/// A group's portal ID: "group:" + its identifier in base64.
pub fn group_portal(gid: &[u8]) -> String {
    format!("group:{}", b64(gid))
}

/// Plaintext content (only resend requests travel unencrypted): marker byte 0xC0, then
/// Content, then the 0x80 padding boundary.
fn plaintext(b: &[u8]) -> Vec<u8> {
    let rest = match b.split_first() {
        Some((0xC0, rest)) => rest,
        _ => b,
    };
    crypto::unpad(rest).unwrap_or(rest).to_vec()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::inbox::ChangeListener;
    use crate::signal::send::parse_bundles;
    use crate::signal::store::Account;
    use crate::signal::{keys, session::Bundle};

    struct Quiet;
    impl ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    const ME: &str = "0e2a4c6e-8a0b-4c0d-9e0f-101112131415";
    const BOB: &str = "22222222-2222-2222-2222-222222222222";

    /// A linked Signal account (ours) whose pre-keys others can start sessions with.
    fn signal() -> (Signal, KeyPair) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("omni-sg-recv-{}-{}-{n}", std::process::id(), crate::inbox::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let sg = Signal::new(Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap()), &dir, 0);
        let id = crypto::new_keypair();
        sg.store.set_account(&Account {
            aci: ME.into(),
            device_id: 2,
            aci_private: b64(id.private_key.serialize()),
            aci_public: b64(&id.public_key.serialize()),
            aci_registration_id: 42,
            ..Default::default()
        });
        (sg, id)
    }

    /// Two messages of ours with one ID (sent in the same millisecond): a receipt goes to the
    /// chat of who sent it.
    #[test]
    fn a_receipt_goes_to_its_senders_chat() {
        let (sg, _) = signal();
        let carol = "33333333-3333-3333-3333-333333333333";
        let id = msg_id(ME, 777);
        let rooms: Vec<String> = [BOB, carol]
            .iter()
            .map(|p| {
                let (room, _) = sg.inbox.room_for(NET, ME, p, true, "x");
                sg.inbox.add_message(NET, NewMessage { room: &room, remote_id: &id, remote_sender: "", mine: true, ts: 777, content: json!({ "msgtype": "m.text", "body": "hi" }), status: "sent", live: false });
                room
            })
            .collect();
        assert_eq!(sg.room_of_receipt(&id, BOB).as_ref(), Some(&rooms[0]));
        assert_eq!(sg.room_of_receipt(&id, carol).as_ref(), Some(&rooms[1]));
        assert_eq!(sg.room_of_receipt(&id, "44444444-4444-4444-4444-444444444444"), None);
    }

    /// A restored message keeps its own timer, whatever the chat's is now.
    #[tokio::test]
    async fn a_restored_message_keeps_its_own_timer() {
        let (sg, _) = signal();
        let d = |body: &str, history| Data { body: body.into(), expire_timer: 60, expire_timer_version: 3, history_expiry: history, ..Default::default() };
        sg.apply_data(BOB, &d("permanent", Some((0, 0))), 1_000, None, false).await;
        sg.apply_data(BOB, &d("a day", Some((86_400, 5_000))), 2_000, None, false).await;
        sg.apply_data(BOB, &d("live", None), 3_000, None, false).await;
        let room = sg.dm_room(BOB).unwrap();
        assert_eq!(sg.store.expiring(&room, &msg_id(BOB, 1_000)), None);
        assert_eq!(sg.store.expiring(&room, &msg_id(BOB, 2_000)), Some((86_400, 5_000)));
        assert_eq!(sg.store.expiring(&room, &msg_id(BOB, 3_000)), Some((60, 0)));
        assert_eq!(sg.chat_timer(BOB).0, 60);
    }

    /// A group state read earlier but answered later doesn't undo the newer one.
    #[tokio::test]
    async fn an_older_group_state_is_left_out() {
        let (sg, _) = signal();
        let params = super::super::zkgroup::GroupParams::derive(&[9u8; 32]).unwrap();
        let state = |revision: u32, title: &str| super::super::groups::State { revision, title: title.into(), ..Default::default() };
        sg.apply_group_state("group:x", &params, &state(5, "New"), &[]).await;
        sg.apply_group_state("group:x", &params, &state(4, "Old"), &[]).await;
        let kept = sg.group_state("group:x").unwrap();
        assert_eq!((kept.revision, kept.title.as_str()), (5, "New"));
        let name: String = sg.inbox.db().query_row("SELECT name FROM room WHERE portal_id='group:x'", [], |r| r.get(0)).unwrap();
        assert_eq!(name, "New");
    }

    /// A pre-key bundle of one of `who`'s devices, with its keys kept in `store`.
    fn bundle(store: &super::super::store::Store, who: &KeyPair, device: u32) -> Bundle {
        let spk = keys::signed_prekey(store, Ident::Aci, &who.private_key, 1).unwrap();
        let ky = keys::kyber_prekey(store, Ident::Aci, &who.private_key, 1, true).unwrap();
        let v = json!({ "identityKey": b64(&who.public_key.serialize()), "devices": [
            { "deviceId": device, "registrationId": 7, "signedPreKey": spk, "pqPreKey": ky } ] });
        parse_bundles(&v).remove(0)
    }

    fn notices(sg: &Signal) -> i64 {
        sg.inbox.db().query_row("SELECT COUNT(*) FROM event WHERE content LIKE '%safety_number%'", [], |r| r.get(0)).unwrap()
    }

    /// A session with one of Bob's devices, made here from his bundle (as start_sessions does).
    fn start_with(sg: &Signal, ours: &KeyPair, b: &Bundle) {
        let at = addr(Ident::Aci, BOB, b.device_id);
        let mut rec = Record::default();
        session::start(&mut rec, ours, 42, b).unwrap();
        sg.note_identity(BOB, &b.identity).unwrap();
        rec.save(&sg.store, &at).unwrap();
    }

    /// Bob's identity key changes (a new install): the new one is recorded and said in the
    /// chat, his sessions with the old key end, and only sessions with the recorded key are
    /// encrypted to.
    #[test]
    fn changed_identity_is_recorded_and_shown() {
        let (sg, ours) = signal();
        let bob_store = super::super::store::Store::memory();
        let old = crypto::new_keypair();
        start_with(&sg, &ours, &bundle(&bob_store, &old, 1));
        start_with(&sg, &ours, &bundle(&bob_store, &old, 2));
        assert_eq!(notices(&sg), 0);
        let stale = Record::load(&sg.store, &addr(Ident::Aci, BOB, 2));
        assert!(sg.session_trusted(BOB, &stale));

        let new = crypto::new_keypair();
        start_with(&sg, &ours, &bundle(&bob_store, &new, 1));
        assert_eq!(sg.store.identity(BOB), Some(new.public_key.serialize().to_vec()));
        assert_eq!(notices(&sg), 1);
        // The device still on the old key is gone; the new session is the one used.
        assert_eq!(sg.store.session_devices(BOB), vec![1]);
        assert!(!sg.session_trusted(BOB, &stale));
        assert!(sg.session_trusted(BOB, &Record::load(&sg.store, &addr(Ident::Aci, BOB, 1))));
        // The same key again: nothing new to say.
        start_with(&sg, &ours, &bundle(&bob_store, &new, 3));
        assert_eq!(notices(&sg), 1);
    }

    /// A pre-key message: opened, its sender's key recorded; a later one from a new key is
    /// taken too (trust on first use for receiving) and shown as a safety number change. In a
    /// sealed envelope, a key that isn't the certificate's is refused before anything is kept.
    #[test]
    fn prekey_messages_and_certified_identity() {
        let (sg, ours) = signal();
        let ours_bundle = bundle(&sg.store, &ours, 2);
        let addrs = session::addresses((BOB, 1), (ME, 2));
        let send_from = |bob: &KeyPair| {
            let mut rec = Record::default();
            session::start(&mut rec, bob, 7, &ours_bundle).unwrap();
            session::encrypt(&mut rec, &crypto::pad(b"hi"), &addrs).unwrap().1
        };
        let bob = crypto::new_keypair();
        let bob_pub = bob.public_key.serialize().to_vec();
        let m = send_from(&bob);
        let other = crypto::new_keypair().public_key.serialize().to_vec();
        assert!(sg.decrypt_session(Ident::Aci, BOB, 1, true, &m, Some(&other)).is_err());
        assert_eq!(sg.store.identity(BOB), None);
        assert!(!Record::load(&sg.store, &addr(Ident::Aci, BOB, 1)).has_session());
        let (plain, used) = sg.decrypt_session(Ident::Aci, BOB, 1, true, &m, Some(&bob_pub)).unwrap();
        assert_eq!(crypto::unpad(&plain).unwrap(), b"hi");
        assert!(used.is_some());
        assert_eq!(sg.store.identity(BOB), Some(bob_pub));
        assert_eq!(notices(&sg), 0);

        let bob2 = crypto::new_keypair();
        let m2 = send_from(&bob2);
        sg.decrypt_session(Ident::Aci, BOB, 1, true, &m2, None).unwrap();
        assert_eq!(sg.store.identity(BOB), Some(bob2.public_key.serialize().to_vec()));
        assert_eq!(notices(&sg), 1);
    }

    const CAROL: &str = "33333333-3333-3333-3333-333333333333";

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    /// A message of `author` sent at `ts`, put in `room` as received.
    fn put(sg: &Signal, room: &str, author: &str, ts: u64) {
        let mine = author == ME;
        let content = json!({ "msgtype": "m.text", "body": format!("m{ts}") });
        sg.inbox.add_message(NET, NewMessage { room, remote_id: &msg_id(author, ts), remote_sender: if mine { "" } else { author }, mine, ts: ts as i64, content, status: "sent", live: false });
    }

    fn present(sg: &Signal, room: &str, id: &str) -> bool {
        sg.inbox
            .db()
            .query_row("SELECT e.redacted FROM rs_message m JOIN event e ON e.event_id=m.event_id WHERE m.room_id=? AND m.remote_id=?", [room, id], |r| r.get::<_, i64>(0))
            .map(|r| r == 0)
            .unwrap_or(false)
    }

    fn body_of(sg: &Signal, room: &str, id: &str) -> Value {
        let c: String = sg.inbox.db().query_row("SELECT e.content FROM rs_message m JOIN event e ON e.event_id=m.event_id WHERE m.room_id=? AND m.remote_id=?", [room, id], |r| r.get(0)).unwrap();
        serde_json::from_str(&c).unwrap()
    }

    /// A group known here with its state: Bob an admin, Carol and us plain members (or us an
    /// admin too).
    fn group(sg: &Signal, we_admin: bool) -> (Vec<u8>, String) {
        use crate::signal::groups::{Member, State};
        use crate::signal::zkgroup::{GroupParams, ServiceId, uuid_bytes};
        let master = GroupParams::new_master(&[7; 32]).to_vec();
        let portal = group_portal(&zk::group_keys(&master).0);
        let m = |aci: &str, role| Member { id: ServiceId::aci(uuid_bytes(aci).unwrap()), role, profile_key: None };
        let state = State { revision: 1, members: vec![m(BOB, 2), m(CAROL, 1), m(ME, if we_admin { 2 } else { 1 })], ..Default::default() };
        sg.store.set_group(&portal, &json!({ "master": b64(&master), "revision": 1, "fetched": 1, "state": state.to_json() }));
        (master, portal)
    }

    /// A group's state carries the profile key a member last gave the group: it never replaces
    /// the one their own messages gave (81736cc), and is taken for people with none.
    #[test]
    fn group_state_keeps_known_profile_keys() {
        let (sg, _) = signal();
        sg.learn_profile_key(BOB, &[1; 32]);
        sg.learn_profile_key_if_missing(BOB, &[2; 32]);
        assert_eq!(sg.store.contact(BOB)["pk"].as_str(), Some(b64(&[1; 32]).as_str()));
        sg.learn_profile_key_if_missing(CAROL, &[3; 32]);
        assert_eq!(sg.store.contact(CAROL)["pk"].as_str(), Some(b64(&[3; 32]).as_str()));
        // A message's key still replaces an older one.
        sg.learn_profile_key(BOB, &[4; 32]);
        assert_eq!(sg.store.contact(BOB)["pk"].as_str(), Some(b64(&[4; 32]).as_str()));
    }

    /// A chat deleted on the phone goes up to the newest message the phone had, newer ones
    /// stay; without a list, up to when the phone deleted it; a local-only delete changes
    /// nothing here (6aaa41b).
    #[test]
    fn chat_deleted_on_the_phone() {
        let (sg, _) = signal();
        let room = sg.dm_room(BOB).unwrap();
        for ts in [100, 200, 300] {
            put(&sg, &room, BOB, ts);
        }
        let bob = content::ConversationId { aci: BOB.into(), group_id: vec![] };
        let d = content::DeleteForMe { chats: vec![(bob.clone(), vec![(BOB.into(), 200)])], ..Default::default() };
        sg.apply_delete_for_me(&d, 250);
        assert!(!present(&sg, &room, &msg_id(BOB, 100)) && !present(&sg, &room, &msg_id(BOB, 200)));
        assert!(present(&sg, &room, &msg_id(BOB, 300)));
        // An older delete without a list leaves the newer message.
        let d = content::DeleteForMe { chats: vec![(bob.clone(), vec![])], ..Default::default() };
        sg.apply_delete_for_me(&d, 250);
        assert!(present(&sg, &room, &msg_id(BOB, 300)));
        sg.apply_delete_for_me(&d, 400);
        assert!(!present(&sg, &room, &msg_id(BOB, 300)));

        // localOnlyConversationDelete (3) is not taken as a chat delete.
        let mut conv = Vec::new();
        crate::tt::pb::bytes(&mut conv, 1, &uuid_bytes_of(BOB));
        let mut local = Vec::new();
        crate::tt::pb::bytes(&mut local, 1, &{
            let mut c = Vec::new();
            crate::tt::pb::bytes(&mut c, 4, &uuid_bytes_of(BOB));
            c
        });
        let mut dfm = Vec::new();
        crate::tt::pb::bytes(&mut dfm, 3, &local);
        let mut sm = Vec::new();
        crate::tt::pb::bytes(&mut sm, 22, &dfm);
        assert!(content::parse_sync(&sm).delete_for_me.unwrap().chats.is_empty());
    }

    fn uuid_bytes_of(aci: &str) -> Vec<u8> {
        crate::signal::zkgroup::uuid_bytes(aci).unwrap().to_vec()
    }

    /// AdminDelete: a group admin's delete of someone else's message is applied; a plain
    /// member's is not, and neither is one in a one-to-one chat.
    #[test]
    fn admin_deletes() {
        let (sg, _) = signal();
        let (master, portal) = group(&sg, false);
        let room = sg.group_room(&master, 1).unwrap();
        put(&sg, &room, CAROL, 100);
        put(&sg, &room, BOB, 110);
        let data = |author: &str, ts: u64| Data { group_master_key: master.clone(), group_revision: 1, admin_delete: Some((author.into(), ts)), ..Default::default() };
        block_on(sg.apply_data(CAROL, &data(BOB, 110), 500, None, true));
        assert!(present(&sg, &room, &msg_id(BOB, 110)));
        block_on(sg.apply_data(BOB, &data(CAROL, 100), 501, None, true));
        assert!(!present(&sg, &room, &msg_id(CAROL, 100)));
        let dm = sg.dm_room(BOB).unwrap();
        put(&sg, &dm, ME, 120);
        block_on(sg.apply_data(BOB, &Data { admin_delete: Some((ME.into(), 120)), ..Default::default() }, 502, None, true));
        assert!(present(&sg, &dm, &msg_id(ME, 120)));

        // Sending: our own message with Delete (17); someone else's with AdminDelete (29) only
        // as an admin.
        let g = Some((master.as_slice(), 1));
        let d = sg.delete_data(&portal, &msg_id(ME, 120), g, 900).unwrap();
        assert_eq!(crate::tt::pb::Msg::parse(&d).msg(17).num(1), 120);
        assert!(sg.delete_data(&portal, &msg_id(CAROL, 100), g, 900).is_err());
        assert!(!sg.is_group_admin(&portal));
        group(&sg, true);
        assert!(sg.is_group_admin(&portal));
        let d = sg.delete_data(&portal, &msg_id(CAROL, 100), g, 900).unwrap();
        let a = crate::tt::pb::Msg::parse(&d);
        assert_eq!((a.msg(29).bytes(1).to_vec(), a.msg(29).num(2), a.msg(15).bytes(1).to_vec()), (uuid_bytes_of(CAROL), 100, master.clone()));
        let parsed = content::parse_data(&d);
        assert_eq!(parsed.admin_delete, Some((CAROL.to_string(), 100)));
        assert!(sg.delete_data(&BOB.to_string(), &msg_id(CAROL, 100), None, 900).is_err());
    }

    /// A pinned or unpinned message: a line in the chat answering it.
    #[test]
    fn pins_are_shown() {
        let (sg, _) = signal();
        let (master, _) = group(&sg, false);
        let room = sg.group_room(&master, 1).unwrap();
        put(&sg, &room, CAROL, 100);
        let mut pin = Vec::new();
        crate::tt::pb::bytes(&mut pin, 1, &uuid_bytes_of(CAROL));
        crate::tt::pb::num(&mut pin, 2, 100);
        crate::tt::pb::num(&mut pin, 4, 1);
        let mut raw = content::encode_data_with(27, &pin, 600, Some((&master, 1)));
        let d = content::parse_data(&raw);
        assert_eq!(d.pin, Some((true, CAROL.to_string(), 100)));
        block_on(sg.apply_data(BOB, &d, 600, None, true));
        let c = body_of(&sg, &room, &msg_id(BOB, 600));
        assert_eq!(c["body"], "Pinned a message");
        assert!(c["m.relates_to"]["m.in_reply_to"]["event_id"].as_str().is_some());
        // Unpin has no duration: the author and the time only (fields 1 and 2).
        raw = content::encode_data_with(28, &pin[..20], 700, Some((&master, 1)));
        let d = content::parse_data(&raw);
        assert_eq!(d.pin, Some((false, CAROL.to_string(), 100)));
        block_on(sg.apply_data(BOB, &d, 700, None, true));
        assert_eq!(body_of(&sg, &room, &msg_id(BOB, 700))["body"], "Unpinned a message");
    }

    /// One-to-one calls: an offer rings (video or not), a hangup that isn't "answered on
    /// another device" ends it, the rest of the call says nothing; a call made on the phone is
    /// ours.
    #[test]
    fn calls_leave_a_line() {
        let (sg, _) = signal();
        let call = |field: u32, inner: Vec<u8>| {
            let mut cm = Vec::new();
            crate::tt::pb::bytes(&mut cm, field, &inner);
            let mut c = Vec::new();
            crate::tt::pb::bytes(&mut c, 3, &cm);
            content::parse_content(&c)
        };
        let num = |f: u32, v: u64| {
            let mut b = Vec::new();
            crate::tt::pb::num(&mut b, 1, 9);
            crate::tt::pb::num(&mut b, f, v);
            b
        };
        let offer = call(1, num(3, 1));
        assert_eq!(offer.call_note, Some(content::CallNote::Ringing { video: true }));
        assert_eq!(call(7, num(2, 1)).call_note, None);
        assert_eq!(call(7, num(2, 0)).call_note, Some(content::CallNote::Ended));
        assert_eq!(call(3, num(5, 0)).call_note, None);
        block_on(sg.apply(BOB, 1, 800, 800, offer.clone()));
        block_on(sg.apply(BOB, 1, 800, 800, offer));
        let room = sg.dm_room(BOB).unwrap();
        assert_eq!(body_of(&sg, &room, &msg_id(BOB, 800))["body"], "Incoming video call");
        let n: i64 = sg.inbox.db().query_row("SELECT COUNT(*) FROM rs_message WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);

        // SyncMessage.CallEvent 19: an outgoing audio call, accepted.
        let mut ev = Vec::new();
        crate::tt::pb::bytes(&mut ev, 1, &uuid_bytes_of(BOB));
        crate::tt::pb::num(&mut ev, 3, 900);
        crate::tt::pb::num(&mut ev, 4, 1);
        crate::tt::pb::num(&mut ev, 5, 2);
        crate::tt::pb::num(&mut ev, 6, 1);
        let mut sm = Vec::new();
        crate::tt::pb::bytes(&mut sm, 19, &ev);
        let s = content::parse_sync(&sm);
        assert_eq!(s.call_made, Some((BOB.to_string(), 900, false)));
        block_on(sg.apply_sync(s, 950));
        assert_eq!(body_of(&sg, &room, &msg_id(ME, 900))["body"], "Started a call");
        // An incoming one, or a group call, is not taken from the sync.
        let mut inc = Vec::new();
        crate::tt::pb::bytes(&mut inc, 1, &uuid_bytes_of(BOB));
        crate::tt::pb::num(&mut inc, 3, 900);
        crate::tt::pb::num(&mut inc, 4, 1);
        crate::tt::pb::num(&mut inc, 5, 1);
        crate::tt::pb::num(&mut inc, 6, 1);
        let mut sm = Vec::new();
        crate::tt::pb::bytes(&mut sm, 19, &inc);
        assert_eq!(content::parse_sync(&sm).call_made, None);
    }

    /// A new chat from the app: by Signal ID, or by the number of a known contact.
    #[test]
    fn start_chat_by_id_or_known_number() {
        let (sg, _) = signal();
        let room = sg.start_chat(&format!("@signal_{BOB}:omni.local")).unwrap();
        assert_eq!(sg.start_chat(BOB).unwrap(), room);
        sg.store.set_contact(BOB, &json!({ "number": "+33 6 12 34 56 78" }));
        assert_eq!(sg.start_chat("tel:+33612345678").unwrap(), room);
        assert!(sg.start_chat("+15550000000").is_err());
        assert!(sg.start_chat("someone").is_err());
    }
}
