//! The sound of Telegram's one-to-one calls: tgcalls' `InstanceV2Impl` protocol (library
//! versions 7.0.0, 8.0.0 and 9.0.0), as the official apps speak it.
//!
//! Ported from our own Go implementation (omnichat `core/tgcall`, docs/telegram-calls.md),
//! which was written from the wire formats and checked offline against ntgcalls (libwebrtc):
//! only algorithms and formats were taken from tgcalls, never its (L)GPL code.
//!
//! - Signalling goes through phone.sendSignalingData / updatePhoneCallSignalingData, each blob
//!   `msg_key(16) || AES-256-CTR(seq(u32 BE) || payload)` with the call's 256-byte key
//!   (`Cipher`). 7.0.0 sends one JSON message per blob; 8.0.0 and 9.0.0 frame several items in a
//!   blob with acks and resends (`Reliable`).
//! - Messages: `InitialSetup` (ICE ufrag/pwd, DTLS fingerprint and role), `Candidates`,
//!   `NegotiateChannels` (each side offers its sending audio: SSRC and Opus; the other answers),
//!   `MediaState` (mute), the last one also over the SCTP data channel "data".
//! - Media: one ICE component (the caller controlling), DTLS-SRTP (the caller the client),
//!   Opus at 48 kHz RTP clock, 20 ms frames; str0m's direct API does ICE, DTLS, SRTP and SCTP.
//! - Candidates: host and server-reflexive (STUN) when peer-to-peer is allowed, and TURN relays
//!   from the call's `phoneConnectionWebrtc` entries (relays only when it isn't, as tgcalls).
//!   Telegram's own reflectors (`phoneConnection`) speak another protocol and aren't used.

