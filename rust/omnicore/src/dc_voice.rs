//! Discord voice and video calls in DMs and group DMs, as the web client makes them.
//!
//! Written from Discord's public documentation of voice connections (opcodes, close codes,
//! IP discovery, the `_rtpsize` encryption modes) and the public DAVE protocol whitepaper
//! (github.com/discord/dave-protocol); no code taken from other clients.
//!
//! A call: on the main gateway, op 4 (voice state update) with the DM's channel, and a ring
//! (POST /channels/<id>/call/ring). Discord answers with VOICE_STATE_UPDATE (our voice session
//! ID) and VOICE_SERVER_UPDATE (a token and the voice server). The voice WebSocket (v8) then
//! goes: identify → hello and ready (our SSRC, the server's UDP address, the encryption modes)
//! → IP discovery over UDP → select protocol → session description (the transport key).
//! Media is RTP on that UDP socket: Opus at 48 kHz, encrypted with the transport key
//! (aead_aes256_gcm_rtpsize, else aead_xchacha20_poly1305_rtpsize), and inside, each frame
//! once more end to end with DAVE (per-sender keys from an MLS group of the call's members).
//!
//! Here: every message of that handshake, IP discovery, RTP with both transport encryptions,
//! DAVE's frame format and its per-sender key ratchet (kept, tested). The calls themselves
//! (dc_call.rs) use the `davey` crate for DAVE's MLS group and frames, and `opus-pure` for Opus.

// DAVE's frame code here is the reference the tests check; dc_call.rs goes through davey.
#![allow(dead_code)]

use std::collections::BTreeMap;

use aes_gcm::aead::consts::{U8, U12};
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, AesGcm};
use chacha20poly1305::XChaCha20Poly1305;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;

/// Why a Discord call can't be placed or answered from Mosaik yet.
pub const NOT_YET: &str = "Discord ended the call: it requires its end-to-end encryption for calls (DAVE), and it didn't take ours";

/// Voice gateway version (v8: heartbeats acknowledge the last sequence number, binary DAVE messages).
pub const VOICE_GATEWAY_VERSION: u8 = 8;
/// Opus RTP payload type, sample rate and one 20 ms frame (RTP timestamps count samples).
pub const OPUS_PAYLOAD_TYPE: u8 = 120;
pub const OPUS_RATE: u32 = 48_000;
pub const OPUS_FRAME_SAMPLES: u32 = 960;
/// An Opus frame of silence: sent a few times after speaking stops, never DAVE-encrypted.
pub const OPUS_SILENCE: [u8; 3] = [0xF8, 0xFF, 0xFE];

// ---- Main gateway and REST ----

/// Op 4 on the main gateway: join a DM's call (`Some(channel)`) or leave it (`None`).
pub fn voice_state_update(channel: Option<&str>, mute: bool, video: bool) -> Value {
    voice_state_update_in(None, channel, mute, video)
}

/// Op 4 for a server's voice channel (`guild` set) or a DM's call (None); `channel` None leaves.
pub fn voice_state_update_in(guild: Option<&str>, channel: Option<&str>, mute: bool, video: bool) -> Value {
    json!({ "op": 4, "d": {
        "guild_id": guild, "channel_id": channel,
        "self_mute": mute, "self_deaf": false, "self_video": video,
    } })
}

/// Rings the DM's other members (REST path and body).
pub fn ring(channel: &str) -> (String, Value) {
    (format!("/channels/{channel}/call/ring"), json!({ "recipients": null }))
}

/// Stops our phone ringing for a call we decline (REST path and body).
pub fn stop_ringing(channel: &str, me: &str) -> (String, Value) {
    (format!("/channels/{channel}/call/stop-ringing"), json!({ "recipients": [me] }))
}

/// A call in a DM, from CALL_CREATE / CALL_UPDATE.
#[derive(Debug, PartialEq)]
pub struct CallInfo {
    pub channel: String,
    /// Members whose Discord rings for it right now.
    pub ringing: Vec<String>,
    /// The call's message in the chat ("started a call").
    pub message: String,
}

