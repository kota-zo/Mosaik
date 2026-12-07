//! Signal's richer messages: view-once media (opened once, then gone, here and on the phone),
//! stickers and their packs (shown, kept for the sticker picker, sent again from a pack),
//! polls (shown, voted, created) and link previews.
//!
//! Sticker packs live on Signal's CDN, encrypted with keys from the pack's key: HKDF-SHA256
//! (info "Sticker Pack", 64 bytes: AES-256 key ‖ HMAC key), each file laid out as an
//! attachment (IV ‖ AES-256-CBC ‖ HMAC), the pack's list of stickers in `manifest.proto`.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::content::{self, Attachment, Data};
use super::crypto::{self, Res};
use super::recv::msg_id;
use super::send::{now, split_id};
use super::store::b64;
use super::{NET, Signal, attach};
use crate::inbox::{Inbox, ME, NewMessage};
use crate::tt::pb::{self, Msg};

const STICKER_CDN: &str = "https://cdn.signal.org/stickers";
/// A pack's stickers fetched at most.
const MAX_PACK: usize = 200;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(h: &str) -> Vec<u8> {
    (0..h.len() / 2).filter_map(|i| u8::from_str_radix(h.get(2 * i..2 * i + 2)?, 16).ok()).collect()
}

/// The pack's file key (AES ‖ HMAC) from its key.
pub fn sticker_key(pack_key: &[u8]) -> Vec<u8> {
    crypto::hkdf(None, pack_key, b"Sticker Pack", 64)
}

/// A pack's manifest: (title, author, [(sticker ID, emoji, content type)]).
pub fn parse_pack(b: &[u8]) -> (String, String, Vec<(u32, String, String)>) {
    let m = Msg::parse(b);
    let stickers = m.all(4).into_iter().map(|s| { let s = Msg::parse(s); (s.num(1) as u32, s.str(2), s.str(3)) }).collect();
    (m.str(1), m.str(2), stickers)
}

/// A poll as the app reads it (Matrix's poll format, answers numbered from 0).
pub fn poll_content(question: &str, options: &[String], multiple: bool) -> Value {
    let answers: Vec<Value> = options.iter().enumerate().map(|(i, o)| json!({ "id": i.to_string(), "org.matrix.msc1767.text": o })).collect();
    json!({
        "org.matrix.msc3381.poll.start": {
            "kind": "org.matrix.msc3381.poll.disclosed",
            "max_selections": if multiple { options.len().max(1) } else { 1 },
            "question": { "org.matrix.msc1767.text": question },
            "answers": answers,
        },
        "org.matrix.msc1767.text": question,
    })
}

/// PollCreate.
pub fn encode_poll(question: &str, options: &[String], multiple: bool) -> Vec<u8> {
    let mut p = Vec::new();
    pb::bytes(&mut p, 1, question.as_bytes());
    if multiple {
        pb::num(&mut p, 2, 1);
    }
    for o in options {
        pb::bytes(&mut p, 3, o.as_bytes());
    }
    p
}

/// `DataMessage.requiredProtocolVersion` for polls.
pub const POLLS_PROTOCOL: u64 = 8;

/// PollTerminate: the poll's sent time.
pub fn encode_terminate(poll_ts: u64) -> Vec<u8> {
    let mut t = Vec::new();
    pb::num(&mut t, 1, poll_ts);
    t
}

/// PollVote (no option: the vote taken back).
pub fn encode_vote(author: &str, poll_ts: u64, options: &[u32], count: u32) -> Vec<u8> {
    let mut v = Vec::new();
    pb::bytes(&mut v, 1, &content::uuid_bytes(author));
    pb::num(&mut v, 2, poll_ts);
    for o in options {
        pb::num(&mut v, 3, u64::from(*o));
    }
    pb::num(&mut v, 4, u64::from(count));
    v
}

/// A link's card, as the app shows it (`com.beeper.linkpreviews`).
pub fn preview_json(p: &content::Preview, image: Option<String>) -> Value {
    let mut o = json!({ "matched_url": p.url, "og:url": p.url, "og:title": p.title, "og:description": p.description });
    if let Some(i) = image {
        o["og:image"] = json!(i);
    }
    o
}

impl Signal {
    // ---- View once ----

    /// View-once media opened on the phone: gone here too.
    pub(super) fn view_once_opened_elsewhere(&self, author: &str, ts: u64) {
        let id = msg_id(author, ts);
        let Some(room) = self.room_of_message(&id) else { return };
        let url: String = self
            .inbox
            .db()
            .query_row(
                "SELECT COALESCE(json_extract(e.content, '$.url'), '') FROM rs_message m JOIN event e ON e.event_id=m.event_id WHERE m.room_id=? AND m.remote_id=?",
                rusqlite::params![room, id],
                |r| r.get(0),
            )
            .unwrap_or_default();
        if let Some(path) = self.inbox.media_file(&url) {
            let _ = std::fs::remove_file(path);
        }
        self.inbox.update_content(&room, &id, |c| {
            if c["com.omnichat.view_once"] == json!("opened") {
                return false;
            }
            c["com.omnichat.view_once"] = json!("opened");
            true
        });
    }

