//! The message history a phone hands to a newly linked device ("Transfer message history").
//!
//! At linking, the phone puts a one-time 32-byte key in the ProvisionMessage (field 14). It
//! then exports its history as one archive, uploads it to Signal's CDN and tells the server
//! where it is; this device asks for it (signal/history.rs), downloads and opens it here.
//!
//! Archive = IV (16) ‖ AES-256-CBC (PKCS#7) ‖ HMAC-SHA256 (32) of IV and ciphertext. The keys
//! come from the one-time key: backup ID = HKDF-SHA256(key, info "20241024_SIGNAL_BACKUP_ID:" ‖
//! ACI as 16 bytes, 16 bytes), then HKDF-SHA256(key, info
//! "20241007_SIGNAL_BACKUP_ENCRYPT_MESSAGE_BACKUP:" ‖ backup ID, 64 bytes) = HMAC key ‖ AES
//! key. Decrypted, it is a gzip stream (zeros may follow it) of varint-length-prefixed
//! protobuf messages: BackupInfo, then Frames (recipients, chats, chat items…), field numbers
//! of Signal's public Backup.proto. Written for Mosaik from that format description; no code
//! from Signal's libraries or from bridges.

use std::io::{BufRead, BufReader, Read};

use super::content::{self, Attachment, Range};
use super::crypto::{self, Res};
use crate::tt::pb::{Msg, Val};

/// The first bytes of the newer, forward-secret backup files (remote backups). Link-and-sync
/// archives come without it; a file that has it is refused with a clear error.
const MAGIC: &[u8] = b"SBACKUP\x01";

/// The largest single frame read (a chat item with a long text stays far below).
const MAX_FRAME: u64 = 8 << 20;

/// The backup ID of a backup key for an account (16 bytes).
pub fn backup_id(backup_key: &[u8], aci: &str) -> Vec<u8> {
    let mut info = b"20241024_SIGNAL_BACKUP_ID:".to_vec();
    info.extend(content::uuid_bytes(aci));
    crypto::hkdf(None, backup_key, &info, 16)
}

/// (HMAC key, AES key) of an archive, from the one-time key and the account's ACI.
pub fn archive_keys(backup_key: &[u8], aci: &str) -> ([u8; 32], [u8; 32]) {
    let mut info = b"20241007_SIGNAL_BACKUP_ENCRYPT_MESSAGE_BACKUP:".to_vec();
    info.extend(backup_id(backup_key, aci));
    let k = crypto::hkdf(None, backup_key, &info, 64);
    let (mut mac, mut aes) = ([0u8; 32], [0u8; 32]);
    mac.copy_from_slice(&k[..32]);
    aes.copy_from_slice(&k[32..]);
    (mac, aes)
}

/// The decrypted archive (still gzip): MAC first, then AES-256-CBC.
pub fn open(blob: &[u8], mac_key: &[u8; 32], aes_key: &[u8; 32]) -> Res<Vec<u8>> {
    if blob.starts_with(MAGIC) {
        return Err("This history archive uses a newer format Mosaik doesn't read yet.".into());
    }
    if blob.len() < 16 + 16 + 32 {
        return Err("history archive cut short".into());
    }
    let (body, mac) = blob.split_at(blob.len() - 32);
    if !crypto::ct_eq(&crypto::hmac256(mac_key, &[body]), mac) {
        return Err("history archive: bad MAC (not for this device, or damaged)".into());
    }
    crypto::cbc_decrypt(aes_key, &body[..16], &body[16..])
}

/// An archive as a phone makes one (tests, and to check `open` against).
#[cfg(test)]
pub fn seal(plain_gz: &[u8], mac_key: &[u8; 32], aes_key: &[u8; 32]) -> Res<Vec<u8>> {
    let iv = crypto::random::<16>();
    let mut blob = iv.to_vec();
    blob.extend(crypto::cbc_encrypt(aes_key, &iv, plain_gz)?);
    let mac = crypto::hmac256(mac_key, &[&blob]);
    blob.extend_from_slice(&mac);
    Ok(blob)
}

// ---- Frames ----

/// The archive's messages one by one, from its decrypted (gzip) bytes.
pub struct Frames<'a> {
    r: BufReader<flate2::read::GzDecoder<&'a [u8]>>,
}

