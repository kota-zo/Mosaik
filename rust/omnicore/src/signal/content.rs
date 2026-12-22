//! What a decrypted Signal message says: the Envelope around it, then its Content (a chat
//! message, a sync message from our own phone, receipts, typing, an edit), read field by field
//! (field numbers of Signal's public SignalService.proto). Plus the formatting of a message's
//! text for the app (bold, italics, spoilers… come as ranges over the text).

use crate::tt::pb::{self, Msg};

/// Envelope types.
pub const ENV_DOUBLE_RATCHET: u64 = 1;
pub const ENV_PREKEY: u64 = 3;
pub const ENV_SERVER_RECEIPT: u64 = 5;
pub const ENV_SEALED: u64 = 6;
pub const ENV_PLAINTEXT: u64 = 8;

/// The "this is a long text" attachment type.
pub const LONG_TEXT: &str = "text/x-signal-plain";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A UUID as text (lowercase, with dashes); "" when it isn't 16 bytes.
pub fn uuid(b: &[u8]) -> String {
    if b.len() != 16 {
        return String::new();
    }
    let h = hex(b);
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// A service ID from its text or binary field: an ACI as its UUID, a PNI as "PNI:<uuid>".
pub fn service_id(text: &str, bin: &[u8]) -> String {
    if !text.is_empty() {
        return match text.get(..4) {
            Some(p) if p.eq_ignore_ascii_case("PNI:") => format!("PNI:{}", text[4..].to_ascii_lowercase()),
            _ => text.to_ascii_lowercase(),
        };
    }
    match bin.len() {
        16 => uuid(bin),
        17 if bin[0] == 1 => format!("PNI:{}", uuid(&bin[1..])),
        17 if bin[0] == 0 => uuid(&bin[1..]),
        _ => String::new(),
    }
}

/// The 16 bytes of a UUID written as text.
pub fn uuid_bytes(s: &str) -> Vec<u8> {
    let h: String = s.trim_start_matches("PNI:").chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if h.len() != 32 {
        return vec![];
    }
    (0..16).map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap_or(0)).collect()
}

fn has(m: &Msg, f: u32) -> bool {
    m.0.iter().any(|(n, _)| *n == f)
}