pub fn call_info(d: &Value) -> Option<CallInfo> {
    Some(CallInfo {
        channel: d["channel_id"].as_str()?.to_string(),
        ringing: d["ringing"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default(),
        message: d["message_id"].as_str().unwrap_or_default().to_string(),
    })
}

/// Where to open the voice WebSocket, from VOICE_SERVER_UPDATE.
#[derive(Debug, PartialEq)]
pub struct VoiceServer {
    pub token: String,
    /// The voice server's ID: the guild's, or for a DM call the channel's.
    pub server_id: String,
    pub url: String,
}

/// None while Discord is still picking a server (the endpoint comes null, then again).
pub fn voice_server(d: &Value) -> Option<VoiceServer> {
    let endpoint = d["endpoint"].as_str().filter(|e| !e.is_empty())?;
    let host = endpoint.trim_start_matches("wss://").trim_end_matches('/');
    let host = host.strip_suffix(":443").unwrap_or(host);
    Some(VoiceServer {
        token: d["token"].as_str()?.to_string(),
        server_id: d["guild_id"].as_str().or(d["channel_id"].as_str())?.to_string(),
        url: format!("wss://{host}/?v={VOICE_GATEWAY_VERSION}"),
    })
}

/// Our voice session ID, from a VOICE_STATE_UPDATE about us.
pub fn own_session(d: &Value, me: &str) -> Option<String> {
    (d["user_id"].as_str() == Some(me)).then(|| d["session_id"].as_str().map(String::from)).flatten()
}

// ---- Voice gateway ----

/// Transport encryption of the RTP packets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Aes256Gcm,
    XChaCha20Poly1305,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Aes256Gcm => "aead_aes256_gcm_rtpsize",
            Mode::XChaCha20Poly1305 => "aead_xchacha20_poly1305_rtpsize",
        }
    }

    /// AES-GCM when the server offers it (Discord prefers it), else XChaCha20 (always offered).
    pub fn pick(offered: &[&str]) -> Option<Mode> {
        [Mode::Aes256Gcm, Mode::XChaCha20Poly1305].into_iter().find(|m| offered.contains(&m.name()))
    }
}

/// The voice server's answer to identify (op 2).
#[derive(Debug, PartialEq)]
pub struct Ready {
    pub ssrc: u32,
    pub ip: String,
    pub port: u16,
    pub mode: Mode,
}

/// The transport key and DAVE version (op 4).
#[derive(Debug, PartialEq)]
pub struct Session {
    pub mode: Mode,
    pub key: [u8; 32],
    pub dave_version: u8,
}

/// What a voice gateway message asks for.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// Heartbeat every so many milliseconds (op 8).
    Heartbeat(u64),
    /// Find our public address over UDP with this, then send `select_protocol` (op 2).
    Discover(Ready),
    /// Media can flow (op 4).
    Session(Session),
    /// A DAVE message for the MLS part (op 21-31): opcode and its data.
    Dave(u8, Value),
    /// Someone joined (op 11) or left (op 13) the call.
    Joined(Vec<String>),
    /// Whose packets carry this SSRC (op 5, the others' speaking).
    Speaking(String, u32),
    Left(String),
    Other,
}

/// The voice gateway's side of a call: what to send, and what its messages mean.
pub struct Handshake {
    pub server_id: String,
    pub user_id: String,
    pub session_id: String,
    pub token: String,
    /// Highest DAVE version we take part in; 0 is none (DM calls then end with 4017).
    pub max_dave: u8,
    /// Last sequence number seen, acknowledged with each heartbeat.
    pub seq_ack: i64,
}

impl Handshake {
    pub fn identify(&self, video: bool) -> Value {
        json!({ "op": 0, "d": {
            "server_id": self.server_id, "user_id": self.user_id,
            "session_id": self.session_id, "token": self.token,
            "video": video, "max_dave_protocol_version": self.max_dave,
        } })
    }

    /// Resume after a dropped connection (op 7), when the close code allows it.
    pub fn resume(&self) -> Value {
        json!({ "op": 7, "d": {
            "server_id": self.server_id, "session_id": self.session_id,
            "token": self.token, "seq_ack": self.seq_ack,
        } })
    }

    pub fn heartbeat(&self, nonce: u64) -> Value {
        json!({ "op": 3, "d": { "t": nonce, "seq_ack": self.seq_ack } })
    }

    /// Our public address (from IP discovery) and the chosen encryption.
    pub fn select_protocol(address: &str, port: u16, mode: Mode) -> Value {
        json!({ "op": 1, "d": { "protocol": "udp", "data": { "address": address, "port": port, "mode": mode.name() } } })
    }

    /// Speaking (op 5): sent before the first audio packet of each burst.
    pub fn speaking(ssrc: u32, on: bool) -> Value {
        json!({ "op": 5, "d": { "speaking": if on { 1 } else { 0 }, "delay": 0, "ssrc": ssrc } })
    }

