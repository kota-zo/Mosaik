//! "Transfer message history" at linking, like Signal Desktop. The link's ProvisionMessage
//! carried a one-time key; once registered and connected, this device asks the chat server
//! for the phone's archive (GET /v1/devices/transfer_archive, a long poll answered with the
//! archive's CDN and key, or with the phone's choice not to send one), downloads it, opens it
//! (backup.rs) and imports its chats and messages into the inbox as history: no
//! notifications, the phone's read state kept, attachments downloaded when viewed.
//!
//! Linking never depends on it: when the phone sends nothing within 5 minutes, declines, or
//! the user skips, the link completes as without a transfer.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::sync::{Notify, mpsc};

use super::backup::{self, Body, Frame, Item, Who};
use super::content::{self, Attachment, Data};
use super::crypto::Res;
use super::link::{Event, Transfer};
use super::recv::{group_portal, msg_id};
use super::store::b64;
use super::{NET, Signal, zk};
use crate::inbox::{Inbox, NewMessage, now_ms};

/// How long the phone has to export and upload its history.
const WAIT: Duration = Duration::from_secs(5 * 60);
/// The largest archive downloaded (it is held in memory with its decrypted copy; text-only
/// histories stay far below).
const MAX_ARCHIVE: u64 = 256 << 20;

/// The link's events while a history comes: progress (at most twice a second), then Done
/// once (early when the user skips; the import then goes on in the background).
pub struct Progress {
    tx: mpsc::UnboundedSender<Event>,
    pub skip: Arc<Notify>,
    done: AtomicBool,
    last: Mutex<Option<Instant>>,
}

impl Progress {
    pub fn new(tx: mpsc::UnboundedSender<Event>, skip: Arc<Notify>) -> Progress {
        Progress { tx, skip, done: AtomicBool::new(false), last: Mutex::new(None) }
    }

    fn show(&self, t: Transfer, force: bool) {
        if self.done.load(Ordering::Relaxed) {
            return;
        }
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if !force && last.is_some_and(|l| l.elapsed() < Duration::from_millis(500)) {
            return;
        }
        *last = Some(Instant::now());
        let _ = self.tx.send(Event::Transfer(t));
    }

    /// Ends the login screen's wait (once).
    pub fn done(&self) {
        if !self.done.swap(true, Ordering::Relaxed) {
            let _ = self.tx.send(Event::Done);
        }
    }
}

/// What an import brought in.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Stats {
    pub chats: u64,
    pub messages: u64,
    pub skipped: u64,
}

/// A chat of the archive, as it is imported. Its room is made with its first message: a chat
/// the phone kept without any message brings no empty room.
struct ChatIn {
    info: backup::Chat,
    room: Option<String>,
    /// The person (one-to-one chats; the account itself for Note to Self), else empty.
    peer: String,
    group: Option<backup::Group>,
    read_upto: i64,
    unread: Vec<i64>,
}

/// What one long poll of /v1/devices/transfer_archive said.
#[derive(Debug, PartialEq)]
enum Answer {
    /// The archive is uploaded: its CDN and key.
    Ready(u32, String),
    /// The phone sends none (CONTINUE_WITHOUT_UPLOAD when the user declined, RELINK_REQUESTED…).
    None(String),
    /// Nothing yet: ask again after so many seconds.
    Again(u64),
}

fn answer(status: u32, body: &[u8], took: Duration) -> Answer {
    match status {
        200 => {
            let j: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
            if let Some(e) = j["error"].as_str().filter(|e| !e.is_empty()) {
                return Answer::None(e.to_string());
            }
            match (j["cdn"].as_u64(), j["key"].as_str()) {
                (Some(cdn), Some(k)) if !k.is_empty() => Answer::Ready(cdn as u32, k.to_string()),
                _ => Answer::None("unexpected answer".into()),
            }
        }
        // Nothing yet: at once when the server held the poll, else after a pause.
        204 => Answer::Again(if took > Duration::from_secs(20) { 0 } else { 5 }),
        s => {
            log::info!("signal history: transfer_archive {s}");
            Answer::Again(10)
        }
    }
}