use std::collections::HashMap;
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use aes::cipher::{KeyIvInit, StreamCipher};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use str0m::channel::{ChannelConfig, ChannelId, Reliability};
use str0m::config::Fingerprint;
use str0m::media::{MediaKind, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::rtp::{RtpWrite, SeqNo, Ssrc};
use str0m::{Candidate, Event, IceConnectionState, IceCreds, Input, Output, Rtc};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

/// The library versions offered, in our order of preference (all are InstanceV2Impl).
pub(crate) const LIBRARY_VERSIONS: &[&str] = &["8.0.0", "9.0.0", "7.0.0"];

/// Whether a version frames its signalling with acks (8.0.0, 9.0.0), or None when we don't
/// speak it.
pub(crate) fn reliable_framing(version: &str) -> Option<bool> {
    match version {
        "7.0.0" => Some(false),
        "8.0.0" | "9.0.0" => Some(true),
        _ => None,
    }
}

/// 16 kHz mono, 20 ms: what the app gives and takes.
pub(crate) const FRAME: usize = 320;
const RATE: i32 = 16_000;
const OPUS_PT: u8 = 111;
/// A 20 ms Opus frame that decodes to silence.
const OPUS_SILENCE: [u8; 3] = [0xf8, 0xff, 0xfe];
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const DROPPED_TIMEOUT: Duration = Duration::from_secs(15);

// ---- Signalling encryption (tgcalls EncryptedConnection) ----

const SEQ_SINGLE: u32 = 1 << 31;
const SEQ_NEEDS_ACK: u32 = 1 << 30;
const MAX_COUNTER: u32 = (1 << 30) - 1;
const KEEP_COUNTERS: u64 = 64;
const MAX_INCOMING_PACKET: usize = 128 * 1024;

fn counter_of(seq: u32) -> u32 {
    seq & !(SEQ_SINGLE | SEQ_NEEDS_ACK)
}

type Ctr = ctr::Ctr128BE<aes::Aes256>;

fn aes_key_iv(key: &[u8], msg_key: &[u8], x: usize) -> ([u8; 32], [u8; 16]) {
    let a = Sha256::new().chain_update(msg_key).chain_update(&key[x..x + 36]).finalize();
    let b = Sha256::new().chain_update(&key[40 + x..40 + x + 36]).chain_update(msg_key).finalize();
    let mut k = [0u8; 32];
    k[..8].copy_from_slice(&a[..8]);
    k[8..24].copy_from_slice(&b[8..24]);
    k[24..].copy_from_slice(&a[24..32]);
    let mut iv = [0u8; 16];
    iv[..4].copy_from_slice(&b[..4]);
    iv[4..12].copy_from_slice(&a[8..16]);
    iv[12..].copy_from_slice(&b[24..28]);
    (k, iv)
}

fn ctr(k: &[u8; 32], iv: &[u8; 16], data: &mut [u8]) {
    Ctr::new(k.into(), iv.into()).apply_keystream(data);
}

/// One direction pair of the call's signalling: our counter, and the counters received.
pub(crate) struct Cipher {
    key: Vec<u8>,
    outgoing: bool,
    counter: u32,
    incoming: Vec<u32>,
}

impl Cipher {
    /// `outgoing`: we are the caller.
    pub(crate) fn new(key: Vec<u8>, outgoing: bool) -> Self {
        Cipher { key, outgoing, counter: 0, incoming: Vec::new() }
    }

    /// x of the key's parts: 128 for signalling, plus 8 when the callee encrypts.
    fn x(&self, encrypting: bool) -> usize {
        128 + if self.outgoing != encrypting { 8 } else { 0 }
    }

    pub(crate) fn seal(&self, plain: &[u8]) -> Vec<u8> {
        let x = self.x(true);
        let h = Sha256::new().chain_update(&self.key[88 + x..120 + x]).chain_update(plain).finalize();
        let mut out = Vec::with_capacity(16 + plain.len());
        out.extend_from_slice(&h[8..24]);
        let (k, iv) = aes_key_iv(&self.key, &out[..16], x);
        let mut body = plain.to_vec();
        ctr(&k, &iv, &mut body);
        out.extend_from_slice(&body);
        out
    }

    fn next_seq(&mut self, flags: u32) -> Option<u32> {
        if self.counter >= MAX_COUNTER {
            return None;
        }
        self.counter += 1;
        Some(self.counter | flags)
    }

    /// One message, framing 7.0.0.
    pub(crate) fn encrypt(&mut self, msg: &[u8]) -> Vec<u8> {
        let seq = self.next_seq(0).unwrap_or(MAX_COUNTER);
        let mut p = seq.to_be_bytes().to_vec();
        p.extend_from_slice(msg);
        self.seal(&p)
    }

    /// The plaintext (its seq first) of the other side's packet; None when it is forged,
    /// damaged, ours, or a repeat.
    pub(crate) fn open(&mut self, pkt: &[u8]) -> Option<Vec<u8>> {
        if pkt.len() < 21 || pkt.len() > MAX_INCOMING_PACKET {
            return None;
        }
        let x = self.x(false);
        let msg_key = &pkt[..16];
        let (k, iv) = aes_key_iv(&self.key, msg_key, x);
        let mut plain = pkt[16..].to_vec();
        ctr(&k, &iv, &mut plain);
        let h = Sha256::new().chain_update(&self.key[88 + x..120 + x]).chain_update(&plain).finalize();
        if h[8..24].iter().zip(msg_key).fold(0u8, |a, (x, y)| a | (x ^ y)) != 0 {
            return None;
        }
        let seq = u32::from_be_bytes(plain[..4].try_into().ok()?);
        if !self.register(counter_of(seq)) {
            return None;
        }
        Some(plain)
    }

    /// The other side's message, framing 7.0.0.
    pub(crate) fn decrypt(&mut self, pkt: &[u8]) -> Option<Vec<u8>> {
        self.open(pkt).map(|p| p[4..].to_vec())
    }

    /// tgcalls' registerIncomingCounter: the 64 largest kept, repeats and older ones refused.
    fn register(&mut self, n: u32) -> bool {
        let l = &mut self.incoming;
        let i = l.partition_point(|&v| v < n);
        if i < l.len() && l[i] == n {
            return false;
        }
        if let Some(&largest) = l.last()
            && n as u64 + KEEP_COUNTERS <= largest as u64 {
                return false;
            }
        l.insert(i, n);
        let largest = *l.last().unwrap_or(&n) as u64;
        let drop = l.iter().take_while(|&&v| v as u64 + KEEP_COUNTERS <= largest).count();
        l.drain(..drop);
        true
    }
}

// ---- Framing 8.0.0 / 9.0.0: acked messages ----

const ITEM_MESSAGE: u8 = 0x7f;
const ITEM_ACK: u8 = 0xff;
const ITEM_EMPTY: u8 = 0xfe;
const MAX_SIGNALING_PACKET: usize = 16 * 1024;
const MAX_RAW_MESSAGE: u32 = 1 << 20;
const MIN_RESEND: Duration = Duration::from_secs(3);
const MAX_RESEND: Duration = Duration::from_secs(5);
const MAX_ACK_DELAY: Duration = Duration::from_secs(5);

fn room_for(buf: &[u8], n: usize) -> bool {
    n < MAX_SIGNALING_PACKET && 16 + buf.len() + n <= MAX_SIGNALING_PACKET
}

/// tgcalls' EncryptedConnection with acks: each message waits for its ack, resent in a
/// "service" packet with all those not acked yet; acks ride on the next packet.
#[derive(Default)]
pub(crate) struct Reliable {
    /// seq || 0x7f || len || message, and when it last went out.
    unacked: Vec<(Vec<u8>, Option<Instant>)>,
    to_ack: Vec<u32>,
    /// Counters of the messages we acked, sorted.
    acked: Vec<u32>,
    resend_at: Option<Instant>,
    ack_at: Option<Instant>,
}

impl Reliable {
    /// One message: the packets to send now.
    pub(crate) fn send(&mut self, c: &mut Cipher, msg: &[u8], now: Instant) -> Vec<Vec<u8>> {
        let Some(seq) = c.next_seq(SEQ_NEEDS_ACK) else { return vec![] };
        let mut item = seq.to_be_bytes().to_vec();
        item.push(ITEM_MESSAGE);
        item.extend_from_slice(&(msg.len() as u32).to_be_bytes());
        item.extend_from_slice(msg);
        if !room_for(&item, 0) {
            return vec![]; // tgcalls drops a message too large for one packet
        }
        let mut out = vec![];
        if self.unacked.is_empty() {
            let mut pkt = item.clone();
            self.append_extra(&mut pkt, now);
            self.unacked.push((item, Some(now)));
            out.push(c.seal(&pkt));
        } else {
            self.unacked.push((item, Some(now)));
            for m in &mut self.unacked {
                m.1 = None;
            }
            out.extend(self.service(c, now));
        }
        if self.resend_at.is_none() {
            self.resend_at = Some(now + MAX_RESEND);
        }
        out
    }

    /// A packet carrying the acks due and the messages not acked (None when there are none).
    pub(crate) fn service(&mut self, c: &mut Cipher, now: Instant) -> Option<Vec<u8>> {
        if self.unacked.is_empty() && self.to_ack.is_empty() {
            return None;
        }
        let seq = c.next_seq(0)?;
        let mut pkt = seq.to_be_bytes().to_vec();
        pkt.push(ITEM_EMPTY);
        self.append_extra(&mut pkt, now);
        Some(c.seal(&pkt))
    }

    fn append_extra(&mut self, pkt: &mut Vec<u8>, now: Instant) {
        let mut n = 0;
        while n < self.to_ack.len() && room_for(pkt, 5) {
            pkt.extend_from_slice(&self.to_ack[n].to_be_bytes());
            pkt.push(ITEM_ACK);
            n += 1;
        }
        self.to_ack.drain(..n);
        if self.unacked.is_empty() {
            return;
        }
        for m in &mut self.unacked {
            if m.1.is_some_and(|t| t + MIN_RESEND > now) {
                break;
            }
            if !room_for(pkt, m.0.len()) {
                break;
            }
            pkt.extend_from_slice(&m.0);
            m.1 = Some(now);
        }
        if self.resend_at.is_none() {
            self.resend_at = Some(now + MAX_RESEND);
        }
    }

    /// The timers: a packet to send when one is due.
    pub(crate) fn poll(&mut self, c: &mut Cipher, now: Instant) -> Option<Vec<u8>> {
        let mut fire = false;
        if self.ack_at.is_some_and(|t| t <= now) {
            self.ack_at = None;
            fire = true;
        }
        if self.resend_at.is_some_and(|t| t <= now) {
            self.resend_at = None;
            fire = true;
        }
        if fire { self.service(c, now) } else { None }
    }

    /// The messages of a packet, and whether acks should go at once (a new message came).
    pub(crate) fn open(&mut self, c: &mut Cipher, pkt: &[u8], now: Instant) -> (Vec<Vec<u8>>, bool) {
        let Some(plain) = c.open(pkt) else { return (vec![], false) };
        let Some((msgs, fresh)) = self.process(c, &plain) else { return (vec![], false) };
        let mut ack_now = false;
        if !self.to_ack.is_empty() {
            if fresh {
                ack_now = true;
            } else if self.ack_at.is_none() {
                self.ack_at = Some(now + MAX_ACK_DELAY);
            }
        }
        (msgs, ack_now)
    }

    fn process(&mut self, c: &mut Cipher, plain: &[u8]) -> Option<(Vec<Vec<u8>>, bool)> {
        let packet_seq = u32::from_be_bytes(plain.get(..4)?.try_into().ok()?);
        let packet_counter = counter_of(packet_seq);
        let mut seq = packet_seq;
        let mut rest = &plain[4..];
        let (mut additional, mut first_needing_ack, mut fresh) = (false, true, false);
        let mut msgs = vec![];
        loop {
            if rest.is_empty() {
                return None;
            }
            let single = seq & SEQ_SINGLE != 0;
            if single && additional {
                return None;
            }
            let counter = counter_of(seq);
            match rest[0] {
                ITEM_EMPTY => {
                    if additional {
                        return None;
                    }
                    rest = &rest[1..];
                }
                ITEM_ACK => {
                    if !additional {
                        return None;
                    }
                    self.unacked.retain(|m| m.0[..4] != seq.to_be_bytes());
                    rest = &rest[1..];
                }
                ITEM_MESSAGE => {
                    if rest.len() < 5 {
                        return None;
                    }
                    let n = u32::from_be_bytes(rest[1..5].try_into().ok()?);
                    if n > MAX_RAW_MESSAGE || rest.len() - 5 < n as usize {
                        return None;
                    }
                    let msg = &rest[5..5 + n as usize];
                    rest = &rest[5 + n as usize..];
                    let skip = if seq & SEQ_NEEDS_ACK != 0 {
                        let skip = !self.register_acked(counter, first_needing_ack);
                        first_needing_ack = false;
                        if !skip {
                            fresh = true;
                        }
                        if !self.to_ack.contains(&seq) {
                            self.to_ack.push(seq);
                        }
                        skip
                    } else {
                        additional && (counter > packet_counter || !c.register(counter))
                    };
                    if !skip {
                        msgs.push(msg.to_vec());
                    }
                }
                _ => return None,
            }
            if rest.is_empty() {
                return Some((msgs, fresh));
            }
            if single || rest.len() < 5 {
                return None;
            }
            seq = u32::from_be_bytes(rest[..4].try_into().ok()?);
            rest = &rest[4..];
            additional = true;
        }
    }

    fn register_acked(&mut self, counter: u32, first: bool) -> bool {
        let i = self.acked.iter().take_while(|&&v| v < counter).count();
        let already = self.acked.get(i) == Some(&counter);
        if first {
            self.acked.drain(..i);
            if !already {
                self.acked.insert(0, counter);
            }
        } else if !already {
            self.acked.insert(i, counter);
        }
        !already
    }
}

// ---- Messages ----

fn u32_of(v: &Value) -> Option<u32> {
    let f = match v {
        Value::String(s) => s.parse::<f64>().ok()?,
        Value::Number(n) => n.as_f64()?,
        _ => return None,
    };
    (0.0..=u32::MAX as f64).contains(&f).then_some(f as u32)
}

fn opus_payload() -> Value {
    json!({ "id": OPUS_PT, "name": "opus", "clockrate": 48000, "channels": 2, "feedbackTypes": [], "parameters": { "minptime": "10", "useinbandfec": "1" } })
}

/// The Opus entry of a content (48 kHz).
fn opus_of(content: &Value) -> Option<Value> {
    content["payloadTypes"].as_array()?.iter().find(|p| p["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case("opus")) && p["clockrate"].as_u64() == Some(48000)).cloned()
}

fn media_state(muted: bool) -> Value {
    json!({ "@type": "MediaState", "muted": muted, "lowBattery": false, "videoState": "inactive", "videoRotation": 0, "screencastState": "inactive" })
}

fn hex_fingerprint(f: &Fingerprint) -> String {
    f.bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

// ---- STUN / TURN (RFC 5389 / 5766), just what the calls need ----

const MAGIC: u32 = 0x2112_A442;
const BINDING: u16 = 0x0001;
const BINDING_OK: u16 = 0x0101;
const ALLOCATE: u16 = 0x0003;
const ALLOCATE_OK: u16 = 0x0103;
const ALLOCATE_ERR: u16 = 0x0113;
const REFRESH: u16 = 0x0004;
const REFRESH_ERR: u16 = 0x0114;
const PERMISSION: u16 = 0x0008;
const PERMISSION_ERR: u16 = 0x0118;
const SEND_INDICATION: u16 = 0x0016;
const DATA_INDICATION: u16 = 0x0017;
const A_USERNAME: u16 = 0x0006;
const A_INTEGRITY: u16 = 0x0008;
const A_ERROR: u16 = 0x0009;
const A_LIFETIME: u16 = 0x000D;
const A_PEER: u16 = 0x0012;
const A_DATA: u16 = 0x0013;
const A_REALM: u16 = 0x0014;
const A_NONCE: u16 = 0x0015;
const A_RELAYED: u16 = 0x0016;
const A_TRANSPORT: u16 = 0x0019;
const A_MAPPED: u16 = 0x0020;

fn is_stun(b: &[u8]) -> bool {
    b.len() >= 20 && b[0] & 0xc0 == 0 && b[4..8] == MAGIC.to_be_bytes()
}

fn new_tx() -> [u8; 12] {
    let mut t = [0u8; 12];
    if getrandom::getrandom(&mut t).is_err() {
        t[..8].copy_from_slice(&crate::tg::fallback_random().to_le_bytes());
    }
    t
}

fn stun_encode(kind: u16, tx: &[u8; 12], attrs: &[(u16, Vec<u8>)], key: Option<&[u8]>) -> Vec<u8> {
    let mut b = Vec::with_capacity(128);
    b.extend_from_slice(&kind.to_be_bytes());
    b.extend_from_slice(&[0, 0]);
    b.extend_from_slice(&MAGIC.to_be_bytes());
    b.extend_from_slice(tx);
    for (t, v) in attrs {
        b.extend_from_slice(&t.to_be_bytes());
        b.extend_from_slice(&(v.len() as u16).to_be_bytes());
        b.extend_from_slice(v);
        while b.len() % 4 != 0 {
            b.push(0);
        }
    }
    if let Some(key) = key {
        let len = (b.len() - 20 + 24) as u16;
        b[2..4].copy_from_slice(&len.to_be_bytes());
        let mut mac = <Hmac<Sha1> as Mac>::new_from_slice(key).expect("any key length");
        mac.update(&b);
        let tag = mac.finalize().into_bytes();
        b.extend_from_slice(&A_INTEGRITY.to_be_bytes());
        b.extend_from_slice(&20u16.to_be_bytes());
        b.extend_from_slice(&tag);
    } else {
        let len = (b.len() - 20) as u16;
        b[2..4].copy_from_slice(&len.to_be_bytes());
    }
    b
}

struct Stun<'a> {
    kind: u16,
    tx: [u8; 12],
    attrs: Vec<(u16, &'a [u8])>,
}

impl<'a> Stun<'a> {
    fn parse(b: &'a [u8]) -> Option<Stun<'a>> {
        if !is_stun(b) {
            return None;
        }
        let kind = u16::from_be_bytes([b[0], b[1]]);
        let len = u16::from_be_bytes([b[2], b[3]]) as usize;
        let body = b.get(20..20 + len)?;
        let mut attrs = vec![];
        let mut i = 0;
        while i + 4 <= body.len() {
            let t = u16::from_be_bytes([body[i], body[i + 1]]);
            let l = u16::from_be_bytes([body[i + 2], body[i + 3]]) as usize;
            let v = body.get(i + 4..i + 4 + l)?;
            attrs.push((t, v));
            i += 4 + l.div_ceil(4) * 4;
        }
        Some(Stun { kind, tx: b[8..20].try_into().ok()?, attrs })
    }

    fn attr(&self, t: u16) -> Option<&'a [u8]> {
        self.attrs.iter().find(|a| a.0 == t).map(|a| a.1)
    }

    fn addr(&self, t: u16) -> Option<SocketAddr> {
        xor_addr_decode(self.attr(t)?, &self.tx)
    }

    fn error(&self) -> u16 {
        self.attr(A_ERROR).filter(|v| v.len() >= 4).map_or(0, |v| (v[2] & 7) as u16 * 100 + v[3] as u16)
    }
}

fn xor_addr_encode(a: SocketAddr, tx: &[u8; 12]) -> Vec<u8> {
    let port = a.port() ^ (MAGIC >> 16) as u16;
    let mut v = vec![0];
    match a.ip() {
        IpAddr::V4(ip) => {
            v.push(1);
            v.extend_from_slice(&port.to_be_bytes());
            let x = u32::from(ip) ^ MAGIC;
            v.extend_from_slice(&x.to_be_bytes());
        }
        IpAddr::V6(ip) => {
            v.push(2);
            v.extend_from_slice(&port.to_be_bytes());
            let mut mask = MAGIC.to_be_bytes().to_vec();
            mask.extend_from_slice(tx);
            v.extend(ip.octets().iter().zip(mask).map(|(a, b)| a ^ b));
        }
    }
    v
}

fn xor_addr_decode(v: &[u8], tx: &[u8; 12]) -> Option<SocketAddr> {
    if v.len() < 8 {
        return None;
    }
    let port = u16::from_be_bytes([v[2], v[3]]) ^ (MAGIC >> 16) as u16;
    match v[1] {
        1 => {
            let ip = u32::from_be_bytes(v[4..8].try_into().ok()?) ^ MAGIC;
            Some(SocketAddr::new(IpAddr::V4(ip.into()), port))
        }
        2 if v.len() >= 20 => {
            let mut mask = MAGIC.to_be_bytes().to_vec();
            mask.extend_from_slice(tx);
            let o: Vec<u8> = v[4..20].iter().zip(mask).map(|(a, b)| a ^ b).collect();
            let o: [u8; 16] = o.try_into().ok()?;
            Some(SocketAddr::new(IpAddr::V6(o.into()), port))
        }
        _ => None,
    }
}

/// The STUN and TURN servers of a call (Telegram's phoneConnectionWebrtc).
#[derive(Clone, Debug, Default)]
pub(crate) struct Servers {
    pub stun: Vec<SocketAddr>,
    /// Address, username, password.
    pub turn: Vec<(SocketAddr, String, String)>,
}

struct Turn {
    server: SocketAddr,
    user: String,
    pass: String,
    realm: Vec<u8>,
    nonce: Vec<u8>,
    key: Option<[u8; 16]>,
    relay: Option<SocketAddr>,
    perms: HashMap<IpAddr, Instant>,
    refresh_at: Option<Instant>,
    tries: u8,
    next_try: Option<Instant>,
}

impl Turn {
    fn long_term_key(&self) -> [u8; 16] {
        use md5::Digest as _;
        let mut h = md5::Md5::new();
        h.update(self.user.as_bytes());
        h.update(b":");
        h.update(&self.realm);
        h.update(b":");
        h.update(self.pass.as_bytes());
        h.finalize().into()
    }

    /// An authenticated request (the plain Allocate first has no credentials).
    fn request(&self, kind: u16, tx: &[u8; 12], mut attrs: Vec<(u16, Vec<u8>)>) -> Vec<u8> {
        if let Some(key) = self.key {
            attrs.push((A_USERNAME, self.user.as_bytes().to_vec()));
            attrs.push((A_REALM, self.realm.clone()));
            attrs.push((A_NONCE, self.nonce.clone()));
            stun_encode(kind, tx, &attrs, Some(&key))
        } else {
            stun_encode(kind, tx, &attrs, None)
        }
    }
}

#[derive(Clone, Copy)]
enum Pending {
    Binding,
    Allocate(usize),
    Refresh(usize),
    Permission(usize, IpAddr),
}

// ---- The call's media ----

/// What the media side tells the call.
#[derive(Debug)]
pub(crate) enum VoipEvent {
    /// A blob for phone.sendSignalingData, in order.
    Signal(Vec<u8>),
    Connected,
    Failed(String),
    RemoteMuted(bool),
}

enum Cmd {
    Signal(Vec<u8>),
    Muted(bool),
    Stop,
}

/// A running call's media: blobs from the other side in, the microphone in, the other side
/// out (16 kHz mono, 20 ms frames).
pub(crate) struct Voip {
    cmd: mpsc::UnboundedSender<Cmd>,
    pub mic: mpsc::Sender<Vec<i16>>,
    pub speaker: Mutex<mpsc::Receiver<Vec<i16>>>,
}

impl Voip {
    pub(crate) fn signaling(&self, blob: Vec<u8>) {
        let _ = self.cmd.send(Cmd::Signal(blob));
    }

    pub(crate) fn set_muted(&self, muted: bool) {
        let _ = self.cmd.send(Cmd::Muted(muted));
    }

    pub(crate) fn stop(&self) {
        let _ = self.cmd.send(Cmd::Stop);
    }
}

impl Drop for Voip {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The phone's address toward the Internet (no packet is sent: a UDP "connect" picks it).
async fn local_ip() -> Option<IpAddr> {
    let s = UdpSocket::bind("0.0.0.0:0").await.ok()?;
    s.connect("149.154.167.50:443").await.ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

fn random_u32() -> u32 {
    for _ in 0..8 {
        let mut b = [0u8; 4];
        if getrandom::getrandom(&mut b).is_ok() {
            let v = u32::from_be_bytes(b);
            if v != 0 {
                return v;
            }
        }
    }
    (crate::tg::fallback_random() as u32).max(1)
}

/// Starts a call's media once its key and its final phoneCall are known.
pub(crate) async fn start(key: Vec<u8>, outgoing: bool, reliable: bool, p2p: bool, servers: Servers) -> Result<(Voip, mpsc::UnboundedReceiver<VoipEvent>), String> {
    if key.len() != 256 {
        return Err("bad call key".into());
    }
    let ip = local_ip().await.ok_or("no network for the call")?;
    let sock = UdpSocket::bind(SocketAddr::new(ip, 0)).await.map_err(|e| e.to_string())?;
    let local = sock.local_addr().map_err(|e| e.to_string())?;
    let now = Instant::now();
    let creds = IceCreds::new();
    let mut rtc = Rtc::builder().set_rtp_mode(true).clear_codecs().enable_opus(true, false).set_local_ice_credentials(creds.clone()).build(now);
    let mid: Mid = "0".into();
    let local_ssrc = random_u32();
    {
        let mut api = rtc.direct_api();
        api.set_ice_controlling(outgoing);
        api.declare_media(mid, MediaKind::Audio);
        api.declare_stream_tx(Ssrc::from(local_ssrc), None, mid, None);
    }
    let fp = rtc.direct_api().local_dtls_fingerprint().clone();
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (mic_tx, mic_rx) = mpsc::channel(25);
    let (speaker_tx, speaker_rx) = mpsc::channel(100);
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    let mut s = Session {
        rtc,
        local,
        outgoing,
        p2p,
        cipher: Cipher::new(key, outgoing),
        reliable: reliable.then(Reliable::default),
        events: ev_tx,
        speaker: speaker_tx,
        mid,
        local_ssrc,
        creds,
        fingerprint: fp,
        setup_sent: false,
        queued_cands: vec![],
        remote_setup: false,
        pending_remote: vec![],
        dtls_up: false,
        offer_id: 0,
        offer_pending: false,
        offer_sent: false,
        send_pt: None,
        remote_ssrc: None,
        pending_offer: None,
        deferred_offer: None,
        channel: None,
        muted: false,
        pending: HashMap::new(),
        stun: servers.stun.iter().copied().filter(|a| a.is_ipv4()).collect(),
        stun_tries: 0,
        stun_next: Some(now),
        stun_done: false,
        turn: servers
            .turn
            .iter()
            .filter(|t| t.0.is_ipv4())
            .map(|(a, u, p)| Turn { server: *a, user: u.clone(), pass: p.clone(), realm: vec![], nonce: vec![], key: None, relay: None, perms: HashMap::new(), refresh_at: None, tries: 0, next_try: Some(now) })
            .collect(),
        remote_ips: vec![],
        out: vec![],
        started: now,
        dropped_at: None,
        done: false,
        enc: opus_pure::OpusEncoder::new(RATE, 1, opus_pure::Application::Voip).ok(),
        dec: opus_pure::OpusDecoder::new(RATE, 1).ok(),
        mic_queue: std::collections::VecDeque::new(),
        seq: (random_u32() & 0xffff) as u64,
        ts: random_u32(),
        marker: true,
        last_rx_seq: None,
        sent: 0,
        got: 0,
    };
    if let Some(e) = s.enc.as_mut() {
        e.bitrate_bps = 24_000;
    }
    if p2p
        && let Ok(c) = Candidate::host(local, "udp") {
            s.add_local(c);
        }
    log::info!("telegram call: media starting ({} framing, p2p {p2p}, {} STUN, {} TURN)", if reliable { "acked" } else { "simple" }, s.stun.len(), s.turn.len());
    tokio::spawn(s.run(sock, cmd_rx, mic_rx));
    Ok((Voip { cmd: cmd_tx, mic: mic_tx, speaker: Mutex::new(speaker_rx) }, ev_rx))
}

struct Session {
    rtc: Rtc,
    local: SocketAddr,
    outgoing: bool,
    p2p: bool,
    cipher: Cipher,
    reliable: Option<Reliable>,
    events: mpsc::UnboundedSender<VoipEvent>,
    speaker: mpsc::Sender<Vec<i16>>,
    mid: Mid,
    local_ssrc: u32,
    creds: IceCreds,
    fingerprint: Fingerprint,
    /// Our InitialSetup went: candidates may follow it.
    setup_sent: bool,
    queued_cands: Vec<String>,
    remote_setup: bool,
    pending_remote: Vec<String>,
    dtls_up: bool,
    offer_id: u32,
    offer_pending: bool,
    offer_sent: bool,
    send_pt: Option<u8>,
    remote_ssrc: Option<u32>,
    pending_offer: Option<Value>,
    deferred_offer: Option<Value>,
    channel: Option<ChannelId>,
    muted: bool,
    pending: HashMap<[u8; 12], Pending>,
    stun: Vec<SocketAddr>,
    stun_tries: u8,
    stun_next: Option<Instant>,
    stun_done: bool,
    turn: Vec<Turn>,
    /// The other side's candidate addresses (TURN permissions).
    remote_ips: Vec<IpAddr>,
    /// Raw UDP packets to send (STUN, TURN).
    out: Vec<(Vec<u8>, SocketAddr)>,
    started: Instant,
    dropped_at: Option<Instant>,
    done: bool,
    enc: Option<opus_pure::OpusEncoder>,
    dec: Option<opus_pure::OpusDecoder>,
    mic_queue: std::collections::VecDeque<i16>,
    seq: u64,
    ts: u32,
    marker: bool,
    last_rx_seq: Option<u16>,
    sent: u64,
    got: u64,
}

impl Session {
    async fn run(mut self, sock: UdpSocket, mut cmd: mpsc::UnboundedReceiver<Cmd>, mut mic: mpsc::Receiver<Vec<i16>>) {
        if self.outgoing {
            // InstanceV2ImplInternal::start: the caller sends its InitialSetup and its offer at once.
            self.send_initial_setup();
            self.send_offer();
        }
        let mut buf = vec![0u8; 2048];
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        loop {
            let timeout = loop {
                match self.rtc.poll_output() {
                    Ok(Output::Timeout(t)) => break t,
                    Ok(Output::Transmit(t)) => self.transmit(t.source, t.destination, &t.contents),
                    Ok(Output::Event(e)) => self.on_event(e),
                    Err(e) => {
                        log::warn!("telegram call: {e}");
                        self.fail("the call's media failed");
                        break Instant::now() + Duration::from_secs(1);
                    }
                }
            };
            for (b, to) in self.out.drain(..) {
                let _ = sock.send_to(&b, to).await;
            }
            if self.done {
                self.rtc.disconnect();
                return;
            }
            let wait = timeout.saturating_duration_since(Instant::now()).max(Duration::from_millis(1));
            tokio::select! {
                c = cmd.recv() => match c {
                    None | Some(Cmd::Stop) => {
                        self.rtc.disconnect();
                        return;
                    }
                    Some(Cmd::Signal(b)) => self.on_blob(&b),
                    Some(Cmd::Muted(m)) => {
                        self.muted = m;
                        self.send_media_state();
                    }
                },
                r = sock.recv_from(&mut buf) => match r {
                    Ok((n, from)) => self.on_udp(from, &buf[..n]),
                    // A socket that keeps failing (network gone) must not spin: a short pause,
                    // the call's own timeouts end it if it doesn't come back.
                    Err(e) => {
                        log::debug!("telegram call: UDP: {e}");
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                },
                _ = tick.tick() => {
                    while let Ok(f) = mic.try_recv() {
                        self.mic_queue.extend(f);
                    }
                    while self.mic_queue.len() > FRAME * 8 {
                        self.mic_queue.pop_front();
                    }
                    self.on_tick(Instant::now());
                }
                _ = tokio::time::sleep(wait) => {
                    let _ = self.rtc.handle_input(Input::Timeout(Instant::now()));
                }
            }
        }
    }

    fn fail(&mut self, why: &str) {
        if !self.done {
            self.done = true;
            let _ = self.events.send(VoipEvent::Failed(why.to_string()));
        }
    }

    // ---- Signalling ----

    fn send_signal(&mut self, msg: Value) {
        let bytes = msg.to_string().into_bytes();
        log::info!("telegram call: → {}", msg["@type"].as_str().unwrap_or("?"));
        match self.reliable.as_mut() {
            Some(r) => {
                for p in r.send(&mut self.cipher, &bytes, Instant::now()) {
                    let _ = self.events.send(VoipEvent::Signal(p));
                }
            }
            None => {
                let p = self.cipher.encrypt(&bytes);
                let _ = self.events.send(VoipEvent::Signal(p));
            }
        }
    }

    fn on_blob(&mut self, blob: &[u8]) {
        match self.reliable.as_mut() {
            Some(r) => {
                let (msgs, ack_now) = r.open(&mut self.cipher, blob, Instant::now());
                for m in msgs {
                    self.handle(&m);
                }
                // After the replies, which carry the acks when there are any.
                if ack_now
                    && let Some(r) = self.reliable.as_mut()
                    && let Some(p) = r.service(&mut self.cipher, Instant::now()) {
                        let _ = self.events.send(VoipEvent::Signal(p));
                    }
            }
            None => {
                if let Some(m) = self.cipher.decrypt(blob) {
                    self.handle(&m);
                }
            }
        }
    }

    fn handle(&mut self, raw: &[u8]) {
        // tgcalls accepts gzip in any version.
        let raw = if raw.starts_with(&[0x1f, 0x8b]) {
            let mut out = Vec::new();
            if flate2::read::GzDecoder::new(raw).take(2 << 20).read_to_end(&mut out).is_err() {
                return;
            }
            out
        } else {
            raw.to_vec()
        };
        let Ok(v) = serde_json::from_slice::<Value>(&raw) else { return };
        let kind = v["@type"].as_str().unwrap_or("");
        log::info!("telegram call: ← {kind}");
        match kind {
            "InitialSetup" => self.on_initial_setup(&v),
            "Candidates" => {
                for c in v["candidates"].as_array().cloned().unwrap_or_default() {
                    let Some(sdp) = c["sdpString"].as_str() else { continue };
                    if self.remote_setup {
                        self.add_remote(sdp);
                    } else if self.pending_remote.len() < 64 {
                        self.pending_remote.push(sdp.to_string());
                    }
                }
            }
            "NegotiateChannels" => self.on_negotiate(v),
            "MediaState" => {
                let _ = self.events.send(VoipEvent::RemoteMuted(v["muted"].as_bool().unwrap_or(false)));
            }
            _ => {}
        }
    }

    fn send_initial_setup(&mut self) {
        let setup = if self.outgoing { "actpass" } else { "passive" };
        let msg = json!({
            "@type": "InitialSetup", "ufrag": self.creds.ufrag, "pwd": self.creds.pass, "renomination": false,
            "fingerprints": [{ "hash": self.fingerprint.hash_func, "setup": setup, "fingerprint": hex_fingerprint(&self.fingerprint) }],
        });
        self.send_signal(msg);
        self.setup_sent = true;
        let cands = std::mem::take(&mut self.queued_cands);
        if !cands.is_empty() {
            self.send_candidates(cands);
        }
    }

    fn send_candidates(&mut self, cands: Vec<String>) {
        let list: Vec<Value> = cands.into_iter().map(|c| json!({ "sdpString": c })).collect();
        self.send_signal(json!({ "@type": "Candidates", "candidates": list }));
    }

    fn add_local(&mut self, c: Candidate) {
        let sdp = c.to_sdp_string();
        if self.rtc.add_local_candidate(c).is_none() {
            return;
        }
        log::info!("telegram call: local candidate {}", sdp.split(" typ ").nth(1).unwrap_or("?").split(' ').next().unwrap_or("?"));
        if self.setup_sent {
            self.send_candidates(vec![sdp]);
        } else {
            self.queued_cands.push(sdp);
        }
    }

    fn add_remote(&mut self, sdp: &str) {
        let sdp = sdp.trim().trim_start_matches("a=");
        let Ok(c) = Candidate::from_sdp_string(sdp) else { return };
        // One IPv4 UDP socket here: the other candidates can't pair with it.
        if c.proto() != Protocol::Udp || !c.addr().is_ipv4() {
            return;
        }
        let ip = c.addr().ip();
        self.rtc.add_remote_candidate(c);
        if !self.remote_ips.contains(&ip) {
            self.remote_ips.push(ip);
            for i in 0..self.turn.len() {
                if self.turn[i].relay.is_some() {
                    self.permit(i, ip);
                }
            }
        }
    }

    fn on_initial_setup(&mut self, v: &Value) {
        if self.remote_setup {
            return;
        }
        let (Some(ufrag), Some(pwd)) = (v["ufrag"].as_str(), v["pwd"].as_str()) else { return };
        let Some(f) = v["fingerprints"].as_array().and_then(|a| a.first()) else {
            self.fail("the other side sent no DTLS fingerprint");
            return;
        };
        let fp: Result<Fingerprint, _> = format!("{} {}", f["hash"].as_str().unwrap_or("sha-256"), f["fingerprint"].as_str().unwrap_or("")).parse();
        let Ok(fp) = fp else {
            self.fail("the other side's DTLS fingerprint is unreadable");
            return;
        };
        self.remote_setup = true;
        if !self.outgoing {
            self.send_initial_setup();
        }
        // NativeNetworkingImpl::setRemoteParams: "active" from the other side makes us the
        // server, "passive" the client; the caller's "actpass" leaves the caller the client.
        let client = match f["setup"].as_str() {
            Some("active") => false,
            Some("passive") => true,
            _ => self.outgoing,
        };
        {
            let mut api = self.rtc.direct_api();
            api.set_remote_ice_credentials(IceCreds { ufrag: ufrag.to_string(), pass: pwd.to_string() });
            api.set_remote_fingerprint(fp);
            if let Err(e) = api.start_dtls(client) {
                log::warn!("telegram call: DTLS: {e}");
                drop(api);
                self.fail("the call's encryption couldn't start");
                return;
            }
            api.start_sctp(client);
            if self.outgoing {
                // The caller opens the data channel (DCEP), as tgcalls.
                api.create_data_channel(ChannelConfig { label: "data".into(), ordered: true, reliability: Reliability::Reliable, negotiated: None, protocol: String::new() });
            }
        }
        for c in std::mem::take(&mut self.pending_remote) {
            self.add_remote(&c);
        }
    }

    fn send_offer(&mut self) {
        if self.offer_sent {
            return;
        }
        self.offer_sent = true;
        self.offer_pending = true;
        self.offer_id = random_u32();
        let msg = json!({
            "@type": "NegotiateChannels", "exchangeId": self.offer_id.to_string(),
            "contents": [{ "type": "audio", "ssrc": self.local_ssrc.to_string(), "payloadTypes": [opus_payload()], "rtpExtensions": [] }],
        });
        self.send_signal(msg);
    }

    /// ContentNegotiationContext::setRemoteNegotiationContent.
    fn on_negotiate(&mut self, m: Value) {
        let exchange = u32_of(&m["exchangeId"]);
        if self.offer_pending && exchange == Some(self.offer_id) {
            // The answer to our offer: the payload type it chose for our SSRC.
            self.offer_pending = false;
            for ct in m["contents"].as_array().cloned().unwrap_or_default() {
                if ct["type"] == "audio" && u32_of(&ct["ssrc"]) == Some(self.local_ssrc)
                    && let Some(p) = opus_of(&ct) {
                        let pt = p["id"].as_u64().unwrap_or(OPUS_PT as u64) as u8;
                        if pt != OPUS_PT {
                            log::warn!("telegram call: Opus as payload type {pt}, not {OPUS_PT}");
                        }
                        self.send_pt = Some(pt);
                    }
            }
            if let Some(d) = self.deferred_offer.take() {
                self.on_negotiate(d);
            }
            return;
        }
        if self.offer_pending {
            if self.outgoing {
                // Glare: the initiator wins. tgcalls' callee offers only after answering, so
                // this is its offer overtaking its answer: kept, answered once ours is settled.
                self.deferred_offer = Some(m);
                return;
            }
            self.offer_pending = false;
            self.offer_sent = false; // ours is dropped: offered again after answering
        }
        if !self.dtls_up {
            // Answered once SRTP can take the other side's packets.
            self.pending_offer = Some(m);
            return;
        }
        self.answer(m);
    }

    fn answer(&mut self, m: Value) {
        let mut contents = vec![];
        for ct in m["contents"].as_array().cloned().unwrap_or_default() {
            if ct["type"] != "audio" {
                continue; // no video here: left out of the answer, so not sent to us
            }
            let (Some(mut p), Some(ssrc)) = (opus_of(&ct), u32_of(&ct["ssrc"])) else { continue };
            p["feedbackTypes"] = json!([]);
            if p["parameters"].is_null() {
                p["parameters"] = json!({});
            }
            if self.remote_ssrc != Some(ssrc) {
                self.remote_ssrc = Some(ssrc);
                self.last_rx_seq = None;
                self.rtc.direct_api().expect_stream_rx(Ssrc::from(ssrc), None, self.mid, None);
            }
            let mut a = json!({ "type": "audio", "ssrc": ssrc.to_string(), "payloadTypes": [p], "rtpExtensions": [] });
            if let Some(g) = ct["ssrcGroups"].as_array().filter(|g| !g.is_empty()) {
                a["ssrcGroups"] = Value::Array(g.clone());
            }
            contents.push(a);
            break;
        }
        let exchange = match &m["exchangeId"] {
            Value::String(s) => s.clone(),
            v => u32_of(v).unwrap_or(0).to_string(),
        };
        self.send_signal(json!({ "@type": "NegotiateChannels", "exchangeId": exchange, "contents": contents }));
        // The callee offers its own audio after answering (nothing when already sent).
        self.send_offer();
    }

    fn send_media_state(&mut self) {
        let msg = media_state(self.muted).to_string();
        if let Some(id) = self.channel
            && let Some(mut ch) = self.rtc.channel(id) {
                let _ = ch.write(false, msg.as_bytes());
            }
    }

    // ---- Network ----

    fn on_event(&mut self, e: Event) {
        match e {
            Event::Connected => {
                if !self.dtls_up {
                    log::info!("telegram call: media connected");
                    self.dtls_up = true;
                    let _ = self.events.send(VoipEvent::Connected);
                    if let Some(m) = self.pending_offer.take() {
                        self.answer(m);
                    }
                }
            }
            Event::IceConnectionStateChange(s) => {
                log::info!("telegram call: ICE {s:?}");
                match s {
                    IceConnectionState::Disconnected => {
                        if self.dtls_up && self.dropped_at.is_none() {
                            self.dropped_at = Some(Instant::now());
                        }
                    }
                    IceConnectionState::Connected | IceConnectionState::Completed => self.dropped_at = None,
                    _ => {}
                }
            }
            Event::RtpPacket(p) => {
                if Some(*p.header.ssrc) != self.remote_ssrc || p.payload.is_empty() {
                    return;
                }
                let sn = p.header.sequence_number;
                if self.last_rx_seq.is_some_and(|l| (sn.wrapping_sub(l) as i16) <= 0) {
                    return; // repeated or late: no jitter buffer
                }
                self.last_rx_seq = Some(sn);
                let mut pcm = vec![0f32; FRAME * 6];
                if let Some(dec) = self.dec.as_mut()
                    && let Ok(n) = dec.decode(&p.payload, pcm.len(), &mut pcm) {
                        self.got += 1;
                        if self.got == 1 || self.got.is_multiple_of(500) {
                            log::info!("telegram call: {} audio frames received", self.got);
                        }
                        let frame: Vec<i16> = pcm[..n].iter().map(|&s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
                        let _ = self.speaker.try_send(frame);
                    }
            }
            Event::ChannelOpen(id, label) => {
                log::info!("telegram call: data channel {label:?} open");
                self.channel = Some(id);
                self.send_media_state();
            }
            Event::ChannelData(d) => {
                if !d.binary {
                    self.handle(&d.data);
                }
            }
            Event::Closed => self.fail("the call's connection closed"),
            _ => {}
        }
    }

    /// str0m's packets: through the TURN server when they leave from its relay.
    fn transmit(&mut self, source: SocketAddr, to: SocketAddr, contents: &[u8]) {
        if let Some(i) = self.turn.iter().position(|t| t.relay == Some(source)) {
            if !self.turn[i].perms.contains_key(&to.ip()) {
                self.permit(i, to.ip());
            }
            let tx = new_tx();
            let b = stun_encode(SEND_INDICATION, &tx, &[(A_PEER, xor_addr_encode(to, &tx)), (A_DATA, contents.to_vec())], None);
            self.out.push((b, self.turn[i].server));
        } else {
            self.out.push((contents.to_vec(), to));
        }
    }

    fn feed(&mut self, from: SocketAddr, to: SocketAddr, data: &[u8]) {
        if let Ok(contents) = data.try_into() {
            let _ = self.rtc.handle_input(Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source: from, destination: to, contents }));
        }
    }

    fn on_udp(&mut self, from: SocketAddr, data: &[u8]) {
        let turn = self.turn.iter().position(|t| t.server == from);
        if is_stun(data)
            && let Some(m) = Stun::parse(data) {
                if let Some(p) = self.pending.remove(&m.tx) {
                    self.on_stun_response(p, &m);
                    return;
                }
                if m.kind == DATA_INDICATION
                    && let Some(i) = turn {
                        if let (Some(peer), Some(d), Some(relay)) = (m.addr(A_PEER), m.attr(A_DATA), self.turn[i].relay) {
                            let d = d.to_vec();
                            self.feed(peer, relay, &d);
                        }
                        return;
                    }
            }
        if turn.is_some() && !self.stun.contains(&from) {
            return;
        }
        if !self.p2p {
            return; // relays only
        }
        let local = self.local;
        self.feed(from, local, data);
    }

    fn on_stun_response(&mut self, p: Pending, m: &Stun) {
        let now = Instant::now();
        match p {
            Pending::Binding => {
                if m.kind != BINDING_OK || self.stun_done {
                    return;
                }
                self.stun_done = true;
                if let Some(mapped) = m.addr(A_MAPPED)
                    && mapped != self.local
                    && let Ok(c) = Candidate::server_reflexive(mapped, self.local, "udp") {
                        self.add_local(c);
                    }
            }
            Pending::Allocate(i) => match m.kind {
                ALLOCATE_OK => {
                    let lifetime = m.attr(A_LIFETIME).filter(|v| v.len() == 4).map_or(600, |v| u32::from_be_bytes(v.try_into().unwrap_or([0, 0, 2, 88])));
                    let Some(relay) = m.addr(A_RELAYED) else { return };
                    let t = &mut self.turn[i];
                    t.relay = Some(relay);
                    t.next_try = None;
                    t.refresh_at = Some(now + Duration::from_secs(lifetime.saturating_sub(60).max(30) as u64));
                    log::info!("telegram call: TURN relay allocated");
                    if let Ok(c) = Candidate::relayed(relay, self.local, "udp") {
                        self.add_local(c);
                    }
                    for ip in self.remote_ips.clone() {
                        self.permit(i, ip);
                    }
                }
                ALLOCATE_ERR => {
                    let code = m.error();
                    let t = &mut self.turn[i];
                    if (code == 401 || code == 438) && t.tries < 3 {
                        if let Some(r) = m.attr(A_REALM) {
                            t.realm = r.to_vec();
                        }
                        if let Some(n) = m.attr(A_NONCE) {
                            t.nonce = n.to_vec();
                        }
                        t.key = Some(t.long_term_key());
                        self.allocate(i);
                    } else {
                        log::info!("telegram call: TURN refused ({code})");
                        t.next_try = None;
                    }
                }
                _ => {}
            },
            Pending::Refresh(i) | Pending::Permission(i, _) => {
                if (m.kind == REFRESH_ERR || m.kind == PERMISSION_ERR) && m.error() == 438 {
                    if let Some(n) = m.attr(A_NONCE) {
                        self.turn[i].nonce = n.to_vec();
                    }
                    match p {
                        Pending::Refresh(_) => self.refresh(i),
                        Pending::Permission(_, ip) => self.permit(i, ip),
                        _ => {}
                    }
                }
            }
        }
    }

    fn allocate(&mut self, i: usize) {
        let tx = new_tx();
        let t = &mut self.turn[i];
        t.tries += 1;
        t.next_try = Some(Instant::now() + Duration::from_secs(2));
        let b = t.request(ALLOCATE, &tx, vec![(A_TRANSPORT, vec![17, 0, 0, 0])]);
        self.out.push((b, t.server));
        self.pending.insert(tx, Pending::Allocate(i));
    }

    fn refresh(&mut self, i: usize) {
        let tx = new_tx();
        let t = &mut self.turn[i];
        t.refresh_at = Some(Instant::now() + Duration::from_secs(300));
        let b = t.request(REFRESH, &tx, vec![(A_LIFETIME, 600u32.to_be_bytes().to_vec())]);
        self.out.push((b, t.server));
        self.pending.insert(tx, Pending::Refresh(i));
    }

    fn permit(&mut self, i: usize, ip: IpAddr) {
        let tx = new_tx();
        let t = &mut self.turn[i];
        t.perms.insert(ip, Instant::now());
        let b = t.request(PERMISSION, &tx, vec![(A_PEER, xor_addr_encode(SocketAddr::new(ip, 0), &tx))]);
        self.out.push((b, t.server));
        self.pending.insert(tx, Pending::Permission(i, ip));
    }

    /// Every 20 ms: the timers, then a frame of sound.
    fn on_tick(&mut self, now: Instant) {
        let _ = self.rtc.handle_input(Input::Timeout(now));
        if let Some(r) = self.reliable.as_mut()
            && let Some(p) = r.poll(&mut self.cipher, now) {
                let _ = self.events.send(VoipEvent::Signal(p));
            }
        // STUN: three tries, a second apart.
        if self.p2p && !self.stun_done && self.stun_next.is_some_and(|t| t <= now) {
            if self.stun_tries < 3 {
                self.stun_tries += 1;
                self.stun_next = Some(now + Duration::from_secs(1));
                for s in self.stun.clone() {
                    let tx = new_tx();
                    self.out.push((stun_encode(BINDING, &tx, &[], None), s));
                    self.pending.insert(tx, Pending::Binding);
                }
            } else {
                self.stun_next = None;
            }
        }
        // TURN: allocate (retried), refresh, permissions every 4 minutes.
        for i in 0..self.turn.len() {
            let t = &self.turn[i];
            if t.relay.is_none() && t.next_try.is_some_and(|x| x <= now) {
                if t.tries < 4 {
                    self.allocate(i);
                } else {
                    self.turn[i].next_try = None;
                }
                continue;
            }
            if t.relay.is_some() {
                if t.refresh_at.is_some_and(|x| x <= now) {
                    self.refresh(i);
                }
                let stale: Vec<IpAddr> = self.turn[i].perms.iter().filter(|(_, at)| now.duration_since(**at) > Duration::from_secs(240)).map(|(ip, _)| *ip).collect();
                for ip in stale {
                    self.permit(i, ip);
                }
            }
        }
        if self.pending.len() > 256 {
            self.pending.clear();
        }
        if !self.dtls_up && now.duration_since(self.started) > CONNECT_TIMEOUT {
            self.fail("the call's media didn't connect");
            return;
        }
        if self.dropped_at.is_some_and(|t| now.duration_since(t) > DROPPED_TIMEOUT) {
            self.fail("the call's connection dropped");
            return;
        }
        let Some(pt) = self.send_pt.filter(|_| self.dtls_up) else {
            self.mic_queue.clear();
            return;
        };
        // One 20 ms frame (Opus silence when muted or when the app gave none).
        let data = if self.mic_queue.len() >= FRAME && !self.muted {
            let frame: Vec<f32> = self.mic_queue.drain(..FRAME).map(|s| s as f32 / 32768.0).collect();
            let mut packet = vec![0u8; opus_pure::MAX_PACKET_BYTES];
            match self.enc.as_mut().map(|e| e.encode(&frame, FRAME, &mut packet)) {
                Some(Ok(n)) if n > 0 => packet[..n].to_vec(),
                _ => OPUS_SILENCE.to_vec(),
            }
        } else {
            if self.muted {
                self.mic_queue.clear();
            }
            OPUS_SILENCE.to_vec()
        };
        let (seq, ts, marker) = (self.seq, self.ts, self.marker);
        let mut api = self.rtc.direct_api();
        if let Some(tx) = api.stream_tx(&Ssrc::from(self.local_ssrc)) {
            tx.write_rtp(RtpWrite::new(Pt::from(pt), SeqNo::from(seq), ts, now, data).marker(marker));
            self.sent += 1;
            if self.sent == 1 || self.sent.is_multiple_of(1500) {
                log::info!("telegram call: {} audio frames sent", self.sent);
            }
        }
        self.marker = false;
        self.seq += 1;
        self.ts = self.ts.wrapping_add(960);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_key() -> Vec<u8> {
        (0..256).map(|i| (i * 7 + 3) as u8).collect()
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    /// Vectors of our Go implementation (from an independent Python one of tgcalls'
    /// EncryptedConnection::encryptRawPacket).
    #[test]
    fn signalling_encryption_matches_the_vectors() {
        let msg = br#"{"@type":"Candidates","candidates":[]}"#;
        let mut caller = Cipher::new(test_key(), true);
        assert_eq!(caller.encrypt(msg), hex("0761ea84e393c1af7b3b26fc5564cd8d4e23d3b70582646821c7fa971a5f6139f5c8bdde1f9b81d5a7b857fba43b6a758fd61c83ce5dd7cbea93"));
        let mut callee = Cipher::new(test_key(), false);
        callee.counter = 4;
        let inc = hex("a066d2b8d1dafed313aa5019f99ee961f124599e59784840366ca7d1f5c13ef024540f4de79ae8e3cb66ca57402d1ed9bc3b45669a8d57785455");
        assert_eq!(callee.encrypt(msg), inc);
        assert_eq!(Cipher::new(test_key(), true).decrypt(&inc).unwrap(), msg);
        assert!(caller.decrypt(&inc).is_some());
        assert!(caller.decrypt(&inc).is_none(), "a repeat is refused");
        assert!(Cipher::new(test_key(), true).decrypt(&caller.encrypt(msg)).is_none(), "our own direction is refused");
        let mut bad = inc.clone();
        bad[30] ^= 1;
        assert!(Cipher::new(test_key(), true).decrypt(&bad).is_none());
    }

    #[test]
    fn replay_window() {
        let mut c = Cipher::new(test_key(), true);
        for n in [1, 3, 2, 100] {
            assert!(c.register(n), "{n}");
        }
        for n in [3, 100, 36] {
            assert!(!c.register(n), "{n}");
        }
        assert!(c.register(37));
    }

    /// Acked framing: messages both ways, a lost packet resent, repeats dropped.
    #[test]
    fn acked_messages_survive_a_loss() {
        let (mut ca, mut cb) = (Cipher::new(test_key(), true), Cipher::new(test_key(), false));
        let (mut ra, mut rb) = (Reliable::default(), Reliable::default());
        let t0 = Instant::now();
        let lost = ra.send(&mut ca, b"one", t0);
        assert_eq!(lost.len(), 1);
        let p2 = ra.send(&mut ca, b"two", t0);
        // The first is lost; the second packet carries both.
        let (msgs, ack_now) = rb.open(&mut cb, &p2[0], t0);
        assert_eq!(msgs, vec![b"one".to_vec(), b"two".to_vec()]);
        assert!(ack_now);
        let ack = rb.service(&mut cb, t0).unwrap();
        let (none, _) = ra.open(&mut ca, &ack, t0);
        assert!(none.is_empty());
        assert!(ra.unacked.is_empty(), "both acked");
        // The lost packet arriving late is a repeat.
        let (again, _) = rb.open(&mut cb, &lost[0], t0);
        assert!(again.is_empty());
        // Unacked: resent by the timer.
        let p3 = ra.send(&mut ca, b"three", t0);
        drop(p3);
        let resent = ra.poll(&mut ca, t0 + Duration::from_secs(6)).unwrap();
        let (msgs, _) = rb.open(&mut cb, &resent, t0);
        assert_eq!(msgs, vec![b"three".to_vec()]);
    }

    #[test]
    fn stun_round_trip() {
        let tx = new_tx();
        let a: SocketAddr = "203.0.113.5:40000".parse().unwrap();
        let b = stun_encode(ALLOCATE_OK, &tx, &[(A_RELAYED, xor_addr_encode(a, &tx)), (A_LIFETIME, 600u32.to_be_bytes().to_vec())], Some(&[1; 16]));
        let m = Stun::parse(&b).unwrap();
        assert_eq!(m.kind, ALLOCATE_OK);
        assert_eq!(m.addr(A_RELAYED), Some(a));
        assert!(m.attr(A_INTEGRITY).is_some());
        let v6: SocketAddr = "[2001:db8::1]:3478".parse().unwrap();
        assert_eq!(xor_addr_decode(&xor_addr_encode(v6, &tx), &tx), Some(v6));
    }

    /// Two calls of ours, caller and callee, through a fake Telegram (blobs relayed as they
    /// are): signalling, ICE, DTLS-SRTP, the data channel and sound both ways.
    async fn loopback(reliable: bool) {
        let key = test_key();
        let (a, mut ea) = start(key.clone(), true, reliable, true, Servers::default()).await.unwrap();
        let (b, mut eb) = start(key, false, reliable, true, Servers::default()).await.unwrap();
        let tone: Vec<i16> = (0..FRAME).map(|i| ((i as f32 * 0.3).sin() * 9000.0) as i16).collect();
        let (mut up_a, mut up_b, mut heard_a, mut heard_b) = (false, false, 0, 0);
        let mut muted_seen = false;
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut tick = tokio::time::interval(Duration::from_millis(20));
        while Instant::now() < deadline && !(heard_a > 20 && heard_b > 20 && muted_seen) {
            tokio::select! {
                Some(e) = ea.recv() => match e {
                    VoipEvent::Signal(p) => b.signaling(p),
                    VoipEvent::Connected => up_a = true,
                    VoipEvent::Failed(w) => panic!("caller: {w}"),
                    VoipEvent::RemoteMuted(m) => if m { muted_seen = true },
                },
                Some(e) = eb.recv() => match e {
                    VoipEvent::Signal(p) => a.signaling(p),
                    VoipEvent::Connected => {
                        up_b = true;
                        b.set_muted(false);
                    }
                    VoipEvent::Failed(w) => panic!("callee: {w}"),
                    VoipEvent::RemoteMuted(_) => {}
                },
                _ = tick.tick() => {
                    let _ = a.mic.try_send(tone.clone());
                    let _ = b.mic.try_send(tone.clone());
                    while a.speaker.lock().unwrap().try_recv().is_ok() { heard_a += 1 }
                    while b.speaker.lock().unwrap().try_recv().is_ok() { heard_b += 1 }
                    if heard_a > 20 && heard_b > 20 && !muted_seen {
                        b.set_muted(true);
                    }
                }
            }
        }
        assert!(up_a && up_b, "connected: {up_a} {up_b}");
        assert!(heard_a > 20 && heard_b > 20, "frames heard: caller {heard_a}, callee {heard_b}");
        assert!(muted_seen, "the callee's mute reached the caller over the data channel");
        a.stop();
        b.stop();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn loopback_call_acked_framing() {
        loopback(true).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn loopback_call_simple_framing() {
        loopback(false).await;
    }
}