    pub fn on_text(&mut self, text: &str) -> Result<Event, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if let Some(s) = v["seq"].as_i64() {
            self.seq_ack = self.seq_ack.max(s);
        }
        let d = &v["d"];
        Ok(match v["op"].as_u64().unwrap_or(u64::MAX) {
            8 => Event::Heartbeat(d["heartbeat_interval"].as_f64().ok_or("hello without an interval")? as u64),
            2 => {
                let modes: Vec<&str> = d["modes"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
                Event::Discover(Ready {
                    ssrc: d["ssrc"].as_u64().ok_or("ready without an SSRC")? as u32,
                    ip: d["ip"].as_str().ok_or("ready without an address")?.to_string(),
                    port: d["port"].as_u64().ok_or("ready without a port")? as u16,
                    mode: Mode::pick(&modes).ok_or("no encryption mode in common")?,
                })
            }
            4 => {
                let key: Vec<u8> = d["secret_key"].as_array().map(|a| a.iter().filter_map(|b| b.as_u64().map(|b| b as u8)).collect()).unwrap_or_default();
                let mode = d["mode"].as_str().and_then(|m| Mode::pick(&[m])).ok_or("unknown encryption mode")?;
                Event::Session(Session {
                    mode,
                    key: key.try_into().map_err(|_| "the transport key isn't 32 bytes")?,
                    dave_version: d["dave_protocol_version"].as_u64().unwrap_or(0) as u8,
                })
            }
            11 => Event::Joined(d["user_ids"].as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(String::from)).collect()).unwrap_or_default()),
            13 => Event::Left(d["user_id"].as_str().unwrap_or_default().to_string()),
            5 => match (d["user_id"].as_str(), d["ssrc"].as_u64()) {
                (Some(u), Some(ssrc)) => Event::Speaking(u.to_string(), ssrc as u32),
                _ => Event::Other,
            },
            op @ 21..=31 => Event::Dave(op as u8, d.clone()),
            _ => Event::Other,
        })
    }

    /// A binary message (DAVE's MLS data): sequence number, opcode, payload.
    pub fn on_binary<'a>(&mut self, msg: &'a [u8]) -> Option<(u8, &'a [u8])> {
        let (seq, rest) = msg.split_first_chunk::<2>()?;
        let (op, payload) = rest.split_first()?;
        self.seq_ack = self.seq_ack.max(u16::from_be_bytes(*seq) as i64);
        Some((*op, payload))
    }
}

/// A binary message to the voice server: opcode then payload (no sequence number this way).
pub fn binary(op: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 1);
    out.push(op);
    out.extend_from_slice(payload);
    out
}

/// What a voice WebSocket close code means, and whether resuming may work.
pub fn close_reason(code: u16) -> (&'static str, bool) {
    match code {
        4006 => ("the voice session is no longer valid", false),
        4009 => ("the voice session timed out", false),
        4011 => ("voice server not found", false),
        4012 => ("unknown voice protocol", false),
        4014 => ("disconnected from the call", false),
        4015 => ("the voice server crashed", true),
        4016 => ("unknown encryption mode", false),
        4017 => (NOT_YET, false),
        4020 => ("bad request", false),
        4021 => ("rate limited", false),
        4022 => ("the call was ended", false),
        _ => ("the voice connection closed", true),
    }
}

// ---- UDP: IP discovery and RTP ----

/// IP discovery request: our SSRC; the server sends back the address it saw us from.
pub fn discovery_request(ssrc: u32) -> [u8; 74] {
    let mut p = [0u8; 74];
    p[0..2].copy_from_slice(&1u16.to_be_bytes());
    p[2..4].copy_from_slice(&70u16.to_be_bytes());
    p[4..8].copy_from_slice(&ssrc.to_be_bytes());
    p
}

/// Our public address and port from the IP discovery response.
pub fn discovery_response(p: &[u8]) -> Option<(String, u16)> {
    if p.len() < 74 || u16::from_be_bytes([p[0], p[1]]) != 2 {
        return None;
    }
    let addr = &p[8..72];
    let end = addr.iter().position(|&b| b == 0).unwrap_or(addr.len());
    let ip = std::str::from_utf8(&addr[..end]).ok()?.to_string();
    Some((ip, u16::from_be_bytes([p[72], p[73]]))).filter(|(ip, _)| !ip.is_empty())
}

pub fn rtp_header(payload_type: u8, seq: u16, timestamp: u32, ssrc: u32) -> [u8; 12] {
    let mut h = [0u8; 12];
    h[0] = 0x80;
    h[1] = payload_type & 0x7f;
    h[2..4].copy_from_slice(&seq.to_be_bytes());
    h[4..8].copy_from_slice(&timestamp.to_be_bytes());
    h[8..12].copy_from_slice(&ssrc.to_be_bytes());
    h
}

/// RTCP shares the socket (payload types 200-204 in the second byte): not media.
pub fn is_rtcp(p: &[u8]) -> bool {
    p.len() >= 2 && (200..=204).contains(&p[1])
}

/// The transport cipher's nonce: the packet's 32-bit counter, big-endian, then zeros.
fn transport_nonce<const N: usize>(counter: u32) -> [u8; N] {
    let mut n = [0u8; N];
    n[..4].copy_from_slice(&counter.to_be_bytes());
    n
}