/// Repeated integers, packed or not.
fn nums(m: &Msg, f: u32) -> Vec<u64> {
    let mut out = m.nums(f);
    for packed in m.all(f) {
        let mut i = 0;
        while i < packed.len() {
            let (mut v, mut shift) = (0u64, 0u32);
            loop {
                let Some(&c) = packed.get(i) else { break };
                i += 1;
                if shift < 64 {
                    v |= u64::from(c & 0x7f) << shift;
                }
                shift += 7;
                if c < 0x80 {
                    break;
                }
            }
            out.push(v);
        }
    }
    out
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // parsed in full; not everything is shown yet
pub struct Envelope {
    pub kind: u64,
    pub source: String,
    pub source_device: u32,
    pub destination: String,
    pub timestamp: u64,
    pub server_timestamp: u64,
    pub content: Vec<u8>,
    pub server_guid: String,
    pub urgent: bool,
    pub story: bool,
    /// Our new phone-number identity (no "PNI:"), on the sync message of a number change.
    pub updated_pni: String,
}

pub fn parse_envelope(b: &[u8]) -> Envelope {
    let m = Msg::parse(b);
    Envelope {
        kind: m.num(1),
        source: service_id(&m.str(11), m.bytes(19)),
        source_device: m.num(7) as u32,
        destination: service_id(&m.str(13), m.bytes(20)),
        timestamp: m.num(5),
        server_timestamp: m.num(10),
        content: m.bytes(8).to_vec(),
        server_guid: if has(&m, 9) { m.str(9) } else { uuid(m.bytes(21)) },
        urgent: m.num(14) != 0,
        story: m.num(16) != 0,
        updated_pni: if has(&m, 15) { m.str(15).trim_start_matches("PNI:").to_ascii_lowercase() } else { uuid(m.bytes(22)) },
    }
}

// ---- Attachments ----

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Attachment {
    pub cdn_id: u64,
    pub cdn_key: String,
    pub cdn_number: u32,
    pub content_type: String,
    /// AES-256 key ‖ HMAC-SHA256 key (64 bytes).
    pub key: Vec<u8>,
    pub size: u64,
    pub digest: Vec<u8>,
    /// SHA-256 of the file (attachments of a transferred history carry it instead of a digest).
    pub plaintext_hash: Vec<u8>,
    pub file_name: String,
    pub flags: u32,
    pub width: u32,
    pub height: u32,
    pub caption: String,
    pub blur_hash: String,
    pub duration_s: f32,
    /// The sender's ID of this attachment (16 bytes): what a delete of one album photo names.
    pub client_uuid: Vec<u8>,
}

pub const FLAG_VOICE: u32 = 1;
pub const FLAG_GIF: u32 = 8;

impl Attachment {
    pub fn parse(b: &[u8]) -> Attachment {
        let m = Msg::parse(b);
        let duration = m.0.iter().find_map(|(n, v)| match (n, v) {
            (22, pb::Val::Num(x)) => Some(f32::from_bits(*x as u32)),
            _ => None,
        });
        Attachment {
            cdn_id: m.num(1),
            cdn_key: m.str(15),
            cdn_number: m.num(14) as u32,
            content_type: m.str(2),
            key: m.bytes(3).to_vec(),
            size: m.num(4),
            digest: m.bytes(6).to_vec(),
            plaintext_hash: Vec::new(),
            file_name: m.str(7),
            flags: m.num(8) as u32,
            width: m.num(9) as u32,
            height: m.num(10) as u32,
            caption: m.str(11),
            blur_hash: m.str(12),
            duration_s: duration.unwrap_or(0.0),
            client_uuid: m.bytes(20).to_vec(),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut o = Vec::new();
        if self.cdn_key.is_empty() {
            o.push(1 << 3 | 1);
            o.extend_from_slice(&self.cdn_id.to_le_bytes());
        }
        pb::bytes(&mut o, 2, self.content_type.as_bytes());
        pb::bytes(&mut o, 3, &self.key);
        pb::num(&mut o, 4, self.size);
        pb::bytes(&mut o, 6, &self.digest);
        if !self.file_name.is_empty() {
            pb::bytes(&mut o, 7, self.file_name.as_bytes());
        }
        if self.flags != 0 {
            pb::num(&mut o, 8, u64::from(self.flags));
        }
        if self.width > 0 {
            pb::num(&mut o, 9, u64::from(self.width));
            pb::num(&mut o, 10, u64::from(self.height));
        }
        if !self.caption.is_empty() {
            pb::bytes(&mut o, 11, self.caption.as_bytes());
        }
        pb::num(&mut o, 13, crate::inbox::now_ms() as u64);
        pb::num(&mut o, 14, u64::from(self.cdn_number));
        if !self.cdn_key.is_empty() {
            pb::bytes(&mut o, 15, self.cdn_key.as_bytes());
        }
        o
    }
}

// ---- Data messages ----

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Range {
    /// In UTF-16 code units, like the text's indexes on Signal's apps.
    pub start: u32,
    pub length: u32,
    /// A mention's ACI, or a style (1 bold, 2 italic, 3 spoiler, 4 strikethrough, 5 monospace).
    pub mention: String,
    pub style: u32,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // parsed in full; not everything is shown yet
pub struct Quote {
    pub id: u64,
    pub author: String,
    pub text: String,
    /// Styles and mentions of the quoted text.
    pub ranges: Vec<Range>,
}

#[derive(Debug, Clone, Default)]
pub struct Reaction {
    pub emoji: String,
    pub remove: bool,
    pub target_author: String,
    pub target_ts: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Sticker {
    pub emoji: String,
    pub data: Option<Attachment>,
    /// The pack it is from (16 bytes), the pack's key (32), its number in the pack.
    pub pack_id: Vec<u8>,
    pub pack_key: Vec<u8>,
    pub sticker_id: u32,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // parsed in full; not everything is shown yet
pub struct Preview {
    pub url: String,
    pub title: String,
    pub description: String,
    pub image: Option<Attachment>,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // parsed in full; not everything is shown yet
pub struct Poll {
    pub question: String,
    pub options: Vec<String>,
    pub multiple: bool,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // parsed in full; not everything is shown yet
pub struct Data {
    pub body: String,
    pub ranges: Vec<Range>,
    pub attachments: Vec<Attachment>,
    /// The group's master key (group messages).
    pub group_master_key: Vec<u8>,
    pub group_revision: u32,
    /// A group change that came with the message (serialized GroupChange).
    pub group_change: Vec<u8>,
    pub flags: u32,
    /// The chat's disappearing-messages timer (seconds, 0 = off) and its version (each change
    /// of the timer counts it up; 0 from older apps).
    pub expire_timer: u32,
    pub expire_timer_version: u32,
    /// Restored from a backup only (never on the wire): the message's own timer (seconds, 0:
    /// it doesn't disappear) and when it started (ms; 0: once read). Without it, the message
    /// takes `expire_timer`.
    pub history_expiry: Option<(u32, u64)>,
    pub profile_key: Vec<u8>,
    pub timestamp: u64,
    pub quote: Option<Quote>,
    pub contacts: Vec<String>,
    pub previews: Vec<Preview>,
    pub sticker: Option<Sticker>,
    pub view_once: bool,
    pub reaction: Option<Reaction>,
    /// The sent time of the sender's own message they delete for everyone.
    pub delete_ts: Option<u64>,
    pub group_call: bool,
    pub payment: bool,
    pub gift: bool,
    pub story_reply: bool,
    pub poll: Option<Poll>,
    pub poll_vote: bool,
    /// A vote: (poll's author, poll's sent time, options chosen, the voter's count of votes).
    pub vote: Option<(String, u64, Vec<u32>, u32)>,
    /// The sent time of the poll its author ended.
    pub poll_end: Option<u64>,
    /// A message pinned (true) or unpinned in the chat: (pinned or not, its author, its sent time).
    pub pin: Option<(bool, String, u64)>,
    /// A group admin's delete of someone's message for everyone: (its author, its sent time).
    pub admin_delete: Option<(String, u64)>,
}

pub const FLAG_END_SESSION: u32 = 1;
pub const FLAG_EXPIRATION_UPDATE: u32 = 2;
pub const FLAG_PROFILE_KEY_UPDATE: u32 = 4;

fn parse_range(b: &[u8]) -> Range {
    let m = Msg::parse(b);
    Range { start: m.num(1) as u32, length: m.num(2) as u32, mention: service_id(&m.str(3), m.bytes(5)), style: m.num(4) as u32 }
}

pub fn parse_data(b: &[u8]) -> Data {
    let m = Msg::parse(b);
    let group = m.msg(15);
    let quote = has(&m, 8).then(|| {
        let q = m.msg(8);
        Quote { id: q.num(1), author: service_id(&q.str(5), q.bytes(8)), text: q.str(3), ranges: q.all(6).into_iter().map(parse_range).collect() }
    });
    let reaction = has(&m, 16).then(|| {
        let r = m.msg(16);
        Reaction { emoji: r.str(1), remove: r.num(2) != 0, target_author: service_id(&r.str(4), r.bytes(6)), target_ts: r.num(5) }
    });
    let sticker = has(&m, 11).then(|| {
        let s = m.msg(11);
        Sticker { emoji: s.str(5), data: has(&s, 4).then(|| Attachment::parse(s.bytes(4))), pack_id: s.bytes(1).to_vec(), pack_key: s.bytes(2).to_vec(), sticker_id: s.num(3) as u32 }
    });
    let poll = has(&m, 24).then(|| {
        let p = m.msg(24);
        Poll { question: p.str(1), multiple: p.num(2) != 0, options: p.all(3).into_iter().map(|o| String::from_utf8_lossy(o).into_owned()).collect() }
    });
    Data {
        body: m.str(1),
        ranges: m.all(18).into_iter().map(parse_range).collect(),
        attachments: m.all(2).into_iter().map(Attachment::parse).collect(),
        group_master_key: group.bytes(1).to_vec(),
        group_revision: group.num(2) as u32,
        group_change: group.bytes(3).to_vec(),
        flags: m.num(4) as u32,
        expire_timer: m.num(5) as u32,
        expire_timer_version: m.num(23) as u32,
        history_expiry: None,
        profile_key: m.bytes(6).to_vec(),
        timestamp: m.num(7),
        quote,
        contacts: m
            .all(9)
            .into_iter()
            .map(|c| {
                let c = Msg::parse(c);
                let n = c.msg(1);
                let name = [n.str(1), n.str(2)].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" ");
                let number = c.all(3).first().map(|p| Msg::parse(p).str(1)).unwrap_or_default();
                if name.is_empty() { number } else if number.is_empty() { name } else { format!("{name} ({number})") }
            })
            .collect(),
        previews: m
            .all(10)
            .into_iter()
            .map(|p| {
                let p = Msg::parse(p);
                Preview { url: p.str(1), title: p.str(2), description: p.str(4), image: has(&p, 3).then(|| Attachment::parse(p.bytes(3))) }
            })
            .collect(),
        sticker,
        view_once: m.num(14) != 0,
        reaction,
        delete_ts: has(&m, 17).then(|| m.msg(17).num(1)),
        group_call: has(&m, 19),
        payment: has(&m, 20),
        gift: has(&m, 22),
        story_reply: has(&m, 21),
        poll,
        poll_vote: has(&m, 26),
        vote: has(&m, 26).then(|| {
            let v = m.msg(26);
            (service_id("", v.bytes(1)), v.num(2), nums(&v, 3).into_iter().map(|n| n as u32).collect(), v.num(4) as u32)
        }),
        poll_end: has(&m, 25).then(|| m.msg(25).num(1)),
        // PinMessage 27 / UnpinMessage 28 / AdminDelete 29 { targetAuthorAciBinary 1, targetSentTimestamp 2 }.
        pin: [(27, true), (28, false)].into_iter().find(|(f, _)| has(&m, *f)).map(|(f, on)| {
            let p = m.msg(f);
            (on, service_id("", p.bytes(1)), p.num(2))
        }),
        admin_delete: has(&m, 29).then(|| {
            let a = m.msg(29);
            (service_id("", a.bytes(1)), a.num(2))
        }),
    }
}

// ---- Content ----

#[derive(Debug, Clone, Default)]
pub struct Receipt {
    /// 0 delivered, 1 read, 2 viewed.
    pub kind: u64,
    pub timestamps: Vec<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct Typing {
    pub started: bool,
    pub group_id: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct Sent {
    pub destination: String,
    pub timestamp: u64,
    pub message: Option<Data>,
    pub edit: Option<(u64, Data)>,
    /// When the disappearing timer of this message started on the phone (ms, 0: unknown).
    pub expiration_start: u64,
}

/// The settings the phone syncs (Configuration).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Configuration {
    pub read_receipts: bool,
    pub typing_indicators: bool,
    pub link_previews: bool,
}

/// The phone's block list: people (ACIs) and groups (IDs).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Blocked {
    pub acis: Vec<String>,
    pub groups: Vec<Vec<u8>>,
}

/// A chat a DeleteForMe points at: a person (ACI) or a group (ID).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConversationId {
    pub aci: String,
    pub group_id: Vec<u8>,
}

/// What the user deleted on the phone, for them only.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeleteForMe {
    /// Messages, by (author, sent time).
    pub messages: Vec<(ConversationId, Vec<(String, u64)>)>,
    /// Whole chats: up to their newest messages (as the phone had them). Local-only deletes
    /// (chats the phone had nothing addressable in) are left out: they say nothing about the
    /// messages here, so they are not applied, as the bridge stopped applying them.
    pub chats: Vec<(ConversationId, Vec<(String, u64)>)>,
    /// One attachment of a message.
    pub attachments: Vec<AttachmentDelete>,
}

/// SyncMessage.DeleteForMe.AttachmentDelete { conversation 1, targetMessage 2, clientUuid 3,
/// fallbackDigest 4, fallbackPlaintextHash 5 }: which file of which message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttachmentDelete {
    pub conversation: ConversationId,
    pub message: (String, u64),
    pub client_uuid: Vec<u8>,
    pub digest: Vec<u8>,
    pub plaintext_hash: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // parsed in full; not everything is shown yet
pub struct Sync {
    pub sent: Option<Sent>,
    pub contacts: Option<Attachment>,
    /// (author, sent time) of messages read on the phone.
    pub read: Vec<(String, u64)>,
    pub viewed: Vec<(String, u64)>,
    pub request: Option<u64>,
    pub blocked: Option<Blocked>,
    pub fetch_latest: Option<u64>,
    /// The account entropy pool (Keys).
    pub keys: Option<String>,
    pub configuration: Option<Configuration>,
    pub message_request: Option<(String, Vec<u8>, u64)>,
    /// View-once media opened on the phone: (author, sent time).
    pub view_once_open: Vec<(String, u64)>,
    pub delete_for_me: Option<DeleteForMe>,
    /// Sticker packs installed (true) or removed on the phone: (pack ID, pack key, installed).
    pub sticker_packs: Vec<(Vec<u8>, Vec<u8>, bool)>,
    pub pni_change: Option<PniChange>,
    /// A one-to-one call the user made from the phone: (the person, when, video).
    pub call_made: Option<(String, u64, bool)>,
}

/// The phone changed our number: the new phone-number identity's keys, as the phone made them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PniChange {
    pub identity_public: Vec<u8>,
    pub identity_private: Vec<u8>,
    pub signed_prekey: Option<(u32, Vec<u8>)>,
    /// The last-resort Kyber pre-key: (ID, secret key without its type byte).
    pub kyber_prekey: Option<(u32, Vec<u8>)>,
    pub registration_id: Option<u32>,
    pub number: Option<String>,
}

/// libsignal's records: IdentityKeyPair { public 1, private 2 }; signed and Kyber pre-keys
/// { id 1, public 2, private 3, signature 4, timestamp 5 }.
fn parse_pni_change(b: &[u8]) -> PniChange {
    let m = Msg::parse(b);
    let id = Msg::parse(m.bytes(1));
    let record = |f: u32| {
        has(&m, f).then(|| {
            let r = Msg::parse(m.bytes(f));
            (r.num(1) as u32, r.bytes(3).to_vec())
        })
    };
    PniChange {
        identity_public: id.bytes(1).to_vec(),
        identity_private: id.bytes(2).to_vec(),
        signed_prekey: record(2),
        kyber_prekey: record(5).map(|(i, k)| (i, if k.len() == 3169 && k[0] == crate::signal::crypto::KYBER1024 { k[1..].to_vec() } else { k })),
        registration_id: has(&m, 3).then(|| m.num(3) as u32),
        number: has(&m, 4).then(|| m.str(4)),
    }
}

fn addressable(b: &[u8]) -> (String, u64) {
    let m = Msg::parse(b);
    (service_id(&m.str(1), m.bytes(4)), m.num(3))
}

fn conversation_id(b: &[u8]) -> ConversationId {
    let m = Msg::parse(b);
    ConversationId { aci: service_id(&m.str(1), m.bytes(4)), group_id: m.bytes(2).to_vec() }
}

fn parse_delete_for_me(b: &[u8]) -> DeleteForMe {
    let m = Msg::parse(b);
    let list = |r: &Msg, f: u32| r.all(f).into_iter().map(addressable).collect::<Vec<_>>();
    DeleteForMe {
        messages: m.all(1).into_iter().map(|d| { let d = Msg::parse(d); (conversation_id(d.bytes(1)), list(&d, 2)) }).collect(),
        chats: m
            .all(2)
            .into_iter()
            .map(|d| {
                let d = Msg::parse(d);
                let mut newest = list(&d, 2);
                newest.extend(list(&d, 4));
                (conversation_id(d.bytes(1)), newest)
            })
            .collect(),
        attachments: m
            .all(4)
            .into_iter()
            .map(|d| {
                let d = Msg::parse(d);
                AttachmentDelete {
                    conversation: conversation_id(d.bytes(1)),
                    message: addressable(d.bytes(2)),
                    client_uuid: d.bytes(3).to_vec(),
                    digest: d.bytes(4).to_vec(),
                    plaintext_hash: d.bytes(5).to_vec(),
                }
            })
            .collect(),
    }
}

/// SyncMessage.CallEvent { conversationId 1, timestamp 3, type 4 (1 audio, 2 video), direction 5
/// (2 outgoing), event 6 (1 accepted, 2 not accepted) }: only outgoing one-to-one calls that
/// rang (incoming ones came here as call messages already; group calls as group updates).
fn parse_call_event(b: &[u8]) -> Option<(String, u64, bool)> {
    let m = Msg::parse(b);
    let kind = m.num(4);
    if m.num(5) != 2 || !(kind == 1 || kind == 2) || !(m.num(6) == 1 || m.num(6) == 2) {
        return None;
    }
    let peer = service_id("", m.bytes(1));
    (!peer.is_empty()).then_some((peer, m.num(3), kind == 2))
}

fn parse_blocked(b: &[u8]) -> Blocked {
    let m = Msg::parse(b);
    let mut acis: Vec<String> = m.all(6).into_iter().map(|a| service_id("", Msg::parse(a).bytes(1))).collect();
    acis.extend(m.all(3).into_iter().map(|a| service_id(&String::from_utf8_lossy(a), &[])));
    acis.extend(m.all(4).into_iter().map(|a| service_id("", a)));
    acis.retain(|a| !a.is_empty());
    acis.sort();
    acis.dedup();
    let mut groups: Vec<Vec<u8>> = m.all(7).into_iter().map(|g| Msg::parse(g).bytes(1).to_vec()).collect();
    groups.extend(m.all(2).into_iter().map(<[u8]>::to_vec));
    groups.retain(|g| !g.is_empty());
    groups.sort();
    groups.dedup();
    Blocked { acis, groups }
}

#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // parsed in full; not everything is shown yet
pub struct Content {
    pub data: Option<Data>,
    pub sync: Option<Sync>,
    pub call: bool,
    /// What a one-to-one call message says, when it is worth a line in the chat.
    pub call_note: Option<CallNote>,
    pub null: bool,
    pub receipt: Option<Receipt>,
    pub typing: Option<Typing>,
    pub sender_key_distribution: Vec<u8>,
    pub decryption_error: Vec<u8>,
    pub story: bool,
    pub edit: Option<(u64, Data)>,
}

/// A line a call leaves in the chat.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CallNote {
    /// The peer is calling (video or not): the phone rings.
    Ringing { video: bool },
    /// The call ended without being answered elsewhere.
    Ended,
}

/// CallMessage { offer 1 { id 1, type 3 (1 video) }, hangup 7 { id 1, type 2 } }. The ICE
/// updates, answers and opaque messages that make up the rest of a call say nothing to show;
/// a hangup of type ACCEPTED (1) only tells the other devices that one of them answered.
fn parse_call(b: &[u8]) -> Option<CallNote> {
    let m = Msg::parse(b);
    if has(&m, 1) {
        return Some(CallNote::Ringing { video: m.msg(1).num(3) == 1 });
    }
    (has(&m, 7) && m.msg(7).num(2) != 1).then_some(CallNote::Ended)
}

fn parse_edit(b: &[u8]) -> (u64, Data) {
    let e = Msg::parse(b);
    (e.num(1), parse_data(e.bytes(2)))
}

fn read_list(m: &Msg, f: u32) -> Vec<(String, u64)> {
    m.all(f).into_iter().map(|r| { let r = Msg::parse(r); (service_id(&r.str(3), r.bytes(4)), r.num(2)) }).collect()
}

pub fn parse_sync(b: &[u8]) -> Sync {
    let m = Msg::parse(b);
    let sent = has(&m, 1).then(|| {
        let s = m.msg(1);
        let dest = service_id(&s.str(7), s.bytes(12));
        Sent {
            destination: if dest.is_empty() { s.str(1) } else { dest },
            timestamp: s.num(2),
            message: has(&s, 3).then(|| parse_data(s.bytes(3))),
            edit: has(&s, 10).then(|| parse_edit(s.bytes(10))),
            expiration_start: s.num(4),
        }
    });
    Sync {
        sent,
        contacts: has(&m, 2).then(|| Attachment::parse(m.msg(2).bytes(1))),
        read: read_list(&m, 5),
        viewed: read_list(&m, 16),
        request: has(&m, 4).then(|| m.msg(4).num(1)),
        blocked: has(&m, 6).then(|| parse_blocked(m.bytes(6))),
        fetch_latest: has(&m, 12).then(|| m.msg(12).num(1)),
        keys: has(&m, 13).then(|| m.msg(13).str(3)),
        configuration: has(&m, 9).then(|| {
            let c = m.msg(9);
            Configuration { read_receipts: c.num(1) != 0, typing_indicators: c.num(3) != 0, link_previews: c.num(6) != 0 }
        }),
        message_request: has(&m, 14).then(|| {
            let r = m.msg(14);
            (service_id(&r.str(2), r.bytes(5)), r.bytes(3).to_vec(), r.num(4))
        }),
        view_once_open: m.all(11).into_iter().map(|r| { let r = Msg::parse(r); (service_id(&r.str(3), r.bytes(4)), r.num(2)) }).collect(),
        delete_for_me: has(&m, 22).then(|| parse_delete_for_me(m.bytes(22))),
        sticker_packs: m.all(10).into_iter().map(|o| { let o = Msg::parse(o); (o.bytes(1).to_vec(), o.bytes(2).to_vec(), o.num(3) == 0) }).collect(),
        pni_change: has(&m, 18).then(|| parse_pni_change(m.bytes(18))),
        call_made: has(&m, 19).then(|| parse_call_event(m.bytes(19))).flatten(),
    }
}

pub fn parse_content(b: &[u8]) -> Content {
    let m = Msg::parse(b);
    Content {
        data: has(&m, 1).then(|| parse_data(m.bytes(1))),
        sync: has(&m, 2).then(|| parse_sync(m.bytes(2))),
        call: has(&m, 3),
        call_note: has(&m, 3).then(|| parse_call(m.bytes(3))).flatten(),
        null: has(&m, 4),
        receipt: has(&m, 5).then(|| {
            let r = m.msg(5);
            Receipt { kind: r.num(1), timestamps: nums(&r, 2) }
        }),
        typing: has(&m, 6).then(|| {
            let t = m.msg(6);
            Typing { started: t.num(2) == 0, group_id: t.bytes(3).to_vec() }
        }),
        sender_key_distribution: m.bytes(7).to_vec(),
        decryption_error: m.bytes(8).to_vec(),
        story: has(&m, 9),
        edit: has(&m, 11).then(|| parse_edit(m.bytes(11))),
    }
}

/// The encrypted new title in a group change, if it changes the title
/// (GroupChange.actions → Actions.modifyTitle → title).
pub fn group_change_title(change: &[u8]) -> Option<Vec<u8>> {
    let actions = Msg::parse(change).msg(1);
    has(&actions, 10).then(|| actions.msg(10).bytes(1).to_vec())
}

/// A group attribute blob's title (GroupAttributeBlob.title).
pub fn attribute_title(blob: &[u8]) -> String {
    Msg::parse(blob).str(1)
}

/// One person of the phone's contact list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContactDetails {
    pub aci: String,
    pub number: String,
    pub name: String,
    /// Their picture (JPEG/PNG bytes), when the phone has one.
    pub avatar: Vec<u8>,
    /// Their chat's place in the phone's chat list (None: no chat with them there).
    pub inbox_position: Option<u32>,
    /// Their chat's disappearing-messages timer (seconds) and its version.
    pub expire_timer: u32,
    pub expire_timer_version: u32,
}

/// Contact details of the phone's contact list (a stream of length-prefixed ContactDetails,
/// each followed by its avatar's bytes).
pub fn parse_contacts(mut b: &[u8]) -> Vec<ContactDetails> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let (mut len, mut shift, mut i) = (0usize, 0u32, 0usize);
        loop {
            let Some(&c) = b.get(i) else { return out };
            i += 1;
            len |= usize::from(c & 0x7f) << shift;
            shift += 7;
            if c < 0x80 || shift > 28 {
                break;
            }
        }
        let Some(rec) = b.get(i..i + len) else { return out };
        let m = Msg::parse(rec);
        let avatar_len = m.msg(3).num(2) as usize;
        let rest = &b[i + len..];
        let avatar = rest.get(..avatar_len).unwrap_or(&[]).to_vec();
        out.push(ContactDetails {
            aci: service_id(&m.str(9), m.bytes(13)),
            number: m.str(1),
            name: m.str(2),
            avatar,
            inbox_position: has(&m, 10).then(|| m.num(10) as u32),
            expire_timer: m.num(8) as u32,
            expire_timer_version: m.num(12) as u32,
        });
        b = rest.get(avatar_len..).unwrap_or(&[]);
    }
    out
}