    /// View-once media opened here: the phone told (it deletes its copy), and the sender
    /// sees it viewed when read receipts are on.
    pub async fn view_once_opened(&self, portal: &str, remote: &str) -> Res<()> {
        let (author, ts) = split_id(remote).ok_or("unknown message")?;
        let me = self.me().ok_or("not linked")?;
        let mut r = Vec::new();
        pb::num(&mut r, 2, ts);
        pb::bytes(&mut r, 3, author.as_bytes());
        pb::bytes(&mut r, 4, &content::uuid_bytes(&author));
        let now = now();
        self.send_content(&me, &content::content_sync(11, &r), now, false).await?;
        let receipts = self.store.account().map(|a| a.read_receipts).unwrap_or(false);
        if receipts && author != me && !portal.is_empty() {
            let _ = self.send_content(&author, &content::content_receipt(2, &[ts]), now, false).await;
        }
        Ok(())
    }

    // ---- Stickers ----

    /// Downloads and decrypts one file of a pack.
    async fn sticker_file(&self, pack_id: &[u8], key: &[u8], path: &str) -> Res<Vec<u8>> {
        let url = format!("{STICKER_CDN}/{}/{path}", hex(pack_id));
        let resp = super::net::shared_http().get(url).send().await.map_err(|e| format!("sticker pack: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("sticker pack: HTTP {}", resp.status().as_u16()));
        }
        let blob = resp.bytes().await.map_err(|e| format!("sticker pack: {e}"))?;
        attach::decrypt(&blob, key, &[], 0)
    }

    /// A whole pack, downloaded: kept for the sticker picker (its stickers sendable as Signal
    /// stickers of that pack). Returns the pack's ID in the picker.
    pub async fn import_sticker_pack(&self, pack_id: &[u8], pack_key: &[u8]) -> Res<String> {
        if pack_id.len() != 16 || pack_key.len() != 32 {
            return Err("not a Signal sticker pack".into());
        }
        let key = sticker_key(pack_key);
        let manifest = self.sticker_file(pack_id, &key, "manifest.proto").await?;
        let (title, _author, list) = parse_pack(&manifest);
        let mut stickers = Vec::new();
        for (id, emoji, mime) in list.into_iter().take(MAX_PACK) {
            match self.sticker_file(pack_id, &key, &format!("full/{id}")).await {
                Ok(data) => {
                    let mime = if mime.is_empty() { sniff(&data).to_string() } else { mime };
                    self.store.put(&format!("stk.{}", hex(&Sha256::digest(&data))), json!({ "pack": hex(pack_id), "key": hex(pack_key), "id": id, "emoji": emoji }).to_string().as_bytes());
                    stickers.push(crate::engine_stickers::PackSticker { data, mime, emoji });
                }
                Err(e) => log::info!("signal sticker: {e}"),
            }
        }
        if stickers.is_empty() {
            return Err("this pack has no sticker".into());
        }
        let title = if title.is_empty() { "Signal".to_string() } else { title };
        crate::engine_stickers::keep_pack(&self.inbox, NET, crate::engine_stickers::ImportedPack { remote: hex(pack_id), title, stickers })
            .map_err(|e| e.to_string())
    }

    /// A pack installed on the phone: kept here too, in the background.
    pub(super) fn want_sticker_pack(&self, pack_id: &[u8], pack_key: &[u8]) {
        let (me, id, key) = (self.clone(), pack_id.to_vec(), pack_key.to_vec());
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                if let Err(e) = me.import_sticker_pack(&id, &key).await {
                    log::info!("signal sticker pack: {e}");
                }
            });
        }
    }

    /// The pack a sticker file comes from (pack ID, pack key, sticker ID, emoji), when it is
    /// one of a Signal pack kept here.
    pub fn sticker_of_file(&self, data: &[u8]) -> Option<(Vec<u8>, Vec<u8>, u32, String)> {
        let v: Value = serde_json::from_slice(&self.store.get(&format!("stk.{}", hex(&Sha256::digest(data))))?).ok()?;
        Some((unhex(v["pack"].as_str()?), unhex(v["key"].as_str()?), v["id"].as_u64()? as u32, v["emoji"].as_str().unwrap_or_default().to_string()))
    }

    /// A sticker message's content: the sticker, and what it takes to keep its pack.
    pub(super) fn sticker_content(&self, room: &str, s: &content::Sticker) -> Option<Value> {
        let a = s.data.as_ref()?;
        let mut a = a.clone();
        if a.content_type.is_empty() {
            a.content_type = "image/webp".into();
        }
        let mut c = self.media_content(room, &a, if s.emoji.is_empty() { "Sticker" } else { &s.emoji });
        c["msgtype"] = json!("m.sticker");
        if s.pack_id.len() == 16 && s.pack_key.len() == 32 {
            c["com.omnichat.sticker_pack"] = json!({ "network": NET, "id": hex(&s.pack_id), "key": hex(&s.pack_key), "sticker": s.sticker_id });
        }
        Some(c)
    }

    /// The pack of a sticker message, from its content (see `sticker_content`).
    pub fn pack_of_content(c: &Value) -> Option<(Vec<u8>, Vec<u8>)> {
        let p = &c["com.omnichat.sticker_pack"];
        (p["network"] == NET).then(|| (unhex(p["id"].as_str().unwrap_or_default()), unhex(p["key"].as_str().unwrap_or_default())))
    }

    // ---- Polls ----

    /// Someone's vote (or ours, from the phone), counted on the poll.
    pub(super) fn apply_vote(&self, room: &str, voter: &str, mine: bool, d: &Data, ts: u64) {
        let Some((author, poll_ts, options, count)) = &d.vote else { return };
        let Some(ev) = self.inbox.event_of(room, &msg_id(author, *poll_ts)) else { return };
        // A newer vote of the same person replaces the older (their count goes up each time).
        let key = format!("vote.{ev}.{voter}");
        let last: u32 = self.store.get_str(&key).and_then(|s| s.parse().ok()).unwrap_or(0);
        if *count > 0 && *count < last {
            return;
        }
        self.store.put(&key, count.to_string().as_bytes());
        let sender = if mine { ME.to_string() } else { Inbox::user_id(NET, voter) };
        let answers: Vec<String> = options.iter().map(u32::to_string).collect();
        self.inbox.poll_response(room, &ev, &sender, &answers, ts as i64);
    }

    /// A poll ended by its author: no more votes.
    pub(super) fn apply_poll_end(&self, room: &str, author: &str, poll_ts: u64) {
        self.inbox.update_content(room, &msg_id(author, poll_ts), |c| {
            if c.get("org.matrix.msc3381.poll.start").is_none() {
                return false;
            }
            c["org.matrix.msc3381.poll.start"]["closed"] = json!(true);
            true
        });
    }

    /// Sends a poll (one-to-one chats); returns its message here. It asks for the poll
    /// version of the protocol, so an app too old to show polls says so instead of nothing.
    pub async fn send_poll(&self, portal: &str, question: &str, options: &[String], multiple: bool) -> Res<String> {
        let peer = Self::person(portal)?;
        if options.len() < 2 {
            return Err("a poll needs at least two answers".into());
        }
        let ts = now();
        let mut d = content::encode_data_with(24, &encode_poll(question, options, multiple), ts, None);
        pb::num(&mut d, 12, POLLS_PROTOCOL);
        pb::bytes(&mut d, 6, &self.profile_key());
        content::add_timer(&mut d, self.chat_timer(&peer));
        let id = self.send_data(&peer, &d, ts).await?;
        let room = self.room_of_portal(&peer).or_else(|| self.dm_room(&peer)).ok_or("no chat")?;
        self.sent_expiring(&peer, &id, ts);
        self.inbox
            .add_message(NET, NewMessage { room: &room, remote_id: &id, remote_sender: "", mine: true, ts: ts as i64, content: poll_content(question, options, multiple), status: "sent", live: false })
            .ok_or_else(|| "poll sent, but not shown".to_string())
    }

    /// Ends a poll the user made (PollTerminate): no more votes, on both sides.
    pub async fn close_poll(&self, portal: &str, poll_remote: &str) -> Res<()> {
        let peer = Self::person(portal)?;
        let (author, poll_ts) = split_id(poll_remote).ok_or("unknown poll")?;
        let ts = now();
        let d = content::encode_data_with(25, &encode_terminate(poll_ts), ts, None);
        self.send_data(&peer, &d, ts).await?;
        if let Some(room) = self.room_of_portal(&peer) {
            self.apply_poll_end(&room, &author, poll_ts);
        }
        Ok(())
    }

    /// Our vote on a poll (`answers`: the options' numbers, as the app has them).
    pub async fn vote_poll(&self, portal: &str, poll_remote: &str, answers: &[String]) -> Res<()> {
        let peer = Self::person(portal)?;
        let (author, poll_ts) = split_id(poll_remote).ok_or("unknown poll")?;
        let options: Vec<u32> = answers.iter().filter_map(|a| a.parse().ok()).collect();
        let key = format!("myvote.{poll_remote}");
        let count = self.store.get_str(&key).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0) + 1;
        self.store.put(&key, count.to_string().as_bytes());
        let ts = now();
        let d = content::encode_data_with(26, &encode_vote(&author, poll_ts, &options, count), ts, None);
        self.send_data(&peer, &d, ts).await?;
        if let Some(room) = self.room_of_portal(&peer)
            && let Some(ev) = self.inbox.event_of(&room, &msg_id(&author, poll_ts)) {
                self.inbox.poll_response(&room, &ev, ME, answers, ts as i64);
            }
        Ok(())
    }

    // ---- Link previews ----

    /// The cards of a message's links (their pictures downloaded when first shown).
    pub(super) fn previews_json(&self, room: &str, d: &Data) -> Option<Value> {
        let cards: Vec<Value> = d
            .previews
            .iter()
            .filter(|p| !p.url.is_empty() && (!p.title.is_empty() || !p.description.is_empty() || p.image.is_some()))
            .map(|p| {
                let image = p.image.as_ref().map(|a| {
                    let source = media_source(a);
                    self.inbox.media_later(room, &source)
                });
                preview_json(p, image)
            })
            .collect();
        (!cards.is_empty()).then(|| Value::Array(cards))
    }
}