fn transport_seal(mode: Mode, key: &[u8; 32], aad: &[u8], body: &[u8], counter: u32) -> Option<Vec<u8>> {
    let payload = Payload { msg: body, aad };
    match mode {
        Mode::Aes256Gcm => Aes256Gcm::new_from_slice(key).ok()?.encrypt((&transport_nonce::<12>(counter)).into(), payload).ok(),
        Mode::XChaCha20Poly1305 => XChaCha20Poly1305::new_from_slice(key).ok()?.encrypt((&transport_nonce::<24>(counter)).into(), payload).ok(),
    }
}

fn transport_open(mode: Mode, key: &[u8; 32], aad: &[u8], sealed: &[u8], counter: u32) -> Option<Vec<u8>> {
    let payload = Payload { msg: sealed, aad };
    match mode {
        Mode::Aes256Gcm => Aes256Gcm::new_from_slice(key).ok()?.decrypt((&transport_nonce::<12>(counter)).into(), payload).ok(),
        Mode::XChaCha20Poly1305 => XChaCha20Poly1305::new_from_slice(key).ok()?.decrypt((&transport_nonce::<24>(counter)).into(), payload).ok(),
    }
}

/// Our outgoing RTP stream: sequence, timestamp and nonce counter go up with each packet.
pub struct RtpSender {
    pub ssrc: u32,
    pub mode: Mode,
    key: [u8; 32],
    seq: u16,
    timestamp: u32,
    counter: u32,
}

impl RtpSender {
    pub fn new(ssrc: u32, session: &Session) -> Self {
        let r = random_u32();
        Self { ssrc, mode: session.mode, key: session.key, seq: r as u16, timestamp: r.rotate_left(16), counter: 0 }
    }

    /// One 20 ms Opus frame (already DAVE-encrypted when the call uses DAVE), as a packet.
    pub fn opus(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        let header = rtp_header(OPUS_PAYLOAD_TYPE, self.seq, self.timestamp, self.ssrc);
        let counter = self.counter;
        self.seq = self.seq.wrapping_add(1);
        self.timestamp = self.timestamp.wrapping_add(OPUS_FRAME_SAMPLES);
        self.counter = self.counter.wrapping_add(1);
        seal_rtp(self.mode, &self.key, &header, frame, counter)
    }
}

/// `_rtpsize`: the RTP header (and an extension's 4-byte header) in clear as associated data,
/// the rest encrypted, the tag, then the 4-byte nonce counter.
pub fn seal_rtp(mode: Mode, key: &[u8; 32], header: &[u8], body: &[u8], counter: u32) -> Option<Vec<u8>> {
    let mut out = header.to_vec();
    out.extend(transport_seal(mode, key, header, body, counter)?);
    out.extend_from_slice(&counter.to_be_bytes());
    Some(out)
}

/// A received media packet, decrypted (an RTP header extension's data dropped).
#[derive(Debug, PartialEq)]
pub struct Rtp {
    pub payload_type: u8,
    pub seq: u16,
    pub timestamp: u32,
    pub ssrc: u32,
    pub payload: Vec<u8>,
}

pub fn open_rtp(mode: Mode, key: &[u8; 32], p: &[u8]) -> Option<Rtp> {
    if p.len() < 12 + 4 + 16 || p[0] >> 6 != 2 {
        return None;
    }
    let csrcs = (p[0] & 0x0f) as usize;
    let extended = p[0] & 0x10 != 0;
    let mut clear = 12 + 4 * csrcs;
    let mut ext_len = 0;
    if extended {
        let words = p.get(clear + 2..clear + 4)?;
        ext_len = 4 * u16::from_be_bytes([words[0], words[1]]) as usize;
        clear += 4;
    }
    let (rest, counter) = p.split_at_checked(p.len() - 4)?;
    let (aad, sealed) = rest.split_at_checked(clear)?;
    let counter = u32::from_be_bytes(counter.try_into().ok()?);
    let mut plain = transport_open(mode, key, aad, sealed, counter)?;
    if ext_len > plain.len() {
        return None;
    }
    plain.drain(..ext_len);
    Some(Rtp {
        payload_type: p[1] & 0x7f,
        seq: u16::from_be_bytes([p[2], p[3]]),
        timestamp: u32::from_be_bytes([p[4], p[5], p[6], p[7]]),
        ssrc: u32::from_be_bytes([p[8], p[9], p[10], p[11]]),
        payload: plain,
    })
}

fn random_u32() -> u32 {
    let mut b = [0u8; 4];
    let _ = getrandom::getrandom(&mut b);
    u32::from_ne_bytes(b)
}

// ---- DAVE: end-to-end encrypted frames ----

/// The two bytes that end every DAVE frame.
pub const DAVE_MAGIC: [u8; 2] = [0xFA, 0xFA];
const DAVE_TAG: usize = 8;

/// AES-128-GCM with the 8-byte tag DAVE uses.
type DaveCipher = AesGcm<aes_gcm::aes::Aes128, U12, U8>;