// ---- Building messages ----

/// A DataMessage with text (WhatsApp-style markers turned into style ranges), an optional
/// quote, attachments and the group it goes to.
pub struct Outgoing<'a> {
    pub timestamp: u64,
    pub text: &'a str,
    pub quote: Option<(u64, &'a str, &'a str)>,
    pub attachments: &'a [Attachment],
    pub group: Option<(&'a [u8], u32)>,
    pub profile_key: &'a [u8],
}

/// Signal's longest message body: a longer text goes whole as a file (`LONG_TEXT`), the body
/// keeping its start.
pub const MAX_BODY: usize = 2000;

/// The start of a long text that stays the body (at most [MAX_BODY] bytes, cut between
/// characters), and the ranges that fit in it (cut at its end).
pub fn short_body(body: &str, ranges: &[Range]) -> (String, Vec<Range>) {
    if body.len() <= MAX_BODY {
        return (body.to_string(), ranges.to_vec());
    }
    let mut end = MAX_BODY;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    let short = body[..end].to_string();
    let units = short.encode_utf16().count() as u32;
    let kept = ranges
        .iter()
        .filter(|r| r.start < units)
        .map(|r| Range { length: r.length.min(units - r.start), ..r.clone() })
        .collect();
    (short, kept)
}

/// Adds a link preview (url, title, description, picture) to an encoded DataMessage.
pub fn add_preview(d: &mut Vec<u8>, url: &str, title: &str, description: &str, image: Option<&Attachment>) {
    let mut p = Vec::new();
    pb::bytes(&mut p, 1, url.as_bytes());
    if !title.is_empty() {
        pb::bytes(&mut p, 2, title.as_bytes());
    }
    if let Some(a) = image {
        pb::bytes(&mut p, 3, &a.encode());
    }
    if !description.is_empty() {
        pb::bytes(&mut p, 4, description.as_bytes());
    }
    pb::bytes(d, 10, &p);
}