/// Where an attachment is downloaded from, as `download` reads it.
pub fn media_source(a: &Attachment) -> Value {
    let mime = if a.content_type.is_empty() { "image/jpeg".to_string() } else { a.content_type.clone() };
    json!({ "type": "signal", "cdn": a.cdn_number, "id": a.cdn_id.to_string(), "key": a.cdn_key, "k": b64(&a.key),
            "digest": b64(&a.digest), "size": a.size, "mime": mime, "name": a.file_name })
}

fn sniff(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG") {
        "image/png"
    } else if data.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else if data.starts_with(&[0xff, 0xd8]) {
        "image/jpeg"
    } else {
        "image/webp"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_manifest_and_files() {
        let mut m = Vec::new();
        pb::bytes(&mut m, 1, b"Cats");
        pb::bytes(&mut m, 2, b"Someone");
        for (id, e) in [(0u64, "😺"), (1, "😹")] {
            let mut s = Vec::new();
            pb::num(&mut s, 1, id);
            pb::bytes(&mut s, 2, e.as_bytes());
            pb::bytes(&mut s, 3, b"image/webp");
            pb::bytes(&mut m, 4, &s);
        }
        let (title, author, list) = parse_pack(&m);
        assert_eq!((title.as_str(), author.as_str(), list.len(), list[1].1.as_str()), ("Cats", "Someone", 2, "😹"));
        // A pack file opens like an attachment, with the key from the pack's key.
        let key = sticker_key(&[7; 32]);
        let iv = [1u8; 16];
        let mut blob = iv.to_vec();
        blob.extend(crypto::cbc_encrypt(&key[..32], &iv, &m).unwrap());
        let mac = crypto::hmac256(&key[32..], &[&blob]);
        blob.extend_from_slice(&mac);
        assert_eq!(attach::decrypt(&blob, &key, &[], 0).unwrap(), m);
        assert_eq!(unhex(&hex(&[1, 0xab, 255])), vec![1, 0xab, 255]);
    }

    #[test]
    fn polls() {
        let c = poll_content("Lunch?", &["Pizza".into(), "Sushi".into()], false);
        assert_eq!(c["org.matrix.msc3381.poll.start"]["max_selections"], 1);
        assert_eq!(c["org.matrix.msc3381.poll.start"]["answers"][1]["id"], "1");
        let d = content::parse_data(&content::encode_data_with(24, &encode_poll("Q", &["a".into(), "b".into()], true), 5, None));
        let p = d.poll.unwrap();
        assert_eq!((p.question.as_str(), p.options.len(), p.multiple), ("Q", 2, true));
        let d = content::parse_data(&content::encode_data_with(26, &encode_vote("11111111-1111-1111-1111-111111111111", 77, &[0, 1], 3), 6, None));
        assert_eq!(d.vote.unwrap(), ("11111111-1111-1111-1111-111111111111".to_string(), 77, vec![0, 1], 3));
        // A vote taken back: no option, a higher count.
        let d = content::parse_data(&content::encode_data_with(26, &encode_vote("11111111-1111-1111-1111-111111111111", 77, &[], 4), 7, None));
        assert!(d.poll_vote);
        assert_eq!(d.vote.unwrap().2, Vec::<u32>::new());
        // The end of a poll, read back as such.
        let d = content::parse_data(&content::encode_data_with(25, &encode_terminate(77), 8, None));
        assert_eq!(d.poll_end, Some(77));
    }
}