pub fn uleb128(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

pub fn read_uleb128(p: &[u8], at: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *p.get(*at)?;
        *at += 1;
        v |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// The 96-bit nonce of a frame from its 32-bit one (little-endian, in the last 4 bytes).
fn dave_nonce(truncated: u32) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[8..].copy_from_slice(&truncated.to_le_bytes());
    n
}

/// The key generation a frame's nonce belongs to (its top byte).
pub fn dave_generation(truncated: u32) -> u32 {
    truncated >> 24
}

/// One Opus frame, encrypted end to end: Opus has no part left in clear (no unencrypted ranges).
/// `nonce` goes up by one per frame; its top byte is the key's generation.
pub fn dave_seal(key: &[u8; 16], nonce: u32, frame: &[u8]) -> Option<Vec<u8>> {
    if frame == OPUS_SILENCE {
        return Some(frame.to_vec());
    }
    let mut out = DaveCipher::new_from_slice(key).ok()?.encrypt((&dave_nonce(nonce)).into(), frame).ok()?;
    let mut tail = Vec::with_capacity(8);
    uleb128(nonce as u64, &mut tail);
    let size = DAVE_TAG + tail.len() + 1 + DAVE_MAGIC.len();
    out.extend(tail);
    out.push(size as u8);
    out.extend_from_slice(&DAVE_MAGIC);
    Some(out)
}

/// A received frame, decrypted with its sender's key for the frame's generation. Frames
/// without the marker (silence, or before DAVE started) come back as they are.
pub fn dave_open(key_for: impl FnOnce(u32) -> Option<[u8; 16]>, frame: &[u8]) -> Option<Vec<u8>> {
    let n = frame.len();
    if n < 3 || frame[n - 2..] != DAVE_MAGIC {
        return Some(frame.to_vec());
    }
    let size = frame[n - 3] as usize;
    let start = n.checked_sub(size)?;
    if size < DAVE_TAG + 1 + 1 + 2 {
        return None;
    }
    let tag = &frame[start..start + DAVE_TAG];
    let mut at = start + DAVE_TAG;
    let nonce = u32::try_from(read_uleb128(frame, &mut at)?).ok()?;
    // Parts left in clear, as (offset, size) pairs: authenticated, not encrypted.
    let mut ranges = Vec::new();
    while at < n - 3 {
        ranges.push((read_uleb128(frame, &mut at)? as usize, read_uleb128(frame, &mut at)? as usize));
    }
    if at != n - 3 {
        return None;
    }
    let body = &frame[..start];
    let (mut aad, mut sealed, mut pos) = (Vec::new(), Vec::new(), 0);
    for &(off, len) in &ranges {
        let end = off.checked_add(len).filter(|&e| off >= pos && e <= body.len())?;
        sealed.extend_from_slice(&body[pos..off]);
        aad.extend_from_slice(&body[off..end]);
        pos = end;
    }
    sealed.extend_from_slice(&body[pos..]);
    sealed.extend_from_slice(tag);
    let key = key_for(dave_generation(nonce))?;
    let plain = DaveCipher::new_from_slice(&key).ok()?.decrypt((&dave_nonce(nonce)).into(), Payload { msg: &sealed, aad: &aad }).ok()?;
    // Put the clear parts back between the decrypted ones.
    let (mut out, mut p, mut pos) = (Vec::with_capacity(body.len()), 0, 0);
    for &(off, len) in &ranges {
        out.extend_from_slice(&plain[p..p + (off - pos)]);
        p += off - pos;
        out.extend_from_slice(&body[off..off + len]);
        pos = off + len;
    }
    out.extend_from_slice(&plain[p..]);
    Some(out)
}

/// MLS's ExpandWithLabel (RFC 9420 §8) over HKDF-SHA256: DAVE's ciphersuite is
/// MLS_128_DHKEMP256_AES128GCM_SHA256_P256.
pub fn expand_with_label(secret: &[u8], label: &str, context: &[u8], len: u16) -> Vec<u8> {
    let info = kdf_label(label, context, len);
    let mut out = Vec::with_capacity(len as usize);
    let mut t: Vec<u8> = Vec::new();
    let mut i = 1u8;
    while out.len() < len as usize {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret).expect("HMAC takes any key");
        mac.update(&t);
        mac.update(&info);
        mac.update(&[i]);
        t = mac.finalize().into_bytes().to_vec();
        out.extend_from_slice(&t);
        i += 1;
    }
    out.truncate(len as usize);
    out
}

/// KDFLabel { uint16 length; opaque label<V> = "MLS 1.0 " + label; opaque context<V> }.
fn kdf_label(label: &str, context: &[u8], len: u16) -> Vec<u8> {
    let full = format!("MLS 1.0 {label}");
    let mut info = len.to_be_bytes().to_vec();
    mls_varint(full.len(), &mut info);
    info.extend_from_slice(full.as_bytes());
    mls_varint(context.len(), &mut info);
    info.extend_from_slice(context);
    info
}