/// Adds the chat's disappearing-messages timer (seconds, version) to an encoded DataMessage:
/// a message without it would read as "timer off" to apps that follow the message's timer.
pub fn add_timer(d: &mut Vec<u8>, (secs, version): (u32, u32)) {
    if secs > 0 {
        pb::num(d, 5, u64::from(secs));
    }
    if version > 0 {
        pb::num(d, 23, u64::from(version));
    }
}

pub fn encode_data(o: &Outgoing) -> Vec<u8> {
    let (body, ranges) = markers_to_ranges(o.text);
    encode_data_ranges(o, &body, &ranges)
}

/// A DataMessage whose text is already Signal's (`body` with its style and mention ranges).
pub fn encode_data_ranges(o: &Outgoing, body: &str, ranges: &[Range]) -> Vec<u8> {
    let mut d = Vec::new();
    if !body.is_empty() {
        pb::bytes(&mut d, 1, body.as_bytes());
    }
    for a in o.attachments {
        pb::bytes(&mut d, 2, &a.encode());
    }
    if !o.profile_key.is_empty() {
        pb::bytes(&mut d, 6, o.profile_key);
    }
    pb::num(&mut d, 7, o.timestamp);
    if let Some((id, author, text)) = o.quote {
        let mut q = Vec::new();
        pb::num(&mut q, 1, id);
        pb::bytes(&mut q, 3, text.as_bytes());
        pb::bytes(&mut q, 8, &uuid_bytes(author));
        pb::num(&mut q, 7, 0);
        pb::bytes(&mut d, 8, &q);
    }
    if let Some((master, revision)) = o.group {
        let mut g = Vec::new();
        pb::bytes(&mut g, 1, master);
        pb::num(&mut g, 2, u64::from(revision));
        pb::bytes(&mut d, 15, &g);
    }
    for r in ranges {
        let mut b = Vec::new();
        pb::num(&mut b, 1, u64::from(r.start));
        pb::num(&mut b, 2, u64::from(r.length));
        if r.mention.is_empty() {
            pb::num(&mut b, 4, u64::from(r.style));
        } else {
            pb::bytes(&mut b, 5, &uuid_bytes(&r.mention));
        }
        pb::bytes(&mut d, 18, &b);
    }
    d
}