impl<'a> Frames<'a> {
    pub fn new(gz: &'a [u8]) -> Frames<'a> {
        Frames { r: BufReader::new(flate2::read::GzDecoder::new(gz)) }
    }

    fn varint(&mut self) -> Res<Option<u64>> {
        let (mut v, mut shift) = (0u64, 0u32);
        loop {
            let buf = self.r.fill_buf().map_err(|e| format!("history archive: {e}"))?;
            let Some(&c) = buf.first() else {
                return if shift == 0 { Ok(None) } else { Err("history archive cut short".into()) };
            };
            self.r.consume(1);
            v |= u64::from(c & 0x7f) << shift;
            if c < 0x80 {
                return Ok(Some(v));
            }
            shift += 7;
            if shift > 63 {
                return Err("history archive: bad length".into());
            }
        }
    }

    /// The next message's bytes; None at the end.
    pub fn next_raw(&mut self) -> Res<Option<Vec<u8>>> {
        loop {
            let Some(n) = self.varint()? else { return Ok(None) };
            if n == 0 {
                continue;
            }
            if n > MAX_FRAME {
                return Err("history archive: frame too large".into());
            }
            let mut b = vec![0u8; n as usize];
            self.r.read_exact(&mut b).map_err(|e| format!("history archive: {e}"))?;
            return Ok(Some(b));
        }
    }
}

// ---- What the frames say ----

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub version: u64,
    pub time_ms: u64,
}