/// MLS variable-length integer (RFC 9420 §2.1.2): 1, 2 or 4 bytes.
fn mls_varint(n: usize, out: &mut Vec<u8>) {
    if n < 1 << 6 {
        out.push(n as u8);
    } else if n < 1 << 14 {
        out.extend_from_slice(&((n as u16) | 0x4000).to_be_bytes());
    } else {
        out.extend_from_slice(&((n as u32) | 0x8000_0000).to_be_bytes());
    }
}

/// One sender's keys: MLS's hash ratchet from the base secret the MLS group exports for them
/// (label "Discord Secure Frames v0", their user ID as 8 little-endian bytes, 16 bytes).
pub struct KeyRatchet {
    secret: Vec<u8>,
    next: u32,
    keys: BTreeMap<u32, [u8; 16]>,
}

/// Generations kept behind the newest, for frames that come late.
const RATCHET_KEEP: u32 = 4;

impl KeyRatchet {
    pub fn new(base_secret: &[u8]) -> Self {
        Self { secret: base_secret.to_vec(), next: 0, keys: BTreeMap::new() }
    }

    /// The key of a generation: derived forward as needed; too old ones are gone.
    pub fn key(&mut self, generation: u32) -> Option<[u8; 16]> {
        if let Some(k) = self.keys.get(&generation) {
            return Some(*k);
        }
        if generation < self.next || generation - self.next > 256 {
            return None;
        }
        while self.next <= generation {
            let ctx = self.next.to_be_bytes();
            let key: [u8; 16] = expand_with_label(&self.secret, "key", &ctx, 16).try_into().ok()?;
            self.secret = expand_with_label(&self.secret, "secret", &ctx, 32);
            self.keys.insert(self.next, key);
            self.next += 1;
        }
        let oldest = self.next.saturating_sub(RATCHET_KEEP + 1);
        self.keys.retain(|&g, _| g >= oldest);
        self.keys.get(&generation).copied()
    }
}