pub fn encode_reaction(emoji: &str, remove: bool, target_author: &str, target_ts: u64) -> Vec<u8> {
    let mut r = Vec::new();
    pb::bytes(&mut r, 1, emoji.as_bytes());
    if remove {
        pb::num(&mut r, 2, 1);
    }
    pb::num(&mut r, 5, target_ts);
    pb::bytes(&mut r, 6, &uuid_bytes(target_author));
    r
}

/// A DataMessage of only a reaction, a deletion… (`field` 16 or 17), at `timestamp`.
pub fn encode_data_with(field: u32, inner: &[u8], timestamp: u64, group: Option<(&[u8], u32)>) -> Vec<u8> {
    let mut d = Vec::new();
    pb::num(&mut d, 7, timestamp);
    if let Some((master, revision)) = group {
        let mut g = Vec::new();
        pb::bytes(&mut g, 1, master);
        pb::num(&mut g, 2, u64::from(revision));
        pb::bytes(&mut d, 15, &g);
    }
    pb::bytes(&mut d, field, inner);
    d
}

pub fn content_data(data: &[u8]) -> Vec<u8> {
    let mut c = Vec::new();
    pb::bytes(&mut c, 1, data);
    c
}

pub fn content_edit(target_ts: u64, data: &[u8]) -> Vec<u8> {
    let mut e = Vec::new();
    pb::num(&mut e, 1, target_ts);
    pb::bytes(&mut e, 2, data);
    let mut c = Vec::new();
    pb::bytes(&mut c, 11, &e);
    c
}