pub fn parse_info(b: &[u8]) -> Info {
    let m = Msg::parse(b);
    Info { version: m.num(1), time_ms: m.num(2) }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Who {
    /// The account itself.
    Me,
    Contact(Contact),
    Group(Group),
    /// Release notes, story lists, call links: nothing to import.
    Other,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Contact {
    pub aci: String,
    pub number: String,
    /// The name the user gave (nickname, else the phone's contact name).
    pub name: String,
    /// Their profile's name.
    pub profile: String,
    pub profile_key: Vec<u8>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Group {
    pub master_key: Vec<u8>,
    pub title: String,
    pub revision: u32,
    pub members: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chat {
    pub id: u64,
    pub recipient: u64,
    pub archived: bool,
    pub pinned: bool,
    /// Muted until (ms); i64::MAX: for ever.
    pub mute_until: u64,
    pub marked_unread: bool,
    /// The disappearing-messages timer (ms, 0: off) and its version.
    pub expire_timer_ms: u64,
    pub expire_timer_version: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reaction {
    pub emoji: String,
    pub author: u64,
    pub ts: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Quote {
    /// The quoted message's sent time (0: not found when it was quoted).
    pub ts: u64,
    pub author: u64,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Body {
    /// Text, files, a quote (`long_text`: the whole text, as a file, when it is long).
    Standard { text: String, ranges: Vec<Range>, quote: Option<Quote>, files: Vec<Attachment>, long_text: Option<Attachment> },
    Contact(Vec<String>),
    Sticker { emoji: String, data: Option<Attachment> },
    /// Deleted for everyone.
    Deleted,
    ViewOnce(Option<Attachment>),
    Poll { question: String, options: Vec<String>, multiple: bool },
    Gift,
    Payment,
    /// Chat events (group changes, calls, safety numbers…), story replies: not imported.
    #[default]
    Skipped,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    pub chat: u64,
    pub author: u64,
    pub sent: u64,
    /// When it disappears (0: it doesn't).
    pub expires_at: u64,
    /// Its own disappearing timer (ms, 0: none) and when it started (ms, 0: not yet, it starts
    /// once read): the message's, not the chat's current timer.
    pub expires_in_ms: u64,
    pub expire_start: u64,
    pub incoming: bool,
    /// Incoming: read on the phone. Outgoing: always.
    pub read: bool,
    /// Earlier versions, oldest first (the item itself is the latest).
    pub revisions: Vec<Item>,
    pub body: Body,
    pub reactions: Vec<Reaction>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// The account's own profile name.
    Account { name: String },
    Recipient { id: u64, who: Who },
    Chat(Chat),
    Item(Item),
    Other,
}

fn has(m: &Msg, f: u32) -> bool {
    m.0.iter().any(|(n, _)| *n == f)
}

fn join_name(given: String, family: String) -> String {
    match (given.trim(), family.trim()) {
        ("", f) => f.to_string(),
        (g, "") => g.to_string(),
        (g, f) => format!("{g} {f}"),
    }
}

fn parse_contact(m: &Msg) -> Contact {
    let nick = m.msg(16);
    let nickname = join_name(nick.str(1), nick.str(2));
    let system = join_name(m.str(18), m.str(19));
    let name = [nickname, m.str(20), system].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
    Contact {
        aci: content::uuid(m.bytes(1)),
        number: if has(m, 4) { format!("+{}", m.num(4)) } else { String::new() },
        name,
        profile: join_name(m.str(11), m.str(12)),
        profile_key: m.bytes(9).to_vec(),
    }
}

fn parse_group(m: &Msg) -> Group {
    let snap = m.msg(5);
    Group {
        master_key: m.bytes(1).to_vec(),
        title: snap.msg(2).str(1),
        revision: snap.num(6) as u32,
        members: snap.all(7).into_iter().map(|b| content::uuid(Msg::parse(b).bytes(1))).filter(|a| !a.is_empty()).collect(),
    }
}

fn parse_recipient(m: &Msg) -> Frame {
    let who = if has(m, 2) {
        Who::Contact(parse_contact(&m.msg(2)))
    } else if has(m, 3) {
        Who::Group(parse_group(&m.msg(3)))
    } else if has(m, 5) {
        Who::Me
    } else {
        Who::Other
    };
    Frame::Recipient { id: m.num(1), who }
}

fn parse_range(b: &[u8]) -> Range {
    let m = Msg::parse(b);
    Range { start: m.num(1) as u32, length: m.num(2) as u32, mention: content::uuid(m.bytes(3)), style: m.num(4) as u32 }
}

/// A FilePointer, as the attachment the rest of the Signal code downloads.
pub fn parse_file(b: &[u8]) -> Attachment {
    let m = Msg::parse(b);
    let l = m.msg(13);
    let duration = m.0.iter().find_map(|(n, v)| match (n, v) {
        (15, Val::Num(x)) => Some(f32::from_bits(*x as u32)),
        _ => None,
    });
    Attachment {
        cdn_key: l.str(4),
        cdn_number: l.num(5) as u32,
        content_type: m.str(4),
        key: l.bytes(1).to_vec(),
        size: l.num(3),
        digest: l.bytes(11).to_vec(),
        plaintext_hash: l.bytes(10).to_vec(),
        file_name: m.str(7),
        width: m.num(8) as u32,
        height: m.num(9) as u32,
        caption: m.str(10),
        blur_hash: m.str(11),
        duration_s: duration.unwrap_or(0.0),
        ..Default::default()
    }
}

/// A MessageAttachment (a FilePointer and how it is shown).
fn parse_message_attachment(b: &[u8]) -> Attachment {
    let m = Msg::parse(b);
    let mut a = parse_file(m.bytes(1));
    a.flags = match m.num(2) {
        1 => content::FLAG_VOICE,
        3 => content::FLAG_GIF,
        _ => 0,
    };
    a.client_uuid = m.bytes(4).to_vec();
    a
}

fn parse_reactions(m: &Msg, f: u32) -> Vec<Reaction> {
    let mut v: Vec<(u64, Reaction)> = m
        .all(f)
        .into_iter()
        .map(|b| {
            let r = Msg::parse(b);
            (r.num(4), Reaction { emoji: r.str(1), author: r.num(2), ts: r.num(3) })
        })
        .filter(|(_, r)| !r.emoji.is_empty())
        .collect();
    v.sort_by_key(|(order, _)| *order);
    v.into_iter().map(|(_, r)| r).collect()
}

fn parse_item(b: &[u8]) -> Item {
    let m = Msg::parse(b);
    let (incoming, read) = if has(&m, 8) { (true, m.msg(8).num(3) != 0) } else { (false, true) };
    let expires_at = match (m.num(4), m.num(5)) {
        (start, len) if start > 0 && len > 0 => start.saturating_add(len),
        _ => 0,
    };
    let (body, reactions) = if has(&m, 11) {
        let s = m.msg(11);
        let text = s.msg(2);
        let quote = has(&s, 1).then(|| {
            let q = s.msg(1);
            Quote { ts: q.num(1), author: q.num(2), text: q.msg(3).str(1) }
        });
        let body = Body::Standard {
            text: text.str(1),
            ranges: text.all(2).into_iter().map(parse_range).collect(),
            quote,
            files: s.all(3).into_iter().map(parse_message_attachment).collect(),
            long_text: has(&s, 5).then(|| {
                let mut a = parse_file(s.bytes(5));
                a.content_type = content::LONG_TEXT.into();
                a
            }),
        };
        (body, parse_reactions(&s, 6))
    } else if has(&m, 12) {
        let c = m.msg(12);
        let n = c.msg(1).msg(1);
        let name = [join_name(n.str(1), n.str(2)), n.str(6)].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| "Contact".into());
        (Body::Contact(vec![name]), parse_reactions(&c, 2))
    } else if has(&m, 13) {
        let s = m.msg(13);
        let st = s.msg(1);
        let data = has(&st, 5).then(|| {
            let mut a = parse_file(st.bytes(5));
            if a.content_type.is_empty() {
                a.content_type = "image/webp".into();
            }
            a
        });
        (Body::Sticker { emoji: st.str(4), data }, parse_reactions(&s, 2))
    } else if has(&m, 14) || has(&m, 22) {
        (Body::Deleted, vec![])
    } else if has(&m, 18) {
        let v = m.msg(18);
        let a = has(&v, 1).then(|| parse_message_attachment(v.bytes(1))).filter(|a| !a.key.is_empty());
        (Body::ViewOnce(a), parse_reactions(&v, 2))
    } else if has(&m, 20) {
        let p = m.msg(20);
        let options = p.all(3).into_iter().map(|o| Msg::parse(o).str(1)).collect();
        (Body::Poll { question: p.str(1), options, multiple: p.num(2) != 0 }, parse_reactions(&p, 5))
    } else if has(&m, 17) {
        (Body::Gift, vec![])
    } else if has(&m, 16) {
        (Body::Payment, vec![])
    } else {
        (Body::Skipped, vec![])
    };
    Item {
        chat: m.num(1),
        author: m.num(2),
        sent: m.num(3),
        expires_at,
        expires_in_ms: m.num(5),
        expire_start: m.num(4),
        incoming,
        read,
        revisions: m.all(6).into_iter().map(parse_item).collect(),
        body,
        reactions,
    }
}

pub fn parse_frame(b: &[u8]) -> Frame {
    let m = Msg::parse(b);
    if has(&m, 1) {
        let a = m.msg(1);
        Frame::Account { name: join_name(a.str(4), a.str(5)) }
    } else if has(&m, 2) {
        parse_recipient(&m.msg(2))
    } else if has(&m, 3) {
        let c = m.msg(3);
        Frame::Chat(Chat {
            id: c.num(1),
            recipient: c.num(2),
            archived: c.num(3) != 0,
            pinned: has(&c, 4) && c.num(4) > 0,
            mute_until: c.num(6),
            marked_unread: c.num(7) != 0,
            expire_timer_ms: c.num(5),
            expire_timer_version: c.num(10) as u32,
        })
    } else if has(&m, 4) {
        Frame::Item(parse_item(m.bytes(4)))
    } else {
        Frame::Other
    }
}

/// Builds archives the way a phone does (offline tests): protobuf of the frames, gzip, then
/// `seal`. Mosaik's own encoder, from the same field numbers.
#[cfg(test)]
pub mod encode {
    use std::io::Write;

    use crate::tt::pb;

    pub fn frames(info: &[u8], frames: &[Vec<u8>]) -> Vec<u8> {
        let mut raw = Vec::new();
        for f in std::iter::once(info).chain(frames.iter().map(Vec::as_slice)) {
            pb::varint(f.len() as u64, &mut raw);
            raw.extend_from_slice(f);
        }
        let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&raw).unwrap();
        let mut gz = z.finish().unwrap();
        // The phone pads the compressed stream with zeros.
        gz.extend_from_slice(&[0u8; 23]);
        gz
    }

    pub fn info(version: u64, time_ms: u64) -> Vec<u8> {
        let mut b = Vec::new();
        pb::num(&mut b, 1, version);
        pb::num(&mut b, 2, time_ms);
        b
    }

    fn frame(field: u32, inner: &[u8]) -> Vec<u8> {
        let mut b = Vec::new();
        pb::bytes(&mut b, field, inner);
        b
    }

    pub fn account(given: &str, family: &str) -> Vec<u8> {
        let mut a = Vec::new();
        pb::bytes(&mut a, 4, given.as_bytes());
        pb::bytes(&mut a, 5, family.as_bytes());
        frame(1, &a)
    }

    pub fn me(id: u64) -> Vec<u8> {
        let mut r = Vec::new();
        pb::num(&mut r, 1, id);
        pb::bytes(&mut r, 5, &[]);
        frame(2, &r)
    }

    pub fn contact(id: u64, aci: &[u8], e164: u64, system_given: &str, profile_given: &str) -> Vec<u8> {
        let mut c = Vec::new();
        pb::bytes(&mut c, 1, aci);
        pb::num(&mut c, 4, e164);
        pb::bytes(&mut c, 7, &[]);
        if !profile_given.is_empty() {
            pb::bytes(&mut c, 11, profile_given.as_bytes());
        }
        if !system_given.is_empty() {
            pb::bytes(&mut c, 18, system_given.as_bytes());
        }
        let mut r = Vec::new();
        pb::num(&mut r, 1, id);
        pb::bytes(&mut r, 2, &c);
        frame(2, &r)
    }

    pub fn group(id: u64, master_key: &[u8], title: &str, members: &[&[u8]]) -> Vec<u8> {
        let mut t = Vec::new();
        pb::bytes(&mut t, 1, title.as_bytes());
        let mut snap = Vec::new();
        pb::bytes(&mut snap, 2, &t);
        pb::num(&mut snap, 6, 3);
        for m in members {
            let mut mm = Vec::new();
            pb::bytes(&mut mm, 1, m);
            pb::num(&mut mm, 2, 1);
            pb::bytes(&mut snap, 7, &mm);
        }
        let mut g = Vec::new();
        pb::bytes(&mut g, 1, master_key);
        pb::bytes(&mut g, 5, &snap);
        let mut r = Vec::new();
        pb::num(&mut r, 1, id);
        pb::bytes(&mut r, 3, &g);
        frame(2, &r)
    }

    pub fn chat(id: u64, recipient: u64, archived: bool, pinned: Option<u32>, marked_unread: bool) -> Vec<u8> {
        let mut c = Vec::new();
        pb::num(&mut c, 1, id);
        pb::num(&mut c, 2, recipient);
        if archived {
            pb::num(&mut c, 3, 1);
        }
        if let Some(p) = pinned {
            pb::num(&mut c, 4, u64::from(p));
        }
        if marked_unread {
            pb::num(&mut c, 7, 1);
        }
        frame(3, &c)
    }

    /// (style or mention ACI) ranges of a text.
    pub fn text(body: &str, styles: &[(u32, u32, u32)], mentions: &[(u32, u32, &[u8])]) -> Vec<u8> {
        let mut t = Vec::new();
        pb::bytes(&mut t, 1, body.as_bytes());
        for (start, len, style) in styles {
            let mut r = Vec::new();
            pb::num(&mut r, 1, u64::from(*start));
            pb::num(&mut r, 2, u64::from(*len));
            pb::num(&mut r, 4, u64::from(*style));
            pb::bytes(&mut t, 2, &r);
        }
        for (start, len, aci) in mentions {
            let mut r = Vec::new();
            pb::num(&mut r, 1, u64::from(*start));
            pb::num(&mut r, 2, u64::from(*len));
            pb::bytes(&mut r, 3, aci);
            pb::bytes(&mut t, 2, &r);
        }
        t
    }

    pub fn reaction(emoji: &str, author: u64, ts: u64, order: u64) -> Vec<u8> {
        let mut r = Vec::new();
        pb::bytes(&mut r, 1, emoji.as_bytes());
        pb::num(&mut r, 2, author);
        pb::num(&mut r, 3, ts);
        pb::num(&mut r, 4, order);
        r
    }

    pub fn quote(ts: u64, author: u64, text: &str) -> Vec<u8> {
        let mut t = Vec::new();
        pb::bytes(&mut t, 1, text.as_bytes());
        let mut q = Vec::new();
        pb::num(&mut q, 1, ts);
        pb::num(&mut q, 2, author);
        pb::bytes(&mut q, 3, &t);
        pb::num(&mut q, 5, 1);
        q
    }

    /// A FilePointer still on the transit CDN.
    pub fn file(content_type: &str, cdn: u32, cdn_key: &str, key: &[u8], size: u32, plaintext_hash: &[u8], w: u32, h: u32) -> Vec<u8> {
        let mut l = Vec::new();
        pb::bytes(&mut l, 1, key);
        pb::num(&mut l, 3, u64::from(size));
        pb::bytes(&mut l, 4, cdn_key.as_bytes());
        pb::num(&mut l, 5, u64::from(cdn));
        pb::bytes(&mut l, 10, plaintext_hash);
        let mut f = Vec::new();
        pb::bytes(&mut f, 4, content_type.as_bytes());
        pb::num(&mut f, 8, u64::from(w));
        pb::num(&mut f, 9, u64::from(h));
        pb::bytes(&mut f, 13, &l);
        f
    }

    pub fn standard(text: Option<&[u8]>, quote: Option<&[u8]>, files: &[Vec<u8>], reactions: &[Vec<u8>]) -> Vec<u8> {
        let mut s = Vec::new();
        if let Some(q) = quote {
            pb::bytes(&mut s, 1, q);
        }
        if let Some(t) = text {
            pb::bytes(&mut s, 2, t);
        }
        for f in files {
            let mut a = Vec::new();
            pb::bytes(&mut a, 1, f);
            pb::num(&mut a, 3, 1);
            pb::bytes(&mut s, 3, &a);
        }
        for r in reactions {
            pb::bytes(&mut s, 6, r);
        }
        s
    }

    /// Direction: Some(read) incoming, None outgoing. `kind`: the oneof field of the body.
    pub fn item_raw(chat: u64, author: u64, sent: u64, incoming: Option<bool>, kind: u32, body: &[u8], revisions: &[Vec<u8>]) -> Vec<u8> {
        let mut i = Vec::new();
        pb::num(&mut i, 1, chat);
        pb::num(&mut i, 2, author);
        pb::num(&mut i, 3, sent);
        for r in revisions {
            pb::bytes(&mut i, 6, r);
        }
        match incoming {
            Some(read) => {
                let mut d = Vec::new();
                pb::num(&mut d, 1, sent + 1000);
                if read {
                    pb::num(&mut d, 3, 1);
                }
                pb::bytes(&mut i, 8, &d);
            }
            None => {
                let mut st = Vec::new();
                pb::num(&mut st, 2, sent + 500);
                pb::bytes(&mut st, 6, &[]);
                let mut d = Vec::new();
                pb::bytes(&mut d, 1, &st);
                pb::bytes(&mut i, 9, &d);
            }
        }
        pb::bytes(&mut i, kind, body);
        i
    }

    pub fn item(chat: u64, author: u64, sent: u64, incoming: Option<bool>, kind: u32, body: &[u8], revisions: &[Vec<u8>]) -> Vec<u8> {
        frame(4, &item_raw(chat, author, sent, incoming, kind, body, revisions))
    }
}

#[cfg(test)]
mod tests {
    use super::encode as e;
    use super::*;

    const ACI: &str = "0e2a4c6e-8a0b-4c0d-9e0f-101112131415";

    #[test]
    fn keys_are_stable_and_separate() {
        let key = [7u8; 32];
        let id = backup_id(&key, ACI);
        assert_eq!(id.len(), 16);
        assert_ne!(backup_id(&key, "11111111-1111-1111-1111-111111111111"), id);
        let (mac, aes) = archive_keys(&key, ACI);
        assert_ne!(mac, aes);
        assert_eq!(archive_keys(&key, ACI), (mac, aes));
    }

    #[test]
    fn archive_round_trip_and_checks() {
        let (mac, aes) = archive_keys(&[3u8; 32], ACI);
        let gz = e::frames(&e::info(1, 42), &[e::me(1), e::chat(5, 1, false, None, false)]);
        let blob = seal(&gz, &mac, &aes).unwrap();
        let plain = open(&blob, &mac, &aes).unwrap();
        assert_eq!(plain, gz);
        // Another account's keys, a flipped byte, the newer format: refused.
        let (mac2, aes2) = archive_keys(&[3u8; 32], "11111111-1111-1111-1111-111111111111");
        assert!(open(&blob, &mac2, &aes2).is_err());
        let mut bad = blob.clone();
        bad[20] ^= 1;
        assert!(open(&bad, &mac, &aes).is_err());
        let mut newer = MAGIC.to_vec();
        newer.extend(&blob);
        assert!(open(&newer, &mac, &aes).unwrap_err().contains("newer format"));
        // The frames come out in order, the zero padding after the gzip stream ignored.
        let mut f = Frames::new(&plain);
        assert_eq!(parse_info(&f.next_raw().unwrap().unwrap()), Info { version: 1, time_ms: 42 });
        assert_eq!(parse_frame(&f.next_raw().unwrap().unwrap()), Frame::Recipient { id: 1, who: Who::Me });
        assert!(matches!(parse_frame(&f.next_raw().unwrap().unwrap()), Frame::Chat(Chat { id: 5, recipient: 1, .. })));
        assert_eq!(f.next_raw().unwrap(), None);
    }

    #[test]
    fn frames_read_as_the_proto_says() {
        let aci = [0x11u8; 16];
        let c = parse_frame(&e::contact(2, &aci, 41790000000, "Alice", "Ali"));
        let Frame::Recipient { id: 2, who: Who::Contact(c) } = c else { panic!("{c:?}") };
        assert_eq!((c.aci.as_str(), c.number.as_str(), c.name.as_str(), c.profile.as_str()),
                   ("11111111-1111-1111-1111-111111111111", "+41790000000", "Alice", "Ali"));
        let g = parse_frame(&e::group(3, &[9u8; 32], "Team", &[&aci]));
        let Frame::Recipient { who: Who::Group(g), .. } = g else { panic!() };
        assert_eq!((g.title.as_str(), g.revision, g.members.len()), ("Team", 3, 1));
        assert_eq!(parse_frame(&e::account("Me", "Myself")), Frame::Account { name: "Me Myself".into() });

        let text = e::text("hi bold", &[(3, 4, 1)], &[]);
        let photo = e::file("image/jpeg", 3, "cdnkey", &[1u8; 64], 1234, &[2u8; 32], 640, 480);
        let s = e::standard(Some(&text), Some(&e::quote(100, 2, "earlier")), &[photo], &[e::reaction("👍", 2, 300, 2), e::reaction("❤️", 1, 200, 1)]);
        let Frame::Item(i) = parse_frame(&e::item(5, 2, 1000, Some(false), 11, &s, &[])) else { panic!() };
        assert!(i.incoming && !i.read);
        assert_eq!((i.chat, i.author, i.sent), (5, 2, 1000));
        assert_eq!(i.reactions.iter().map(|r| r.emoji.as_str()).collect::<Vec<_>>(), ["❤️", "👍"]);
        let Body::Standard { text, ranges, quote, files, long_text } = i.body else { panic!() };
        assert_eq!((text.as_str(), ranges[0].style, ranges[0].start, long_text), ("hi bold", 1, 3, None));
        assert_eq!(quote, Some(Quote { ts: 100, author: 2, text: "earlier".into() }));
        assert_eq!((files[0].cdn_key.as_str(), files[0].cdn_number, files[0].size, files[0].width), ("cdnkey", 3, 1234, 640));
        assert_eq!((files[0].key.len(), files[0].plaintext_hash.len()), (64, 32));

        let Frame::Item(d) = parse_frame(&e::item(5, 1, 2000, None, 14, &[], &[])) else { panic!() };
        assert_eq!((d.body, d.incoming, d.read), (Body::Deleted, false, true));
        let Frame::Item(u) = parse_frame(&e::item(5, 1, 3000, None, 15, &[1, 2], &[])) else { panic!() };
        assert_eq!(u.body, Body::Skipped);
    }
}