impl Signal {
    /// Waits for the phone's archive, then downloads and imports it. Errors are logged: the
    /// link is done either way.
    pub(super) async fn receive_history(&self, key: &[u8], p: &Progress) {
        p.show(Transfer::Waiting, true);
        let Some((cdn, cdn_key)) = self.await_archive(p, WAIT).await else { return };
        let fut = self.fetch_and_import(key, cdn, cdn_key, p);
        tokio::pin!(fut);
        let r = tokio::select! {
            r = &mut fut => r,
            _ = p.skip.notified() => {
                // Skipped while it downloads or imports: the app opens, the rest goes on.
                p.done();
                fut.await
            }
        };
        match r {
            Ok(s) => log::info!("signal: history imported: {} chats, {} messages ({} skipped)", s.chats, s.messages, s.skipped),
            Err(e) => log::warn!("signal history: {e}"),
        }
    }

    /// The archive's (CDN, key) once the phone uploaded it; None when it sends none, the user
    /// skips, or nothing came in time.
    async fn await_archive(&self, p: &Progress, wait: Duration) -> Option<(u32, String)> {
        let deadline = Instant::now() + wait;
        while Instant::now() < deadline {
            let conn = self.lock().conn.clone().filter(|c| c.is_open());
            let Some(conn) = conn else {
                // The chat connection is still opening.
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(1)) => continue,
                    _ = p.skip.notified() => return None,
                }
            };
            let asked = Instant::now();
            let r = tokio::select! {
                r = conn.request("GET", "/v1/devices/transfer_archive?timeout=30", None, &[]) => r,
                _ = p.skip.notified() => return None,
            };
            let pause = match r {
                Ok(resp) => match answer(resp.status, &resp.body, asked.elapsed()) {
                    Answer::Ready(cdn, key) => return Some((cdn, key)),
                    Answer::None(why) => {
                        log::info!("signal history: the phone sends none ({why})");
                        return None;
                    }
                    Answer::Again(0) => continue,
                    Answer::Again(pause) => pause,
                },
                Err(e) => {
                    log::info!("signal history: {e}");
                    3
                }
            };
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(pause)) => {}
                _ = p.skip.notified() => return None,
            }
        }
        log::info!("signal history: nothing came from the phone in time");
        None
    }

    async fn fetch_and_import(&self, key: &[u8], cdn: u32, cdn_key: String, p: &Progress) -> Res<Stats> {
        let a = Attachment { cdn_number: cdn, cdn_key, ..Default::default() };
        let mut resp = super::net::download_client().get(super::attach::url(&a)).send().await.map_err(|e| format!("download: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("download: HTTP {}", resp.status().as_u16()));
        }
        let total = resp.content_length().unwrap_or(0);
        if total > MAX_ARCHIVE {
            return Err(format!("archive too large ({total} bytes)"));
        }
        let mut blob = Vec::with_capacity(total as usize);
        p.show(Transfer::Downloading(0, total), true);
        while let Some(chunk) = resp.chunk().await.map_err(|e| format!("download: {e}"))? {
            blob.extend_from_slice(&chunk);
            if blob.len() as u64 > MAX_ARCHIVE {
                return Err("archive too large".into());
            }
            p.show(Transfer::Downloading(blob.len() as u64, total), false);
        }
        let aci = self.me().ok_or("not linked")?;
        let (mac, aes) = backup::archive_keys(key, &aci);
        let gz = backup::open(&blob, &mac, &aes)?;
        drop(blob);
        p.show(Transfer::Importing(0), true);
        self.import_history(&gz, Some(p)).await
    }

    /// Imports a decrypted archive (gzip of frames) into the inbox.
    pub(super) async fn import_history(&self, gz: &[u8], p: Option<&Progress>) -> Res<Stats> {
        let me = self.me().ok_or("not linked")?;
        let mut frames = backup::Frames::new(gz);
        let info = backup::parse_info(&frames.next_raw()?.ok_or("empty history archive")?);
        if info.version != 1 {
            return Err(format!("history archive version {} isn't supported", info.version));
        }
        let mut people: HashMap<u64, String> = HashMap::new();
        let mut groups: HashMap<u64, backup::Group> = HashMap::new();
        let mut chats: HashMap<u64, ChatIn> = HashMap::new();
        let mut stats = Stats::default();
        let now = now_ms() as u64;
        while let Some(raw) = frames.next_raw()? {
            match backup::parse_frame(&raw) {
                Frame::Account { name } => {
                    if let Some(mut a) = self.store.account().filter(|a| a.name.is_empty() && !name.is_empty()) {
                        a.name = name;
                        self.store.set_account(&a);
                    }
                }
                Frame::Recipient { id, who: Who::Me } => {
                    people.insert(id, me.clone());
                }
                Frame::Recipient { id, who: Who::Contact(c) } if !c.aci.is_empty() => {
                    self.import_contact(&c);
                    people.insert(id, c.aci);
                }
                Frame::Recipient { id, who: Who::Group(g) } if g.master_key.len() == 32 => {
                    let (gid, _) = zk::group_keys(&g.master_key);
                    let portal = group_portal(&gid);
                    let mut s = self.store.group(&portal);
                    if s.is_null() {
                        s = json!({});
                    }
                    s["master"] = json!(b64(&g.master_key));
                    if s["revision"].as_u64().unwrap_or(0) <= u64::from(g.revision) {
                        s["revision"] = json!(g.revision);
                        if !g.title.is_empty() {
                            s["title"] = json!(g.title);
                        }
                    }
                    self.store.set_group(&portal, &s);
                    groups.insert(id, g);
                }
                Frame::Recipient { .. } | Frame::Other => {}
                Frame::Chat(c) => {
                    let (peer, group) = match (people.get(&c.recipient), groups.get(&c.recipient)) {
                        (Some(aci), _) => (aci.clone(), None),
                        (None, Some(g)) => (String::new(), Some(g.clone())),
                        (None, None) => continue,
                    };
                    chats.insert(c.id, ChatIn { info: c, room: None, peer, group, read_upto: 0, unread: Vec::new() });
                }
                Frame::Item(item) => {
                    let Some(chat) = chats.get_mut(&item.chat) else {
                        stats.skipped += 1;
                        continue;
                    };
                    if item.expires_at > 0 && item.expires_at <= now {
                        continue;
                    }
                    if chat.room.is_none() {
                        chat.room = self.open_chat(chat, &me);
                        if chat.room.is_none() {
                            stats.skipped += 1;
                            continue;
                        }
                        stats.chats += 1;
                    }
                    if self.import_item(&item, chat, &people, &me).await {
                        stats.messages += 1;
                        if stats.messages % 200 == 0 {
                            if let Some(p) = p {
                                p.show(Transfer::Importing(stats.messages), false);
                            }
                            // Lets a skip (and the rest of the app) through.
                            tokio::task::yield_now().await;
                        }
                    } else {
                        stats.skipped += 1;
                    }
                }
            }
        }
        // The phone's read state: unread what came after the last message read there.
        for c in chats.values() {
            let Some(room) = &c.room else { continue };
            let unread = c.unread.iter().filter(|t| **t > c.read_upto).count() as i64;
            let _ = self.inbox.db().execute(
                "UPDATE room SET unread=unread+?2, read_upto_ts=MAX(read_upto_ts, ?3), marked_unread=MAX(marked_unread, ?4) WHERE room_id=?1",
                rusqlite::params![room, unread, c.read_upto, c.info.marked_unread as i64],
            );
            self.inbox.emit("room", room, "", NET, None);
        }
        Ok(stats)
    }

    fn import_contact(&self, c: &backup::Contact) {
        let mut s = self.store.contact(&c.aci);
        if s.is_null() {
            s = json!({});
        }
        for (k, v) in [("name", &c.name), ("profile", &c.profile), ("number", &c.number)] {
            if !v.is_empty() && s[k].as_str().is_none_or(str::is_empty) {
                s[k] = json!(v);
            }
        }
        self.store.set_contact(&c.aci, &s);
        if c.profile_key.len() == 32 {
            self.learn_profile_key(&c.aci, &c.profile_key);
        }
        self.person_changed(&c.aci);
    }

    /// A chat's room, with the phone's settings for it (archived, pinned, muted).
    fn open_chat(&self, chat: &ChatIn, me: &str) -> Option<String> {
        let c = &chat.info;
        let room = if let Some(g) = &chat.group {
            let room = self.group_room(&g.master_key, g.revision)?;
            if !g.title.is_empty() {
                self.inbox.set_room_field(&room, "name", &g.title);
            }
            for m in g.members.iter().filter(|m| *m != me) {
                self.inbox.set_member(&room, &Inbox::user_id(NET, m), &self.name_of(m), "");
            }
            room
        } else {
            self.dm_room(&chat.peer)?
        };
        let mut tags = Vec::new();
        if c.archived {
            tags.push(crate::engine::TAG_ARCHIVED);
        }
        if c.pinned {
            tags.push("m.favourite");
        }
        if !tags.is_empty() {
            let raw: String = self.inbox.db().query_row("SELECT tags FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap_or_default();
            let mut all: Vec<String> = serde_json::from_str(&raw).unwrap_or_default();
            for t in tags {
                if !all.iter().any(|x| x == t) {
                    all.push(t.to_string());
                }
            }
            let _ = self.inbox.db().execute("UPDATE room SET tags=? WHERE room_id=?", rusqlite::params![json!(all).to_string(), room]);
        }
        if c.mute_until >= i64::MAX as u64 || c.mute_until as i64 > now_ms() {
            let until = if c.mute_until >= i64::MAX as u64 { -1 } else { c.mute_until as i64 };
            let _ = self.inbox.db().execute("UPDATE room SET muted_until=? WHERE room_id=?", rusqlite::params![until, room]);
        }
        Some(room)
    }

    /// One message into its chat. False when there is nothing to show of it.
    async fn import_item(&self, item: &Item, chat: &mut ChatIn, people: &HashMap<u64, String>, me: &str) -> bool {
        let Some(author) = people.get(&item.author).cloned() else { return false };
        let mine = author == me;
        // An edited message keeps the ID (and time) of its first version: what replies,
        // reactions and later edits point at. It shows its latest text.
        let ts = item.revisions.first().map_or(item.sent, |r| r.sent);
        let id = msg_id(&author, ts);
        // Already imported (a backup read again) or received live: its unread was counted then.
        let known = chat.room.as_deref().is_some_and(|r| self.inbox.event_of(r, &id).is_some());
        let to = (mine && !chat.peer.is_empty()).then_some(chat.peer.as_str());
        let mut d = Data { timestamp: ts, ..Default::default() };
        if let Some(g) = &chat.group {
            d.group_master_key = g.master_key.clone();
            d.group_revision = g.revision;
        }
        (d.expire_timer, d.expire_timer_version) = ((chat.info.expire_timer_ms / 1000) as u32, chat.info.expire_timer_version);
        // The message's own timer (a permanent message stays when the chat's timer is on now).
        d.history_expiry = Some(((item.expires_in_ms / 1000) as u32, item.expire_start));
        let Some(room) = chat.room.clone() else { return false };
        let mut missing = false;
        let keep = |a: &Attachment, missing: &mut bool| {
            // Only what is still on the transit CDN can be downloaded (45 days).
            if a.cdn_key.is_empty() || a.key.len() != 64 {
                *missing = true;
                false
            } else {
                true
            }
        };
        match &item.body {
            Body::Standard { text, ranges, quote, files, long_text } => {
                d.body = text.clone();
                d.ranges = ranges.clone();
                d.quote = quote.as_ref().filter(|q| q.ts > 0).and_then(|q| {
                    Some(content::Quote { id: q.ts, author: people.get(&q.author)?.clone(), text: q.text.clone(), ranges: Vec::new() })
                });
                d.attachments = files.iter().filter(|a| keep(a, &mut missing)).cloned().collect();
                if let Some(l) = long_text.as_ref().filter(|a| !a.cdn_key.is_empty() && a.key.len() == 64) {
                    d.attachments.push(l.clone());
                }
            }
            Body::Contact(names) => d.contacts = names.clone(),
            Body::Sticker { emoji, data } => {
                d.sticker = Some(content::Sticker { emoji: emoji.clone(), data: data.clone().filter(|a| keep(a, &mut missing)), ..Default::default() });
                if d.sticker.as_ref().is_some_and(|s| s.data.is_none()) {
                    d.sticker = None;
                    d.body = if emoji.is_empty() { "Sticker".into() } else { format!("{emoji} Sticker") };
                }
            }
            Body::ViewOnce(a) => {
                d.view_once = true;
                d.attachments = a.iter().filter(|a| keep(a, &mut missing)).cloned().collect();
                if d.attachments.is_empty() {
                    d.body = "View-once media".into();
                    missing = false;
                }
            }
            Body::Poll { question, options, multiple } => {
                d.poll = Some(content::Poll { question: question.clone(), options: options.clone(), multiple: *multiple });
            }
            Body::Gift => d.gift = true,
            Body::Payment => d.payment = true,
            Body::Deleted => return self.import_deleted(chat, &room, &id, &author, mine, ts),
            Body::Skipped => return false,
        }
        if missing && d.body.is_empty() && d.attachments.is_empty() && d.sticker.is_none() {
            // Said in the app's language (see ChatBits.messageText).
            let content = json!({ "msgtype": "m.notice", "body": "Media not transferred (older than 45 days)", "com.omnichat.unsupported": true });
            let remote_sender = if mine { "" } else { author.as_str() };
            self.inbox.add_message(NET, NewMessage { room: &room, remote_id: &id, remote_sender, mine, ts: ts as i64, content, status: "sent", live: false });
            if let Some((secs, started)) = d.history_expiry {
                self.note_expiring(&room, &id, secs, mine, ts, if started == 0 && mine { ts } else { started });
            }
        } else {
            self.apply_data(&author, &d, ts, to, false).await;
        }
        let Some(event) = self.inbox.event_of(&room, &id) else { return false };
        if !item.revisions.is_empty() {
            let _ = self.inbox.db().execute("UPDATE event SET edited_ts=? WHERE event_id=?", rusqlite::params![item.sent as i64, event]);
        }
        for r in &item.reactions {
            let Some(by) = people.get(&r.author) else { continue };
            let by_me = by == me;
            self.inbox.react_from_history(NET, &room, &id, if by_me { "" } else { by }, by_me, &r.emoji, r.ts as i64);
        }
        if item.incoming && !item.read {
            if !known {
                chat.unread.push(ts as i64);
            }
        } else {
            chat.read_upto = chat.read_upto.max(ts as i64);
        }
        true
    }

    /// A message deleted for everyone: shown as deleted, as it is on the phone.
    fn import_deleted(&self, chat: &mut ChatIn, room: &str, id: &str, author: &str, mine: bool, ts: u64) -> bool {
        let content = json!({ "msgtype": "m.notice", "body": "" });
        let remote_sender = if mine { "" } else { author };
        let Some(event) = self.inbox.add_message(NET, NewMessage { room, remote_id: id, remote_sender, mine, ts: ts as i64, content, status: "sent", live: false }) else {
            // Already here (a live copy, or an earlier import): deleted since on the phone, so
            // deleted here too, every part of it, as the chat's "keep deleted" choice says.
            let parts: Vec<String> = {
                let db = self.inbox.db();
                let Ok(mut st) = db.prepare("SELECT remote_id FROM rs_message WHERE room_id=?1 AND (remote_id=?2 OR remote_id LIKE ?2 || '/%')") else { return false };
                st.query_map(rusqlite::params![room, id], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default()
            };
            if parts.is_empty() {
                return false;
            }
            for p in &parts {
                self.inbox.redact(room, p);
            }
            chat.read_upto = chat.read_upto.max(ts as i64);
            return true;
        };
        self.inbox.redact(room, id);
        // Nothing of it was kept: there was nothing to keep.
        let _ = self.inbox.db().execute("DELETE FROM deleted_kept WHERE event_id=?", [&event]);
        chat.read_upto = chat.read_upto.max(ts as i64);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::Value;

    use super::super::attach;
    use super::super::backup::{self, encode as e};
    use super::super::content::{Attachment, uuid, uuid_bytes};
    use super::super::recv::msg_id;
    use super::super::store::{Account, unb64};
    use super::super::{NET, Signal};
    use crate::inbox::{ChangeListener, Inbox, now_ms};

    /// Counts the notifications the inbox asks for.
    struct Sink(std::sync::atomic::AtomicUsize);
    impl ChangeListener for Sink {
        fn on_change(&self, change: String) {
            if change.contains("notify") {
                self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }

    const ME: &str = "0e2a4c6e-8a0b-4c0d-9e0f-101112131415";
    const ALICE: [u8; 16] = [0x11; 16];
    const BOB: [u8; 16] = [0x22; 16];
    const CAROL: [u8; 16] = [0x33; 16];

    fn signal(sink: Arc<Sink>) -> Signal {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("omni-sg-history-{}-{}-{n}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, sink).unwrap());
        let sg = Signal::new(inbox, &dir, 0);
        sg.store.set_account(&Account { aci: ME.into(), device_id: 2, ..Default::default() });
        sg
    }

    fn content(sg: &Signal, room: &str, remote: &str) -> (Value, i64, i64) {
        let ev = sg.inbox.event_of(room, remote).unwrap_or_else(|| panic!("no event {remote}"));
        sg.inbox
            .db()
            .query_row("SELECT content, edited_ts, redacted FROM event WHERE event_id=?", [&ev], |r| {
                Ok((serde_json::from_str(&r.get::<_, String>(0)?).unwrap(), r.get(1)?, r.get(2)?))
            })
            .unwrap()
    }

    /// The server's answers to the long poll: the archive, the phone's refusal, or nothing yet.
    #[test]
    fn transfer_archive_answers() {
        use super::{Answer, answer};
        use std::time::Duration;
        let long = Duration::from_secs(30);
        assert_eq!(answer(200, br#"{"cdn":3,"key":"abc"}"#, long), Answer::Ready(3, "abc".into()));
        assert_eq!(answer(200, br#"{"error":"CONTINUE_WITHOUT_UPLOAD"}"#, long), Answer::None("CONTINUE_WITHOUT_UPLOAD".into()));
        assert!(matches!(answer(200, b"{}", long), Answer::None(_)));
        assert_eq!(answer(204, b"", long), Answer::Again(0));
        assert_eq!(answer(204, b"", Duration::from_millis(50)), Answer::Again(5));
        assert_eq!(answer(429, b"", long), Answer::Again(10));
    }

    /// Linking never waits for a history that doesn't come: the user skips, or the wait ends.
    #[tokio::test]
    async fn a_missing_history_does_not_hold_the_link() {
        use super::super::link::{Event, Transfer};
        use super::Progress;
        let sg = signal(Arc::new(Sink(Default::default())));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let skip = Arc::new(tokio::sync::Notify::new());
        let p = Progress::new(tx.clone(), skip.clone());
        // Skipped while waiting (no chat connection yet): done at once.
        let s = skip.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            s.notify_one();
        });
        let t = std::time::Instant::now();
        sg.receive_history(&[1u8; 32], &p).await;
        p.done();
        assert!(t.elapsed() < std::time::Duration::from_secs(3));
        assert_eq!(rx.recv().await, Some(Event::Transfer(Transfer::Waiting)));
        assert_eq!(rx.recv().await, Some(Event::Done));
        // Nothing within the wait: no archive, and Done is sent only once.
        let p = Progress::new(tx, Arc::new(tokio::sync::Notify::new()));
        assert_eq!(sg.await_archive(&p, std::time::Duration::from_millis(1500)).await, None);
        p.done();
        p.done();
        assert_eq!(rx.recv().await, Some(Event::Done));
        assert!(rx.try_recv().is_err());
    }

    /// An archive as a phone makes one (Mosaik's own encoder), sealed with the one-time key,
    /// opened and imported as after a link.
    #[tokio::test]
    async fn a_transferred_history_is_imported() {
        let sink = Arc::new(Sink(Default::default()));
        let sg = signal(sink.clone());
        let (alice, bob) = (uuid(&ALICE), uuid(&BOB));
        let now = now_ms() as u64;
        let t0 = now - 86_400_000;
        let photo_plain = b"not really a jpeg".to_vec();
        let (photo_blob, photo_key, _) = attach::encrypt(&photo_plain).unwrap();
        let photo_hash = <sha2::Sha256 as sha2::Digest>::digest(&photo_plain).to_vec();
        let photo = e::file("image/jpeg", 3, "photo-cdn-key", &photo_key, photo_plain.len() as u32, &photo_hash, 640, 480);
        let old_photo = e::file("image/jpeg", 0, "", &[], 1000, &[], 10, 10);

        let my_aci = uuid_bytes(ME);
        let mut frames = vec![
            e::account("Me", ""),
            e::me(1),
            e::contact(2, &ALICE, 41790000001, "Alice", "Ali"),
            e::contact(3, &BOB, 41790000002, "", "Bob"),
            e::contact(4, &CAROL, 41790000003, "Carol", ""),
            e::group(5, &[9u8; 32], "Team", &[&ALICE, &BOB, &my_aci]),
            e::chat(10, 2, false, Some(1), false),
            e::chat(11, 5, true, None, false),
            // A chat without messages: no room.
            e::chat(12, 4, false, None, false),
        ];
        // Alice, read on the phone, with a bold word.
        let t = e::text("hi bold", &[(3, 4, 1)], &[]);
        frames.push(e::item(10, 2, t0, Some(true), 11, &e::standard(Some(&t), None, &[], &[]), &[]));
        // My answer, quoting her, with her reaction.
        let t = e::text("hello", &[], &[]);
        let q = e::quote(t0, 2, "hi bold");
        frames.push(e::item(10, 1, t0 + 1000, None, 11, &e::standard(Some(&t), Some(&q), &[], &[e::reaction("👍", 2, now - 1000, 1)]), &[]));
        // Edited by Alice: the first version's ID, the latest text.
        let old = e::item_raw(10, 2, t0 + 3000, Some(true), 11, &e::standard(Some(&e::text("tpyo", &[], &[])), None, &[], &[]), &[]);
        frames.push(e::item(10, 2, t0 + 3500, Some(true), 11, &e::standard(Some(&e::text("typo", &[], &[])), None, &[], &[]), &[old]));
        // Deleted for everyone.
        frames.push(e::item(10, 2, t0 + 4000, Some(true), 14, &[], &[]));
        // Two unread at the end.
        for i in 0..2 {
            let t = e::text(&format!("unread {i}"), &[], &[]);
            frames.push(e::item(10, 2, t0 + 5000 + i, Some(false), 11, &e::standard(Some(&t), None, &[], &[]), &[]));
        }
        // In the group: a photo still on the CDN, one that no longer is.
        frames.push(e::item(11, 3, t0 + 6000, Some(true), 11, &e::standard(None, None, &[photo], &[]), &[]));
        frames.push(e::item(11, 3, t0 + 7000, Some(true), 11, &e::standard(None, None, &[old_photo], &[]), &[]));
        // A chat event (not imported) and an item of an unknown chat.
        frames.push(e::item(11, 3, t0 + 8000, None, 15, &[1, 2], &[]));
        frames.push(e::item(99, 3, t0 + 9000, Some(true), 11, &e::standard(Some(&e::text("lost", &[], &[])), None, &[], &[]), &[]));

        let key = [5u8; 32];
        let (mac, aes) = backup::archive_keys(&key, ME);
        let blob = backup::seal(&e::frames(&e::info(1, now), &frames), &mac, &aes).unwrap();
        let gz = backup::open(&blob, &mac, &aes).unwrap();
        let stats = sg.import_history(&gz, None).await.unwrap();
        assert_eq!((stats.chats, stats.messages), (2, 8), "{stats:?}");

        // Names: the phone's contact name, else the profile's.
        assert_eq!(sg.name_of(&alice), "Alice");
        assert_eq!(sg.name_of(&bob), "Bob");
        let rooms: i64 = sg.inbox.db().query_row("SELECT COUNT(*) FROM room WHERE network=?", [NET], |r| r.get(0)).unwrap();
        assert_eq!(rooms, 2);

        let dm = sg.dm_room(&alice).unwrap();
        let (c, _, _) = content(&sg, &dm, &msg_id(&alice, t0));
        assert_eq!(c["body"], "hi bold");
        assert_eq!(c["formatted_body"], "hi <b>bold</b>");
        let (c, _, _) = content(&sg, &dm, &msg_id(ME, t0 + 1000));
        assert_eq!(c["body"], "hello");
        let first = sg.inbox.event_of(&dm, &msg_id(&alice, t0)).unwrap();
        assert_eq!(c["m.relates_to"]["m.in_reply_to"]["event_id"], first.as_str());
        let reactions: i64 = sg.inbox.db().query_row("SELECT COUNT(*) FROM reaction WHERE room_id=? AND key='👍'", [&dm], |r| r.get(0)).unwrap();
        assert_eq!(reactions, 1);
        let (c, edited, _) = content(&sg, &dm, &msg_id(&alice, t0 + 3000));
        assert_eq!((c["body"].as_str(), edited), (Some("typo"), (t0 + 3500) as i64));
        let (_, _, redacted) = content(&sg, &dm, &msg_id(&alice, t0 + 4000));
        assert_eq!(redacted, 1);
        let (unread, tags): (i64, String) = sg.inbox.db().query_row("SELECT unread, tags FROM room WHERE room_id=?", [&dm], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(unread, 2);
        assert!(tags.contains("m.favourite"), "{tags}");

        let group = sg.group_room(&[9u8; 32], 0).unwrap();
        let (name, tags, unread): (String, String, i64) =
            sg.inbox.db().query_row("SELECT name, tags, unread FROM room WHERE room_id=?", [&group], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!((name.as_str(), unread), ("Team", 0));
        assert!(tags.contains(crate::engine::TAG_ARCHIVED), "{tags}");
        // The photo: shown at once, downloaded (and checked by its hash) when viewed.
        let (c, _, _) = content(&sg, &group, &msg_id(&bob, t0 + 6000));
        assert_eq!(c["msgtype"], "m.image");
        let (_, source) = sg.inbox.media_source(c["url"].as_str().unwrap()).unwrap();
        assert_eq!((source["key"].as_str(), source["cdn"].as_u64()), (Some("photo-cdn-key"), Some(3)));
        let a = Attachment {
            key: unb64(source["k"].as_str().unwrap()),
            size: source["size"].as_u64().unwrap(),
            plaintext_hash: unb64(source["ph"].as_str().unwrap()),
            ..Default::default()
        };
        assert_eq!(attach::open(&photo_blob, &a).unwrap(), photo_plain);
        let mut wrong = a.clone();
        wrong.plaintext_hash[0] ^= 1;
        assert!(attach::open(&photo_blob, &wrong).is_err());
        let (c, _, _) = content(&sg, &group, &msg_id(&bob, t0 + 7000));
        assert_eq!(c["body"], "Media not transferred (older than 45 days)");

        // Nothing was notified, not even the recent reaction; imported twice, it stays once.
        assert_eq!(sink.0.load(std::sync::atomic::Ordering::Relaxed), 0);
        let count = || -> i64 { sg.inbox.db().query_row("SELECT COUNT(*) FROM event", [], |r| r.get(0)).unwrap() };
        let before = count();
        sg.import_history(&gz, None).await.unwrap();
        assert_eq!(count(), before);
        // Read again, the backup doesn't count its unread messages twice.
        let unread: i64 = sg.inbox.db().query_row("SELECT unread FROM room WHERE room_id=?", [&dm], |r| r.get(0)).unwrap();
        assert_eq!(unread, 2);
    }
}