pub fn content_receipt(kind: u64, timestamps: &[u64]) -> Vec<u8> {
    let mut r = Vec::new();
    pb::num(&mut r, 1, kind);
    for t in timestamps {
        pb::num(&mut r, 2, *t);
    }
    let mut c = Vec::new();
    pb::bytes(&mut c, 5, &r);
    c
}

pub fn content_typing(started: bool, timestamp: u64, group_id: &[u8]) -> Vec<u8> {
    let mut t = Vec::new();
    pb::num(&mut t, 1, timestamp);
    pb::num(&mut t, 2, if started { 0 } else { 1 });
    if !group_id.is_empty() {
        pb::bytes(&mut t, 3, group_id);
    }
    let mut c = Vec::new();
    pb::bytes(&mut c, 6, &t);
    c
}

/// SyncMessage.Sent for our other devices: what we sent, to whom (`destination` empty for a
/// group).
pub fn content_sync_sent(destination: &str, timestamp: u64, data: Option<&[u8]>, edit: Option<(u64, &[u8])>) -> Vec<u8> {
    let mut s = Vec::new();
    if !destination.is_empty() {
        pb::bytes(&mut s, 7, destination.as_bytes());
    }
    pb::num(&mut s, 2, timestamp);
    if let Some(d) = data {
        pb::bytes(&mut s, 3, d);
    }
    if !destination.is_empty() {
        let mut u = Vec::new();
        pb::bytes(&mut u, 3, destination.as_bytes());
        pb::num(&mut u, 2, 0);
        pb::bytes(&mut s, 5, &u);
    }
    if let Some((target, d)) = edit {
        let mut e = Vec::new();
        pb::num(&mut e, 1, target);
        pb::bytes(&mut e, 2, d);
        pb::bytes(&mut s, 10, &e);
    }
    content_sync(1, &s)
}

/// A SyncMessage with one field (1 sent, 4 request, 5 read…), with random padding.
pub fn content_sync(field: u32, inner: &[u8]) -> Vec<u8> {
    let mut m = Vec::new();
    pb::bytes(&mut m, field, inner);
    let pad = usize::from(super::crypto::random::<1>()[0] % 128) + 1;
    pb::bytes(&mut m, 8, &vec![0u8; pad]);
    let mut c = Vec::new();
    pb::bytes(&mut c, 2, &m);
    c
}

pub fn sync_request(kind: u64) -> Vec<u8> {
    let mut r = Vec::new();
    pb::num(&mut r, 1, kind);
    content_sync(4, &r)
}

pub fn sync_read(items: &[(String, u64)]) -> Vec<u8> {
    let mut m = Vec::new();
    for (author, ts) in items {
        let mut r = Vec::new();
        pb::num(&mut r, 2, *ts);
        pb::bytes(&mut r, 4, &uuid_bytes(author));
        pb::bytes(&mut m, 5, &r);
    }
    let pad = usize::from(super::crypto::random::<1>()[0] % 128) + 1;
    pb::bytes(&mut m, 8, &vec![0u8; pad]);
    let mut c = Vec::new();
    pb::bytes(&mut c, 2, &m);
    c
}

// ---- Text formatting ----

fn escape(s: &str, out: &mut String) {
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("<br>"),
            c => out.push(c),
        }
    }
}

/// At most this many of a message's style and mention ranges are shown (Signal's apps send a
/// handful; thousands would only cost time on the receiving loop).
pub const MAX_RANGES: usize = 1000;

const STYLE_TAGS: [(u32, &str, &str); 5] =
    [(1, "<b>", "</b>"), (2, "<i>", "</i>"), (4, "<s>", "</s>"), (5, "<code>", "</code>"), (3, "<span data-mx-spoiler>", "</span>")];

/// The text as shown (mentions' placeholders replaced by "@Name"), and its HTML when it has
/// styles. `name_of` gives a mentioned person's name.
pub fn render(body: &str, ranges: &[Range], name_of: &dyn Fn(&str) -> String) -> (String, Option<String>) {
    // The text in UTF-16 units, with each unit's styles; mentions become their names.
    // Each range only marks where it starts and ends, and one pass adds them up: the cost
    // stays linear in the text however many ranges a message carries.
    let units: Vec<u16> = body.encode_utf16().collect();
    let n = units.len();
    let mut style_delta = vec![[0i32; 6]; n + 1];
    let mut hidden_delta = vec![0i32; n + 1];
    let mut mention_start: Vec<Option<usize>> = vec![None; n];
    for (i, r) in ranges.iter().enumerate().take(MAX_RANGES) {
        let s = r.start as usize;
        let e = s.saturating_add(r.length as usize).min(n);
        if s >= e {
            continue;
        }
        if !r.mention.is_empty() {
            // The placeholder becomes the name; the rest of the range is not shown.
            mention_start[s] = Some(i);
            if s + 1 < e {
                hidden_delta[s + 1] += 1;
                hidden_delta[e] -= 1;
            }
        } else if (1..=5).contains(&r.style) {
            style_delta[s][r.style as usize] += 1;
            style_delta[e][r.style as usize] -= 1;
        }
    }
    let mut style_at = vec![0u8; n];
    let mut mention_at: Vec<Option<usize>> = vec![None; n];
    let (mut depth, mut hidden) = ([0i32; 6], 0i32);
    for i in 0..n {
        hidden += hidden_delta[i];
        let mut st = 0u8;
        for (bit, d) in depth.iter_mut().enumerate().skip(1) {
            *d += style_delta[i][bit];
            if *d > 0 {
                st |= 1 << bit;
            }
        }
        style_at[i] = st;
        mention_at[i] = if hidden > 0 { Some(usize::MAX) } else { mention_start[i] };
    }
    let styled = style_at.iter().any(|s| *s != 0);
    let mut plain = String::new();
    let mut html = String::new();
    let mut open = 0u8;
    let mut i = 0;
    while i < units.len() {
        let st = style_at[i];
        if styled && st != open {
            for (bit, _, close) in STYLE_TAGS.iter().rev() {
                if open & (1 << bit) != 0 {
                    html.push_str(close);
                }
            }
            for (bit, opening, _) in STYLE_TAGS.iter() {
                if st & (1 << bit) != 0 {
                    html.push_str(opening);
                }
            }
            open = st;
        }
        match mention_at[i] {
            Some(usize::MAX) => {
                i += 1;
                continue;
            }
            Some(r) => {
                let n = format!("@{}", name_of(&ranges[r].mention));
                plain.push_str(&n);
                escape(&n, &mut html);
                i += 1;
                continue;
            }
            None => {}
        }
        // One character (one or two UTF-16 units).
        let n = if (0xD800..0xDC00).contains(&units[i]) && i + 1 < units.len() { 2 } else { 1 };
        let s = String::from_utf16_lossy(&units[i..i + n]);
        plain.push_str(&s);
        escape(&s, &mut html);
        i += n;
    }
    if styled {
        for (bit, _, close) in STYLE_TAGS.iter().rev() {
            if open & (1 << bit) != 0 {
                html.push_str(close);
            }
        }
    }
    (plain, styled.then_some(html))
}

