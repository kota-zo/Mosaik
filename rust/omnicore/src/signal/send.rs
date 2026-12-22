//! Sending: a Content is encrypted once per device of the person (each with its own 1:1
//! session, started from the device's pre-keys when there is none yet) and sent in one
//! PUT /v1/messages/{ACI} over the chat connection. The server answers 409 (devices missing or
//! no longer there) or 410 (a session out of date) when our list of devices is wrong; the list
//! is fixed and the message sent again. What we send to someone also goes, as a "sent" sync,
//! to the account's other devices (the phone), so the conversation is the same everywhere.
//!
//! Sent with the account's own authenticated connection (not sealed sender: the server sees
//! who sends, as it does for messages from the phone without a sender certificate).
//! Groups: their members come from Signal's group server (groups.rs); a group message goes
//! out with our sender key, sealed once for all members (group_send.rs).

use serde_json::{Value, json};

use super::content::{self, Attachment, Outgoing};
use super::crypto::{self, Res};
use super::net::Conn;
use super::recv::{addr, msg_id};
use super::session::{self, Bundle, Record};
use super::store::{Ident, b64, unb64};
use super::{Signal, attach};

/// Retries after the server corrected our device list.
const MAX_TRIES: usize = 4;

/// A pre-key bundle reply (GET /v2/keys/{id}/{device}): one bundle per device.
pub fn parse_bundles(v: &Value) -> Vec<Bundle> {
    let identity = unb64(v["identityKey"].as_str().unwrap_or_default());
    let key = |k: &Value| -> (u32, Vec<u8>, Vec<u8>) {
        (k["keyId"].as_u64().unwrap_or(0) as u32, unb64(k["publicKey"].as_str().unwrap_or_default()), unb64(k["signature"].as_str().unwrap_or_default()))
    };
    v["devices"]
        .as_array()
        .map(|ds| {
            ds.iter()
                .map(|d| Bundle {
                    registration_id: d["registrationId"].as_u64().unwrap_or(0) as u32,
                    device_id: d["deviceId"].as_u64().unwrap_or(1) as u32,
                    identity: identity.clone(),
                    pre_key: d["preKey"].is_object().then(|| {
                        let (id, pk, _) = key(&d["preKey"]);
                        (id, pk)
                    }),
                    signed_pre_key: key(&d["signedPreKey"]),
                    kyber_pre_key: key(&d["pqPreKey"]),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn ids(v: &Value, k: &str) -> Vec<u32> {
    v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|n| n as u32)).collect()).unwrap_or_default()
}

/// What a conversation's portal is: a person (ACI) or a group.
pub enum Target {
    Person(String),
    Group(String),
}

pub fn target(portal: &str) -> Target {
    if portal.starts_with("group:") { Target::Group(portal.to_string()) } else { Target::Person(portal.to_string()) }
}

/// The time, never the same twice: Signal names a message by its author and time, so two sent
/// in one millisecond would share their ID (and their receipts).
pub fn now() -> u64 {
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let clock = crate::inbox::now_ms() as u64;
    let mut given = clock;
    let _ = LAST.fetch_update(std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst, |last| {
        given = next_time(last, clock);
        Some(given)
    });
    given
}

/// The time after `last`: the clock's, or just past `last` in the same instant (a clock set
/// back by more than a second is followed).
fn next_time(last: u64, clock: u64) -> u64 {
    if clock > last || last - clock > 1_000 { clock } else { last + 1 }
}

impl Signal {
    pub(super) fn conn(&self) -> Res<Conn> {
        self.lock().conn.clone().filter(Conn::is_open).ok_or_else(|| "Signal isn't connected right now.".to_string())
    }

    /// Sessions with the devices of a person from their pre-keys (one device, or all).
    pub(super) async fn start_sessions(&self, conn: &Conn, peer: &str, device: Option<u32>) -> Res<Vec<u32>> {
        let a = self.store.account().ok_or("not linked")?;
        let dev = device.map(|d| d.to_string()).unwrap_or_else(|| "*".into());
        let r = conn.request("GET", &format!("/v2/keys/{peer}/{dev}?pq=true"), None, &[]).await?;
        if r.status == 404 {
            return Err("This person isn't on Signal anymore.".into());
        }
        let r = r.check("pre-keys")?.json();
        let id = self.identity(Ident::Aci)?;
        let mut started = vec![];
        for b in parse_bundles(&r) {
            if peer == a.aci && b.device_id == a.device_id {
                continue;
            }
            let at = addr(Ident::Aci, peer, b.device_id);
            {
                let _held = self.session_lock();
                let mut rec = Record::load(&self.store, &at);
                session::start(&mut rec, &id, a.aci_registration_id, &b)?;
                // A new key from the server is recorded (and said in the chat) before anything
                // is encrypted to it.
                self.note_identity(peer, &b.identity)?;
                rec.save(&self.store, &at)?;
            }
            started.push(b.device_id);
        }
        Ok(started)
    }

    /// Sends a Content to every device of `peer` (to our other devices when `peer` is us).
    pub(super) async fn send_content(&self, peer: &str, content: &[u8], ts: u64, online: bool) -> Res<()> {
        let conn = self.conn()?;
        let a = self.store.account().ok_or("not linked")?;
        let to_self = peer == a.aci;
        let mut devices: Vec<u32> = self.store.session_devices(peer).into_iter().filter(|d| !(to_self && *d == a.device_id)).collect();
        if devices.is_empty() {
            devices = match self.start_sessions(&conn, peer, None).await {
                Ok(d) => d,
                // Our own account with no other device: nothing to sync to.
                Err(_) if to_self => return Ok(()),
                Err(e) => return Err(e),
            };
            if devices.is_empty() {
                return Ok(());
            }
        }
        let padded = crypto::pad(content);
        for _ in 0..MAX_TRIES {
            devices.sort_unstable();
            devices.dedup();
            let mut messages = vec![];
            let held = self.session_lock();
            for d in &devices {
                let at = addr(Ident::Aci, peer, *d);
                let mut rec = Record::load(&self.store, &at);
                if !rec.has_session() {
                    continue;
                }
                if !self.session_trusted(peer, &rec) {
                    // Made with a key that isn't the one recorded for them: it ends, and the
                    // server's answer (missing device) brings a session from their keys.
                    self.store.remove_session(&at);
                    continue;
                }
                let addrs = session::addresses((&a.aci, a.device_id), (peer, *d));
                let (kind, body) = session::encrypt(&mut rec, &padded, &addrs)?;
                // Saved before the message leaves: its keys are never used twice.
                rec.save(&self.store, &at)?;
                messages.push(json!({ "type": kind, "destinationDeviceId": d, "destinationRegistrationId": rec.remote_registration_id(), "content": b64(&body) }));
            }
            drop(held);
            let body = json!({ "messages": messages, "timestamp": ts, "online": online, "urgent": !online });
            let r = conn.request("PUT", &format!("/v1/messages/{peer}"), Some(&body), &[]).await?;
            match r.status {
                200..=299 => return Ok(()),
                409 => {
                    let v = r.json();
                    for d in ids(&v, "extraDevices") {
                        self.store.remove_session(&addr(Ident::Aci, peer, d));
                        devices.retain(|x| *x != d);
                    }
                    for d in ids(&v, "missingDevices") {
                        devices.extend(self.start_sessions(&conn, peer, Some(d)).await?);
                    }
                }
                410 => {
                    for d in ids(&r.json(), "staleDevices") {
                        self.store.remove_session(&addr(Ident::Aci, peer, d));
                        devices.retain(|x| *x != d);
                        devices.extend(self.start_sessions(&conn, peer, Some(d)).await?);
                    }
                }
                404 => return Err("This person isn't on Signal anymore.".into()),
                428 => return Err("Signal wants to check this account first: send one message from Signal on your phone, then try again.".into()),
                413 | 429 => return Err("Signal: too many messages for now, try again in a moment.".into()),
                s => return Err(format!("Signal refused the message ({s} {})", r.message)),
            }
        }
        Err("Signal: the list of this person's devices keeps changing; try again.".into())
    }

    /// Whether a session's identity key is the one recorded for the person (or none is yet,
    /// trust on first use). Only such sessions are encrypted to.
    pub(super) fn session_trusted(&self, peer: &str, rec: &Record) -> bool {
        let Some(s) = rec.current.as_ref() else { return false };
        match self.store.identity(peer) {
            Some(k) => crypto::ct_eq(&k, &s.remote_identity),
            None => true,
        }
    }

    pub(super) fn person(portal: &str) -> Res<String> {
        match target(portal) {
            Target::Person(p) => Ok(p),
            Target::Group(_) => Err("This works in one-to-one Signal chats only.".into()),
        }
    }

    /// A group's master key and revision, for the messages sent to it (None for a person).
    fn group_ctx(&self, portal: &str) -> Res<Option<(Vec<u8>, u32)>> {
        match target(portal) {
            Target::Person(_) => Ok(None),
            Target::Group(g) => {
                let v = self.store.group(&g);
                let master = unb64(v["master"].as_str().unwrap_or_default());
                if master.len() != 32 {
                    return Err("This Signal group isn't known here yet.".into());
                }
                Ok(Some((master, v["revision"].as_u64().unwrap_or(0) as u32)))
            }
        }
    }

    /// Sends a Content to a chat: a person's devices, or a group's members.
    async fn deliver(&self, portal: &str, content: &[u8], ts: u64) -> Res<()> {
        match target(portal) {
            Target::Person(p) => self.send_content(&p, content, ts, false).await,
            Target::Group(g) => self.send_group_content(&g, content, ts, false, super::group_send::HINT_RESENDABLE).await,
        }
    }

    /// Sends a DataMessage to a chat, and its "sent" copy to our other devices (to no one in
    /// particular for a group: the message names it).
    pub(super) async fn send_data(&self, portal: &str, data: &[u8], ts: u64) -> Res<String> {
        self.deliver(portal, &content::content_data(data), ts).await?;
        let me = self.me().unwrap_or_default();
        let destination = match target(portal) {
            Target::Person(p) => p,
            Target::Group(_) => String::new(),
        };
        if destination != me
            && let Err(e) = self.send_content(&me, &content::content_sync_sent(&destination, ts, Some(data), None), ts, false).await {
                log::info!("signal: sync of a sent message: {e}");
            }
        Ok(msg_id(&me, ts))
    }

    fn quote_of(&self, reply: Option<(String, String)>) -> Option<(u64, String, String)> {
        let (remote, _) = reply?;
        let (author, ts) = remote.split_once(':')?;
        let ts: u64 = ts.split('/').next()?.parse().ok()?;
        Some((ts, author.to_string(), String::new()))
    }

    pub(super) fn profile_key(&self) -> Vec<u8> {
        self.store.account().map(|a| unb64(&a.profile_key)).unwrap_or_default()
    }

    /// A text (with WhatsApp-style markers for styles), maybe replying to a message
    /// (`reply`: its ID and sender). Returns the message's ID.
    pub async fn send_text(&self, portal: &str, text: &str, reply: Option<(String, String)>) -> Res<String> {
        let (body, ranges) = content::markers_to_ranges(text);
        self.send_text_ranges(portal, &body, ranges, reply).await
    }

    /// A text already in Signal's form (its style and mention ranges), to a person or a group.
    pub(super) async fn send_text_ranges(&self, portal: &str, body: &str, ranges: Vec<content::Range>, reply: Option<(String, String)>) -> Res<String> {
        let group = self.group_ctx(portal)?;
        let ts = now();
        let q = self.quote_of(reply);
        let pk = self.profile_key();
        // A long text: whole as a file, its start as the body (as Signal's apps send it).
        let mut files = vec![];
        let (short, ranges) = content::short_body(body, &ranges);
        if short.len() < body.len() {
            files.push(self.upload(body.as_bytes(), content::LONG_TEXT, "", (0, 0), false, 0).await?);
        }
        // A link's preview, made here when both Mosaik's and the Signal account's settings allow it.
        let preview = self.make_preview(body).await;
        let o = Outgoing {
            timestamp: ts,
            text: &short,
            quote: q.as_ref().map(|(id, a, t)| (*id, a.as_str(), t.as_str())),
            attachments: &files,
            group: group.as_ref().map(|(m, r)| (m.as_slice(), *r)),
            profile_key: &pk,
        };
        let mut data = content::encode_data_ranges(&o, &short, &ranges);
        if let Some((url, title, description, image)) = &preview {
            content::add_preview(&mut data, url, title, description, image.as_ref());
        }
        content::add_timer(&mut data, self.chat_timer(portal));
        let id = self.send_data(portal, &data, ts).await?;
        self.sent_expiring(portal, &id, ts);
        Ok(id)
    }

    /// The preview of a text's first link (url, title, description, picture uploaded), when
    /// link previews are on in Mosaik and in the Signal account; None otherwise or when the
    /// page has none.
    async fn make_preview(&self, text: &str) -> Option<(String, String, String, Option<Attachment>)> {
        if !crate::inbox::link_previews_on(&self.inbox) || self.store.get("cfg.previews").as_deref() == Some(b"0".as_slice()) {
            return None;
        }
        let url = crate::wa::first_url(text)?;
        let (title, description, thumb) = crate::wa::fetch_preview(&url).await?;
        let image = match thumb {
            Some(jpeg) => {
                let size = crate::engine_send::jpeg_size(&jpeg).unwrap_or((0, 0));
                self.upload(&jpeg, "image/jpeg", "", size, false, 0).await.ok()
            }
            None => None,
        };
        Some((url, title, description, image))
    }

    /// One of our messages in a chat with a timer: it disappears that long after now.
    pub(super) fn sent_expiring(&self, portal: &str, id: &str, ts: u64) {
        let (secs, _) = self.chat_timer(portal);
        if secs > 0
            && let Some(room) = self.room_of_portal(portal) {
                self.note_expiring(&room, id, secs, true, ts, ts);
            }
    }

    /// A file: encrypted, uploaded to Signal's CDN, then sent as a message that points to it.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_media(&self, portal: &str, data: Vec<u8>, mime: &str, file_name: &str, caption: &str, size: (u32, u32), voice: bool, secs: u32) -> Res<String> {
        self.send_media_as(portal, data, mime, file_name, caption, size, voice, secs, false).await
    }

    /// An attachment uploaded to Signal's CDN.
    pub(super) async fn upload(&self, data: &[u8], mime: &str, file_name: &str, size: (u32, u32), voice: bool, secs: u32) -> Res<Attachment> {
        let conn = self.conn()?;
        let (blob, key, digest) = attach::encrypt(data)?;
        let form = conn.request("GET", &format!("/v4/attachments/form/upload?uploadLength={}", blob.len()), None, &[]).await?.check("upload form")?.json();
        let (cdn, cdn_key) = attach::upload(&super::net::shared_http(), &form, blob).await?;
        Ok(Attachment {
            cdn_key,
            cdn_number: cdn,
            content_type: mime.to_string(),
            key,
            size: data.len() as u64,
            digest,
            file_name: if voice { String::new() } else { file_name.to_string() },
            flags: if voice { content::FLAG_VOICE } else { 0 },
            width: size.0,
            height: size.1,
            duration_s: secs as f32,
            ..Default::default()
        })
    }

    /// A file (`view_once`: a photo or video seen once, then gone).
    #[allow(clippy::too_many_arguments)]
    pub async fn send_media_as(&self, portal: &str, data: Vec<u8>, mime: &str, file_name: &str, caption: &str, size: (u32, u32), voice: bool, secs: u32, view_once: bool) -> Res<String> {
        let group = self.group_ctx(portal)?;
        let a = self.upload(&data, mime, file_name, size, voice, secs).await?;
        let ts = now();
        let pk = self.profile_key();
        let mut d = content::encode_data(&Outgoing {
            timestamp: ts,
            text: caption,
            quote: None,
            attachments: std::slice::from_ref(&a),
            group: group.as_ref().map(|(m, r)| (m.as_slice(), *r)),
            profile_key: &pk,
        });
        if view_once {
            crate::tt::pb::num(&mut d, 14, 1);
        }
        content::add_timer(&mut d, self.chat_timer(portal));
        let id = self.send_data(portal, &d, ts).await?;
        self.sent_expiring(portal, &id, ts);
        Ok(id)
    }

    /// A sticker: one of a Signal pack kept here goes as that pack's sticker (the other person
    /// can keep the pack); any other picture goes as a photo.
    pub async fn send_sticker(&self, portal: &str, data: Vec<u8>, mime: &str) -> Res<String> {
        // A group takes it as a picture (a pack's sticker goes to one-to-one chats here).
        let pack = if self.group_ctx(portal)?.is_some() { None } else { self.sticker_of_file(&data) };
        let Some((pack_id, pack_key, sticker_id, emoji)) = pack else {
            return self.send_media(portal, data, mime, "sticker.webp", "", (512, 512), false, 0).await;
        };
        let peer = Self::person(portal)?;
        let a = self.upload(&data, mime, "", (512, 512), false, 0).await?;
        let mut st = Vec::new();
        crate::tt::pb::bytes(&mut st, 1, &pack_id);
        crate::tt::pb::bytes(&mut st, 2, &pack_key);
        crate::tt::pb::num(&mut st, 3, u64::from(sticker_id));
        crate::tt::pb::bytes(&mut st, 4, &a.encode());
        if !emoji.is_empty() {
            crate::tt::pb::bytes(&mut st, 5, emoji.as_bytes());
        }
        let ts = now();
        let mut d = content::encode_data_with(11, &st, ts, None);
        crate::tt::pb::bytes(&mut d, 6, &self.profile_key());
        content::add_timer(&mut d, self.chat_timer(&peer));
        let id = self.send_data(&peer, &d, ts).await?;
        self.sent_expiring(&peer, &id, ts);
        Ok(id)
    }

    /// A reaction to a message (`remove`: takes ours back; `emoji` is the one removed).
    pub async fn react(&self, portal: &str, target_remote: &str, emoji: &str, remove: bool) -> Res<()> {
        let group = self.group_ctx(portal)?;
        let (author, ts) = split_id(target_remote).ok_or("unknown message")?;
        let now = now();
        let d = content::encode_data_with(16, &content::encode_reaction(emoji, remove, &author, ts), now, group.as_ref().map(|(m, r)| (m.as_slice(), *r)));
        self.send_data(portal, &d, now).await.map(|_| ())
    }

    /// Deletes a message for everyone: one of ours (Delete), or, in a group where we are an
    /// admin, someone else's (AdminDelete { targetAuthorAciBinary 1, targetSentTimestamp 2 }).
    pub async fn delete(&self, portal: &str, target_remote: &str) -> Res<()> {
        let group = self.group_ctx(portal)?;
        let now = now();
        let d = self.delete_data(portal, target_remote, group.as_ref().map(|(m, r)| (m.as_slice(), *r)), now)?;
        self.send_data(portal, &d, now).await.map(|_| ())
    }

    /// The DataMessage that deletes `target_remote` for everyone, sent at `now`.
    pub(super) fn delete_data(&self, portal: &str, target_remote: &str, group: Option<(&[u8], u32)>, now: u64) -> Res<Vec<u8>> {
        let (author, ts) = split_id(target_remote).ok_or("unknown message")?;
        let mut del = Vec::new();
        if Some(&author) == self.me().as_ref() {
            crate::tt::pb::num(&mut del, 1, ts);
            return Ok(content::encode_data_with(17, &del, now, group));
        }
        let me = self.me().unwrap_or_default();
        let admin = group.is_some() && self.group_state(portal).is_some_and(|s| s.is_admin(&me));
        let aci = super::zkgroup::uuid_bytes(&author).filter(|_| admin).ok_or("Only your own messages can be changed.")?;
        crate::tt::pb::bytes(&mut del, 1, &aci);
        crate::tt::pb::num(&mut del, 2, ts);
        Ok(content::encode_data_with(29, &del, now, group))
    }

    /// The sent time of one of our own messages (others' can't be deleted or edited for all).
    fn own_message(&self, remote: &str) -> Res<u64> {
        let (author, ts) = split_id(remote).ok_or("unknown message")?;
        if Some(author) != self.me() {
            return Err("Only your own messages can be changed.".into());
        }
        Ok(ts)
    }

    /// A new text for one of our messages.
    pub async fn edit(&self, portal: &str, target_remote: &str, text: &str) -> Res<()> {
        let group = self.group_ctx(portal)?;
        let target_ts = self.own_message(target_remote)?;
        let ts = now();
        let pk = self.profile_key();
        let mut d = content::encode_data(&Outgoing { timestamp: ts, text, quote: None, attachments: &[], group: group.as_ref().map(|(m, r)| (m.as_slice(), *r)), profile_key: &pk });
        content::add_timer(&mut d, self.chat_timer(portal));
        self.deliver(portal, &content::content_edit(target_ts, &d), ts).await?;
        let me = self.me().unwrap_or_default();
        let destination = if group.is_some() { String::new() } else { portal.to_string() };
        let _ = self.send_content(&me, &content::content_sync_sent(&destination, ts, None, Some((target_ts, &d))), ts, false).await;
        Ok(())
    }

    /// Read receipts for a person's messages (their IDs), and "read" for our other devices.
    pub async fn send_read(&self, portal: &str, remote_ids: &[(String, String)]) -> Res<()> {
        let mut by_author: std::collections::BTreeMap<String, Vec<u64>> = Default::default();
        for (id, _) in remote_ids {
            if let Some((author, ts)) = split_id(id) {
                by_author.entry(author).or_default().push(ts);
            }
        }
        let ts = now();
        // Read here: the timers of its disappearing messages start.
        let room = self.room_of_portal(portal);
        if let Some(room) = &room {
            self.read_until(room, ts as i64);
        }
        if by_author.is_empty() {
            return Ok(());
        }
        let me = self.me().unwrap_or_default();
        // Receipts as the account's setting says (the phone syncs it), to each author, also in a
        // group; none for a message request until it is accepted, as on Signal.
        let receipts = self.store.account().map(|a| a.read_receipts).unwrap_or(true) && !room.as_deref().is_some_and(|r| self.inbox.is_request(r));
        if receipts {
            for (author, list) in &by_author {
                if *author != me {
                    let _ = self.send_content(author, &content::content_receipt(1, list), ts, false).await;
                }
            }
        }
        let items: Vec<(String, u64)> = by_author.into_iter().flat_map(|(a, l)| l.into_iter().map(move |t| (a.clone(), t))).collect();
        self.send_content(&me, &content::sync_read(&items), ts, false).await
    }

    /// The typing indicator (in a group: with our sender key only, never one by one).
    pub async fn typing(&self, portal: &str, on: bool) -> Res<()> {
        // Typing indicators off in the account's settings (synced from the phone).
        if self.store.get_str("cfg.typing").as_deref() == Some("0") {
            return Ok(());
        }
        let ts = now();
        match target(portal) {
            Target::Person(peer) => self.send_content(&peer, &content::content_typing(on, ts, &[]), ts, true).await,
            Target::Group(g) => {
                let id = self.group_params(&g)?.id;
                self.send_group_content(&g, &content::content_typing(on, ts, &id), ts, true, super::group_send::HINT_IMPLICIT).await
            }
        }
    }

    /// Asks the phone for what a new linked device needs: its contacts, settings, block list,
    /// and the account's keys when the link didn't bring them (the storage service needs them).
    pub(super) async fn request_sync(&self) -> Res<()> {
        let me = self.me().ok_or("not linked")?;
        let keys = self.store.account().is_some_and(|a| a.account_entropy_pool.is_empty());
        for kind in [1u64, 4, 3].into_iter().chain(keys.then_some(5)) {
            let ts = now();
            self.send_content(&me, &content::sync_request(kind), ts, false).await?;
        }
        Ok(())
    }
}

/// (author, sent time) of a message ID ("<aci>:<ms>", "/n" for an album's later items).
pub fn split_id(id: &str) -> Option<(String, u64)> {
    let (author, ts) = id.split_once(':')?;
    Some((author.to_string(), ts.split('/').next()?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_two_messages_share_their_time() {
        assert_eq!(next_time(0, 5_000), 5_000);
        assert_eq!(next_time(5_000, 5_000), 5_001);
        assert_eq!(next_time(5_001, 5_000), 5_002);
        assert_eq!(next_time(900_000, 5_000), 5_000, "the clock was set back");
        let a: Vec<u64> = (0..50).map(|_| now()).collect();
        assert!(a.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn bundles_and_ids() {
        let id = crypto::new_keypair();
        let v = json!({ "identityKey": b64(&id.public_key.serialize()), "devices": [
            { "deviceId": 1, "registrationId": 77, "signedPreKey": { "keyId": 5, "publicKey": "BQ==", "signature": "AA==" },
              "pqPreKey": { "keyId": 6, "publicKey": "CA==", "signature": "AA==" }, "preKey": { "keyId": 9, "publicKey": "BQ==" } },
            { "deviceId": 3, "registrationId": 78, "signedPreKey": { "keyId": 1, "publicKey": "BQ==", "signature": "AA==" },
              "pqPreKey": { "keyId": 2, "publicKey": "CA==", "signature": "AA==" } } ] });
        let b = parse_bundles(&v);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].device_id, b[0].registration_id, b[0].pre_key.as_ref().map(|p| p.0), b[0].kyber_pre_key.0), (1, 77, Some(9), 6));
        assert!(b[1].pre_key.is_none());
        assert_eq!(split_id("abc:123/2"), Some(("abc".into(), 123)));
        assert_eq!(ids(&json!({ "staleDevices": [2, 4] }), "staleDevices"), vec![2, 4]);
    }

    /// A whole exchange between two Mosaik stores: Alice starts a session from Bob's
    /// bundle, Bob opens the pre-key message, answers, Alice reads the answer.
    #[test]
    fn two_devices_talk() {
        use super::super::keys;
        use super::super::session::LocalKeys;
        use super::super::store::{Kind, Store};
        let bob_store = Store::memory();
        let bob = crypto::new_keypair();
        let spk = keys::signed_prekey(&bob_store, Ident::Aci, &bob.private_key, 1).unwrap();
        let ky = keys::kyber_prekey(&bob_store, Ident::Aci, &bob.private_key, 1, true).unwrap();
        let batch = keys::one_time_batch(&bob_store, Ident::Aci, &bob.private_key).unwrap();
        let bundle = json!({ "identityKey": b64(&bob.public_key.serialize()), "devices": [
            { "deviceId": 1, "registrationId": 42, "signedPreKey": spk, "pqPreKey": ky, "preKey": batch["preKeys"][0] } ] });
        let b = &parse_bundles(&bundle)[0];
        let alice = crypto::new_keypair();
        let mut arec = Record::default();
        session::start(&mut arec, &alice, 7, b).unwrap();
        let addrs = session::addresses(("11111111-1111-1111-1111-111111111111", 2), ("22222222-2222-2222-2222-222222222222", 1));
        let (t, m1) = session::encrypt(&mut arec, &crypto::pad(b"hello bob"), &addrs).unwrap();
        assert_eq!(t, session::TYPE_PREKEY);
        let mut brec = Record::default();
        let keys = LocalKeys { store: &bob_store, ident: Ident::Aci, identity: &bob, registration_id: 42 };
        let (plain, used, _) = session::decrypt_prekey(&mut brec, &keys, &m1).unwrap();
        assert_eq!(crypto::unpad(&plain).unwrap(), b"hello bob");
        session::forget_used(&bob_store, Ident::Aci, &used).unwrap();
        assert!(bob_store.prekey(Ident::Aci, Kind::Ec, used.pre_key_id.unwrap()).is_none());
        let (t2, m2) = session::encrypt(&mut brec, &crypto::pad(b"hi alice"), &[]).unwrap();
        assert_eq!(t2, session::TYPE_CIPHERTEXT);
        assert_eq!(crypto::unpad(&session::decrypt(&mut arec, &m2).unwrap()).unwrap(), b"hi alice");
        let (t3, m3) = session::encrypt(&mut arec, &crypto::pad(b"again"), &[]).unwrap();
        assert_eq!(t3, session::TYPE_CIPHERTEXT);
        assert_eq!(crypto::unpad(&session::decrypt(&mut brec, &m3).unwrap()).unwrap(), b"again");
    }
}