/// The context the MLS exporter takes for a member's base secret.
pub fn sender_context(user_id: u64) -> [u8; 8] {
    user_id.to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_gateway_messages() {
        let v = voice_state_update(Some("123"), false, true);
        assert_eq!(v["op"], 4);
        assert_eq!(v["d"]["channel_id"], "123");
        assert!(v["d"]["guild_id"].is_null());
        assert_eq!(v["d"]["self_video"], true);
        assert!(voice_state_update(None, false, false)["d"]["channel_id"].is_null());
        assert_eq!(ring("9").0, "/channels/9/call/ring");
        assert_eq!(stop_ringing("9", "1").1, json!({ "recipients": ["1"] }));

        assert_eq!(voice_server(&json!({ "token": "t", "guild_id": null, "channel_id": "5", "endpoint": null })), None);
        let s = voice_server(&json!({ "token": "t", "guild_id": null, "channel_id": "5", "endpoint": "c-ams01-1234.discord.media:443" })).unwrap();
        assert_eq!(s.server_id, "5");
        assert_eq!(s.url, "wss://c-ams01-1234.discord.media/?v=8");
        assert_eq!(own_session(&json!({ "user_id": "1", "session_id": "s" }), "1").as_deref(), Some("s"));
        assert_eq!(own_session(&json!({ "user_id": "2", "session_id": "s" }), "1"), None);
        let c = call_info(&json!({ "channel_id": "5", "ringing": ["1", "2"], "message_id": "7" })).unwrap();
        assert_eq!(c.ringing, vec!["1", "2"]);
    }

    #[test]
    fn voice_gateway_handshake() {
        let mut h = Handshake { server_id: "5".into(), user_id: "1".into(), session_id: "s".into(), token: "t".into(), max_dave: 1, seq_ack: -1 };
        let id = h.identify(false);
        assert_eq!(id["op"], 0);
        assert_eq!(id["d"]["server_id"], "5");
        assert_eq!(id["d"]["max_dave_protocol_version"], 1);
        assert_eq!(h.on_text(r#"{"op":8,"d":{"heartbeat_interval":13750.0}}"#), Ok(Event::Heartbeat(13750)));
        let ready = h.on_text(r#"{"op":2,"seq":1,"d":{"ssrc":42,"ip":"1.2.3.4","port":50001,"modes":["aead_xchacha20_poly1305_rtpsize","aead_aes256_gcm_rtpsize"]}}"#);
        assert_eq!(ready, Ok(Event::Discover(Ready { ssrc: 42, ip: "1.2.3.4".into(), port: 50001, mode: Mode::Aes256Gcm })));
        assert_eq!(h.seq_ack, 1);
        assert_eq!(h.heartbeat(9)["d"], json!({ "t": 9, "seq_ack": 1 }));
        let sel = Handshake::select_protocol("5.6.7.8", 4000, Mode::Aes256Gcm);
        assert_eq!(sel["d"]["data"]["mode"], "aead_aes256_gcm_rtpsize");
        let key: Vec<u8> = (0..32).collect();
        let desc = format!(r#"{{"op":4,"seq":2,"d":{{"mode":"aead_xchacha20_poly1305_rtpsize","secret_key":{key:?},"dave_protocol_version":1}}}}"#);
        match h.on_text(&desc).unwrap() {
            Event::Session(s) => {
                assert_eq!(s.mode, Mode::XChaCha20Poly1305);
                assert_eq!(s.key[31], 31);
                assert_eq!(s.dave_version, 1);
            }
            e => panic!("{e:?}"),
        }
        assert!(matches!(h.on_text(r#"{"op":24,"seq":3,"d":{"transition_id":0,"epoch":1}}"#), Ok(Event::Dave(24, _))));
        assert_eq!(h.on_binary(&[0, 9, 25, 0xAA]), Some((25, &[0xAA][..])));
        assert_eq!(h.seq_ack, 9);
        assert_eq!(binary(26, &[1, 2]), vec![26, 1, 2]);
        assert!(h.on_text(r#"{"op":2,"d":{"ssrc":1,"ip":"x","port":1,"modes":["xsalsa20_poly1305"]}}"#).is_err());
        assert_eq!(close_reason(4017).0, NOT_YET);
        assert!(close_reason(4015).1 && !close_reason(4006).1);
    }

    #[test]
    fn ip_discovery() {
        let req = discovery_request(0x01020304);
        assert_eq!(&req[..8], &[0, 1, 0, 70, 1, 2, 3, 4]);
        assert!(req[8..].iter().all(|&b| b == 0));
        let mut resp = [0u8; 74];
        resp[1] = 2;
        resp[3] = 70;
        resp[8..19].copy_from_slice(b"203.0.113.7");
        resp[72..].copy_from_slice(&50123u16.to_be_bytes());
        assert_eq!(discovery_response(&resp), Some(("203.0.113.7".into(), 50123)));
        assert_eq!(discovery_response(&req), None);
    }

    #[test]
    fn rtp_both_transport_modes() {
        for mode in [Mode::Aes256Gcm, Mode::XChaCha20Poly1305] {
            let session = Session { mode, key: [7; 32], dave_version: 0 };
            let mut tx = RtpSender::new(42, &session);
            let a = tx.opus(b"frame one").unwrap();
            let b = tx.opus(b"frame two").unwrap();
            assert_eq!(a.len(), 12 + 9 + 16 + 4);
            assert_eq!(&a[a.len() - 4..], &[0, 0, 0, 0]);
            assert_eq!(&b[b.len() - 4..], &[0, 0, 0, 1]);
            let ra = open_rtp(mode, &[7; 32], &a).unwrap();
            let rb = open_rtp(mode, &[7; 32], &b).unwrap();
            assert_eq!((ra.payload_type, ra.ssrc, ra.payload.as_slice()), (OPUS_PAYLOAD_TYPE, 42, &b"frame one"[..]));
            assert_eq!(rb.seq, ra.seq.wrapping_add(1));
            assert_eq!(rb.timestamp, ra.timestamp.wrapping_add(OPUS_FRAME_SAMPLES));
            // Tampered header (associated data) or wrong key: refused.
            let mut bad = a.clone();
            bad[3] ^= 1;
            assert_eq!(open_rtp(mode, &[7; 32], &bad), None);
            assert_eq!(open_rtp(mode, &[8; 32], &a), None);
        }
    }

    #[test]
    fn rtp_header_extension_stays_out_of_the_payload() {
        // As Discord's clients send it: X bit, the extension's 4-byte header in clear, its data encrypted.
        let mut header = rtp_header(OPUS_PAYLOAD_TYPE, 1, 960, 9).to_vec();
        header[0] |= 0x10;
        header.extend_from_slice(&[0xBE, 0xDE, 0, 1]);
        let mut body = vec![0x10, 0xAA, 0, 0];
        body.extend_from_slice(b"opus");
        let p = seal_rtp(Mode::Aes256Gcm, &[3; 32], &header, &body, 5).unwrap();
        assert_eq!(open_rtp(Mode::Aes256Gcm, &[3; 32], &p).unwrap().payload, b"opus");
        assert!(!is_rtcp(&p));
        assert!(is_rtcp(&[0x81, 201, 0, 7]));
    }

    #[test]
    fn uleb128_round_trip() {
        for (v, bytes) in [(0u64, vec![0]), (127, vec![0x7f]), (128, vec![0x80, 1]), (300, vec![0xAC, 0x02]), (0x0100_0001, vec![0x81, 0x80, 0x80, 0x08])] {
            let mut out = Vec::new();
            uleb128(v, &mut out);
            assert_eq!(out, bytes);
            let mut at = 0;
            assert_eq!(read_uleb128(&out, &mut at), Some(v));
            assert_eq!(at, out.len());
        }
        assert_eq!(read_uleb128(&[0x80], &mut 0), None);
    }

    #[test]
    fn dave_frames() {
        let key = [0x11; 16];
        let nonce = 0x0100_0005; // generation 1, frame 5
        let frame = b"an opus frame";
        let sealed = dave_seal(&key, nonce, frame).unwrap();
        // ciphertext, 8-byte tag, ULEB128 nonce (4 bytes), size, 0xFAFA.
        assert_eq!(sealed.len(), frame.len() + 8 + 4 + 1 + 2);
        assert_eq!(&sealed[sealed.len() - 2..], &DAVE_MAGIC);
        assert_eq!(sealed[sealed.len() - 3] as usize, 8 + 4 + 1 + 2);
        assert_ne!(&sealed[..frame.len()], frame);
        let mut asked = None;
        let opened = dave_open(|g| { asked = Some(g); Some(key) }, &sealed).unwrap();
        assert_eq!(opened, frame);
        assert_eq!(asked, Some(1));
        assert_eq!(dave_open(|_| Some([0x12; 16]), &sealed), None);
        let mut bad = sealed.clone();
        bad[0] ^= 1;
        assert_eq!(dave_open(|_| Some(key), &bad), None);
        // Silence and frames from before DAVE pass as they are.
        assert_eq!(dave_seal(&key, 1, &OPUS_SILENCE).unwrap(), OPUS_SILENCE);
        assert_eq!(dave_open(|_| None, b"plain").unwrap(), b"plain");
    }

    #[test]
    fn dave_frame_with_a_part_in_clear() {
        // Video codecs keep some bytes in clear (authenticated): built by hand as the format says.
        let key = [0x22; 16];
        let (clear, secret) = (b"HDR".as_slice(), b"payload".as_slice());
        let nonce = 3u32;
        let sealed = DaveCipher::new_from_slice(&key).unwrap().encrypt((&dave_nonce(nonce)).into(), Payload { msg: secret, aad: clear }).unwrap();
        let (ct, tag) = sealed.split_at(secret.len());
        let mut frame = clear.to_vec();
        frame.extend_from_slice(ct);
        let mut tail = tag.to_vec();
        uleb128(nonce as u64, &mut tail);
        uleb128(0, &mut tail);
        uleb128(3, &mut tail);
        let size = tail.len() + 3;
        frame.extend(tail);
        frame.push(size as u8);
        frame.extend_from_slice(&DAVE_MAGIC);
        assert_eq!(dave_open(|_| Some(key), &frame).unwrap(), b"HDRpayload");
    }

    #[test]
    fn mls_labels_and_ratchet() {
        // KDFLabel for ("key", generation 1, 16 bytes).
        assert_eq!(kdf_label("key", &1u32.to_be_bytes(), 16), [&[0, 16, 11][..], b"MLS 1.0 key", &[4, 0, 0, 0, 1]].concat());
        let mut v = Vec::new();
        mls_varint(37, &mut v);
        mls_varint(15293, &mut v);
        assert_eq!(v, [0x25, 0x7b, 0xbd]);
        // HKDF-Expand over HMAC-SHA256, checked against RFC 5869 test case 1 (PRK and info given).
        let prk = hex("077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5");
        let info = hex("f0f1f2f3f4f5f6f7f8f9");
        let okm = hkdf::Hkdf::<Sha256>::from_prk(&prk).unwrap();
        let mut want = [0u8; 42];
        okm.expand(&info, &mut want).unwrap();
        assert_eq!(&want[..], &hex("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865")[..]);
        // Our ExpandWithLabel is that HKDF-Expand with the KDFLabel as info.
        let mut ours = [0u8; 16];
        okm.expand(&kdf_label("key", &[0, 0, 0, 0], 16), &mut ours).unwrap();
        assert_eq!(expand_with_label(&prk, "key", &[0, 0, 0, 0], 16), ours);

        let mut r = KeyRatchet::new(&[5; 16]);
        let k0 = r.key(0).unwrap();
        let k3 = r.key(3).unwrap();
        assert_ne!(k0, k3);
        assert_eq!(r.key(0), Some(k0));
        assert_eq!(KeyRatchet::new(&[5; 16]).key(3), Some(k3));
        r.key(20).unwrap();
        assert_eq!(r.key(3), None);
        assert_eq!(r.key(1000), None);
        assert_eq!(sender_context(0x0102), [2, 1, 0, 0, 0, 0, 0, 0]);
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
}