/// The app's markers (*b* _i_ ~s~ `c` ```pre``` ||spoiler||, richtext.rs) taken out of a text
/// we send, as Signal's style ranges over what remains. Signal has no quotes, lists or hidden
/// links: quotes keep their "> ", items their "- " or number, links read "label (address)".
pub fn markers_to_ranges(text: &str) -> (String, Vec<Range>) {
    use crate::richtext::Style;
    let (out, spans) = crate::richtext::markers_to_rich(text).wire(false, false);
    let ranges = spans
        .into_iter()
        .filter_map(|(start, length, style)| {
            let style = match style {
                Style::Bold => 1,
                Style::Italic => 2,
                Style::Spoiler => 3,
                Style::Strike => 4,
                Style::Code | Style::Pre(_) => 5,
                _ => return None,
            };
            Some(Range { start: start as u32, length: length as u32, mention: String::new(), style })
        })
        .collect();
    (out, ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_texts_keep_their_start_and_previews_go_with_the_text() {
        // Two-byte characters across the limit: cut between characters.
        let body = "é".repeat(1500);
        let ranges = vec![Range { start: 990, length: 50, mention: String::new(), style: 1 }, Range { start: 1200, length: 5, mention: String::new(), style: 2 }];
        let (short, kept) = short_body(&body, &ranges);
        assert_eq!(short.len(), 2000);
        assert_eq!(short.chars().count(), 1000);
        // The bold one cut at the body's end, the italic one past it left out.
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].start, kept[0].length), (990, 10));
        let (s2, k2) = short_body("short", &[]);
        assert_eq!((s2.as_str(), k2.len()), ("short", 0));

        let o = Outgoing { timestamp: 5, text: "see https://x.y", quote: None, attachments: &[], group: None, profile_key: &[] };
        let mut d = encode_data_ranges(&o, "see https://x.y", &[]);
        add_preview(&mut d, "https://x.y", "A page", "About it", None);
        let p = &parse_data(&d).previews[0];
        assert_eq!((p.url.as_str(), p.title.as_str(), p.description.as_str()), ("https://x.y", "A page", "About it"));
    }

    #[test]
    fn photo_message_round_trip() {
        // A photo with its caption, as send_media_as builds it, read back as a receiving app does.
        let a = Attachment {
            cdn_key: "k3y".into(),
            cdn_number: 3,
            content_type: "image/jpeg".into(),
            key: vec![7; 64],
            size: 12_345,
            digest: vec![9; 32],
            file_name: "blue.jpg".into(),
            width: 640,
            height: 480,
            ..Default::default()
        };
        let pk = [5u8; 32];
        let d = encode_data(&Outgoing { timestamp: 1_700_000_000_000, text: "A blue square", quote: None, attachments: std::slice::from_ref(&a), group: None, profile_key: &pk });
        let got = parse_data(&d);
        assert_eq!(got.body, "A blue square");
        assert_eq!(got.timestamp, 1_700_000_000_000);
        assert_eq!(got.profile_key, pk.to_vec());
        assert!(!got.view_once);
        let b = &got.attachments[0];
        assert_eq!((b.cdn_key.as_str(), b.cdn_number, b.cdn_id), ("k3y", 3, 0));
        assert_eq!((b.content_type.as_str(), b.size, b.width, b.height), ("image/jpeg", 12_345, 640, 480));
        assert_eq!((b.key.clone(), b.digest.clone(), b.file_name.as_str()), (vec![7; 64], vec![9; 32], "blue.jpg"));
        // Without a caption: no body at all (Signal shows the photo alone).
        let d = encode_data(&Outgoing { timestamp: 1, text: "", quote: None, attachments: std::slice::from_ref(&a), group: None, profile_key: &pk });
        assert_eq!(Msg::parse(&d).bytes(1), b"");
        assert_eq!(parse_data(&d).attachments.len(), 1);
    }

    #[test]
    fn number_change_sync() {
        let mut idk = Vec::new();
        pb::bytes(&mut idk, 1, &[5; 33]);
        pb::bytes(&mut idk, 2, &[7; 32]);
        let mut spk = Vec::new();
        pb::num(&mut spk, 1, 9);
        pb::bytes(&mut spk, 2, &[5; 33]);
        pb::bytes(&mut spk, 3, &[3; 32]);
        let mut kyber = Vec::new();
        pb::num(&mut kyber, 1, 4);
        let mut secret = vec![crate::signal::crypto::KYBER1024];
        secret.extend([1u8; 3168]);
        pb::bytes(&mut kyber, 3, &secret);
        let mut pc = Vec::new();
        pb::bytes(&mut pc, 1, &idk);
        pb::bytes(&mut pc, 2, &spk);
        pb::num(&mut pc, 3, 1234);
        pb::bytes(&mut pc, 4, b"+41790000000");
        pb::bytes(&mut pc, 5, &kyber);
        let mut sync = Vec::new();
        pb::bytes(&mut sync, 18, &pc);
        let c = parse_sync(&sync).pni_change.unwrap();
        assert_eq!((c.identity_public.len(), c.identity_private.len()), (33, 32));
        assert_eq!(c.signed_prekey, Some((9, vec![3; 32])));
        assert_eq!(c.kyber_prekey.map(|(i, k)| (i, k.len())), Some((4, 3168)));
        assert_eq!((c.registration_id, c.number.as_deref()), (Some(1234), Some("+41790000000")));

        let mut env = Vec::new();
        pb::bytes(&mut env, 22, &[0xab; 16]);
        assert_eq!(parse_envelope(&env).updated_pni, "abababab-abab-abab-abab-abababababab");
    }

    #[test]
    fn service_ids() {
        assert_eq!(service_id("", &[0x11; 16]), "11111111-1111-1111-1111-111111111111");
        let mut pni = vec![1u8];
        pni.extend([0xab; 16]);
        assert_eq!(service_id("", &pni), "PNI:abababab-abab-abab-abab-abababababab");
        assert_eq!(service_id("pni:ABC", &[]), "PNI:abc");
        assert_eq!(uuid_bytes("11111111-1111-1111-1111-111111111111"), vec![0x11; 16]);
    }

    #[test]
    fn styled_text_and_mentions() {
        // "Hi ￼, look 😀 here": the mention, then bold over "look 😀" (UTF-16: the emoji is 2).
        let body = "Hi \u{FFFC}, look 😀 here <x>";
        let ranges = vec![
            Range { start: 3, length: 1, mention: "aaaa".into(), style: 0 },
            Range { start: 6, length: 7, mention: String::new(), style: 1 },
            Range { start: 14, length: 4, mention: String::new(), style: 3 },
        ];
        let (plain, html) = render(body, &ranges, &|id| if id == "aaaa" { "Ana".into() } else { "?".into() });
        assert_eq!(plain, "Hi @Ana, look 😀 here <x>");
        assert_eq!(html.unwrap(), "Hi @Ana, <b>look 😀</b> <span data-mx-spoiler>here</span> &lt;x&gt;");
        let (p, h) = render("plain", &[], &|_| String::new());
        assert_eq!((p.as_str(), h), ("plain", None));
        // Overlapping styles and a range past the end of the text.
        let r = vec![
            Range { start: 0, length: 3, mention: String::new(), style: 1 },
            Range { start: 1, length: 1, mention: String::new(), style: 1 },
            Range { start: 2, length: u32::MAX, mention: String::new(), style: 2 },
        ];
        assert_eq!(render("abcd", &r, &|_| String::new()).1.unwrap(), "<b>ab</b><b><i>c</i></b><i>d</i>");
    }

    /// A message with a flood of ranges over a long text: rendered in linear time, only the
    /// first MAX_RANGES counted.
    #[test]
    fn many_ranges_stay_cheap() {
        let body = "x".repeat(200_000);
        let mut ranges: Vec<Range> = (0..200_000).map(|i| Range { start: 0, length: 200_000, mention: String::new(), style: 1 + (i % 5) }).collect();
        ranges.push(Range { start: 5, length: 1, mention: "late".into(), style: 0 });
        let started = std::time::Instant::now();
        let (plain, html) = render(&body, &ranges, &|_| "Late".into());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(plain, body);
        assert!(html.unwrap().starts_with("<b><i><s><code><span data-mx-spoiler>x"));
        // Mentions inside a longer mention are hidden with the rest of it.
        let r = vec![Range { start: 0, length: 3, mention: "a".into(), style: 0 }, Range { start: 1, length: 1, mention: "b".into(), style: 0 }];
        assert_eq!(render("\u{FFFC}yz!", &r, &|id| id.to_uppercase()).0, "@A!");
    }

    #[test]
    fn markers_become_ranges() {
        let (t, r) = markers_to_ranges("a *bold* and _it_ ||spoil|| ```co de``` 2*3");
        assert_eq!(t, "a bold and it spoil co de 2*3");
        assert_eq!(r.iter().map(|r| (r.start, r.length, r.style)).collect::<Vec<_>>(), vec![(2, 4, 1), (11, 2, 2), (14, 5, 3), (20, 5, 5)]);
        let (t, r) = markers_to_ranges("😀 *x*");
        assert_eq!((t.as_str(), r[0].start), ("😀 x", 3));
    }

    #[test]
    fn data_message_round_trip() {
        let a = Attachment { cdn_key: "k".into(), cdn_number: 3, content_type: "image/jpeg".into(), key: vec![1; 64], size: 10, digest: vec![2; 32], width: 4, height: 3, ..Default::default() };
        let d = encode_data(&Outgoing {
            timestamp: 1234,
            text: "hi *you*",
            quote: Some((99, "11111111-1111-1111-1111-111111111111", "old")),
            attachments: std::slice::from_ref(&a),
            group: Some((&[7; 32], 5)),
            profile_key: &[],
        });
        let mut d = d;
        add_timer(&mut d, (3600, 4));
        let p = parse_data(&d);
        assert_eq!((p.body.as_str(), p.timestamp, p.group_revision), ("hi you", 1234, 5));
        assert_eq!((p.expire_timer, p.expire_timer_version), (3600, 4));
        assert_eq!(p.ranges, vec![Range { start: 3, length: 3, mention: String::new(), style: 1 }]);
        assert_eq!(p.quote.unwrap().author, "11111111-1111-1111-1111-111111111111");
        assert_eq!(p.attachments[0].cdn_key, "k");
        assert_eq!(p.attachments[0].key, a.key);
        let c = parse_content(&content_edit(1234, &encode_data_with(16, &encode_reaction("👍", false, "11111111-1111-1111-1111-111111111111", 5), 9, None)));
        let (target, d) = c.edit.unwrap();
        assert_eq!((target, d.reaction.unwrap().emoji.as_str()), (1234, "👍"));
        let r = parse_content(&content_receipt(1, &[5, 6])).receipt.unwrap();
        assert_eq!((r.kind, r.timestamps), (1, vec![5, 6]));
        let s = parse_content(&content_sync_sent("22222222-2222-2222-2222-222222222222", 77, Some(&d_bytes()), None)).sync.unwrap().sent.unwrap();
        assert_eq!((s.destination.as_str(), s.timestamp, s.message.unwrap().body.as_str()), ("22222222-2222-2222-2222-222222222222", 77, "x"));
    }

    fn d_bytes() -> Vec<u8> {
        encode_data(&Outgoing { timestamp: 77, text: "x", quote: None, attachments: &[], group: None, profile_key: &[] })
    }

    #[test]
    fn packed_receipts_and_contacts_stream() {
        let mut r = Vec::new();
        pb::num(&mut r, 1, 0);
        let mut packed = Vec::new();
        pb::varint(300, &mut packed);
        pb::varint(5, &mut packed);
        pb::bytes(&mut r, 2, &packed);
        let mut c = Vec::new();
        pb::bytes(&mut c, 5, &r);
        assert_eq!(parse_content(&c).receipt.unwrap().timestamps, vec![300, 5]);

        let mut stream = Vec::new();
        for (aci, name, avatar) in [(&[0x11u8; 16][..], "Ana", &b"JPEG"[..]), (&[0x22; 16][..], "Bo", &b""[..])] {
            let mut d = Vec::new();
            pb::bytes(&mut d, 2, name.as_bytes());
            pb::bytes(&mut d, 13, aci);
            if !avatar.is_empty() {
                let mut av = Vec::new();
                pb::bytes(&mut av, 1, b"image/jpeg");
                pb::num(&mut av, 2, avatar.len() as u64);
                pb::bytes(&mut d, 3, &av);
            }
            pb::varint(d.len() as u64, &mut stream);
            stream.extend(d);
            stream.extend_from_slice(avatar);
        }
        let list = parse_contacts(&stream);
        assert_eq!(list.len(), 2);
        assert_eq!((list[0].name.as_str(), list[0].avatar.as_slice(), list[0].inbox_position), ("Ana", &b"JPEG"[..], None));
        assert_eq!(list[1].aci, "22222222-2222-2222-2222-222222222222");
    }
}
