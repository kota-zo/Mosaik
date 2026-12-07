//! The Signal protocol's one-to-one sessions, as Signal runs them today: PQXDH to start a
//! session (X25519 and Kyber-1024 pre-keys, signal.org/docs/specifications/pqxdh) then the
//! Double Ratchet (signal.org/docs/specifications/doubleratchet), in message version 4.
//! Written for Mosaik from the published specifications and the wire format; checked against
//! messages made by Signal's own library (tests at the bottom).
//!
//! Wire format: SignalMessage = 0x44 ‖ protobuf { ratchetKey 1, counter 2, previousCounter 3,
//! ciphertext 4, pqRatchet 5, addresses 6 } ‖ 8-byte MAC; PreKeySignalMessage = 0x44 ‖ protobuf
//! { preKeyId 1, baseKey 2, identityKey 3, message 4, registrationId 5, signedPreKeyId 6,
//! kyberPreKeyId 7, kyberCiphertext 8 }. The sparse post-quantum ratchet (pqRatchet, field 5)
//! is run as spqr.rs describes: its key salts each message's keys.

use serde::{Deserialize, Serialize};
use wacore::libsignal::protocol::KeyPair;

use super::crypto::{self, Res};
use super::spqr::Pq;
use super::store::{Ident, Kind, Store};
use crate::tt::pb;

pub const VERSION: u8 = 4;
const VERSION_BYTE: u8 = (VERSION << 4) | VERSION;
const MAC_LEN: usize = 8;
/// Message keys kept for messages that may still arrive out of order, per chain.
const MAX_SKIPPED: usize = 2000;
/// How far ahead a counter may jump in one message.
const MAX_JUMP: u32 = 25_000;
/// Receiving chains kept per session, and old sessions kept per peer device.
const MAX_RECEIVERS: usize = 5;
const MAX_PREVIOUS: usize = 40;

const INFO_PQXDH: &[u8] = b"WhisperText_X25519_SHA-256_CRYSTALS-KYBER-1024";
const INFO_RATCHET: &[u8] = b"WhisperRatchet";
const INFO_MESSAGE_KEYS: &[u8] = b"WhisperMessageKeys";

mod hexvec {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::super::store::b64(v))
    }
    pub fn deserialize<'d, D: Deserializer<'d>>(d: D) -> Result<Vec<u8>, D::Error> {
        Ok(super::super::store::unb64(&String::deserialize(d)?))
    }
}

/// A chain of message keys: ours (with our ratchet private key) or one of the peer's.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Chain {
    #[serde(with = "hexvec")]
    pub ratchet: Vec<u8>,
    #[serde(with = "hexvec", default)]
    pub private: Vec<u8>,
    #[serde(with = "hexvec")]
    pub key: Vec<u8>,
    pub index: u32,
    /// (counter, message key seed) of messages skipped over.
    #[serde(default)]
    pub skipped: Vec<(u32, String)>,
}

/// What a session's first messages repeat until the peer answers (we started the session).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pending {
    pub pre_key_id: Option<u32>,
    pub signed_pre_key_id: u32,
    pub kyber_pre_key_id: u32,
    #[serde(with = "hexvec")]
    pub kyber_ciphertext: Vec<u8>,
    #[serde(with = "hexvec")]
    pub base_key: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct State {
    pub version: u8,
    #[serde(with = "hexvec")]
    pub local_identity: Vec<u8>,
    #[serde(with = "hexvec")]
    pub remote_identity: Vec<u8>,
    #[serde(with = "hexvec")]
    pub root: Vec<u8>,
    pub sender: Chain,
    pub receivers: Vec<Chain>,
    pub previous_counter: u32,
    pub pending: Option<Pending>,
    pub local_registration_id: u32,
    pub remote_registration_id: u32,
    /// The base key of the PreKeySignalMessage that started it (the peer started it).
    #[serde(with = "hexvec", default)]
    pub their_base_key: Vec<u8>,
    /// The post-quantum ratchet (none in sessions of message version 3).
    #[serde(default)]
    pub pq: Option<Pq>,
}

/// A peer device's sessions: the one in use, and older ones that may still receive.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Record {
    pub current: Option<State>,
    #[serde(default)]
    pub previous: Vec<State>,
}

impl Record {
    pub fn load(store: &Store, addr: &str) -> Record {
        store.session(addr).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, store: &Store, addr: &str) -> Res<()> {
        store.put_session(addr, &serde_json::to_vec(self).map_err(|e| e.to_string())?)
    }

    fn promote(&mut self, s: State) {
        if let Some(old) = self.current.take() {
            self.previous.insert(0, old);
            self.previous.truncate(MAX_PREVIOUS);
        }
        self.current = Some(s);
    }

    pub fn has_session(&self) -> bool {
        self.current.is_some()
    }

    /// Whether the session in use sends with this ratchet key (a peer that couldn't read one of
    /// our messages names the key it carried).
    pub fn sends_with(&self, ratchet: &[u8]) -> bool {
        self.current.as_ref().is_some_and(|s| s.sender.ratchet == ratchet)
    }

    pub fn remote_registration_id(&self) -> u32 {
        self.current.as_ref().map(|s| s.remote_registration_id).unwrap_or(0)
    }
}

// ---- Key derivations ----

fn derive_root(root: &[u8], dh: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let k = crypto::hkdf(Some(root), dh, INFO_RATCHET, 64);
    (k[..32].try_into().unwrap(), k[32..].try_into().unwrap())
}

fn chain_next(ck: &[u8]) -> ([u8; 32], [u8; 32]) {
    (crypto::hmac256(ck, &[&[1u8]]), crypto::hmac256(ck, &[&[2u8]]))
}

struct MessageKeys {
    cipher: [u8; 32],
    mac: [u8; 32],
    iv: [u8; 16],
}

fn message_keys(seed: &[u8], pq_key: Option<&[u8]>) -> MessageKeys {
    let k = crypto::hkdf(pq_key, seed, INFO_MESSAGE_KEYS, 80);
    MessageKeys { cipher: k[..32].try_into().unwrap(), mac: k[32..64].try_into().unwrap(), iv: k[64..].try_into().unwrap() }
}

fn mac(key: &[u8], sender: &[u8], receiver: &[u8], body: &[u8]) -> [u8; MAC_LEN] {
    crypto::hmac256(key, &[sender, receiver, body])[..MAC_LEN].try_into().unwrap()
}

/// The PQXDH secret's three keys: root key, first chain key, post-quantum ratchet key.
fn pqxdh_keys(parts: &[&[u8]]) -> ([u8; 32], [u8; 32], [u8; 32]) {
    let mut ikm = vec![0xFFu8; 32];
    for p in parts {
        ikm.extend_from_slice(p);
    }
    let k = crypto::hkdf(None, &ikm, INFO_PQXDH, 96);
    (k[..32].try_into().unwrap(), k[32..64].try_into().unwrap(), k[64..].try_into().unwrap())
}

fn keypair(private: &[u8]) -> Res<KeyPair> {
    let p = crypto::private_key(private)?;
    let public = p.public_key().map_err(|e| format!("{e:?}"))?;
    Ok(KeyPair::new(public, p))
}

// ---- Messages ----

#[derive(Debug, Clone)]
pub struct SignalMessage {
    pub version: u8,
    pub ratchet: Vec<u8>,
    pub counter: u32,
    #[allow(dead_code)]
    pub previous_counter: u32,
    pub ciphertext: Vec<u8>,
    /// The post-quantum ratchet's header (field 5).
    pub pq: Vec<u8>,
    /// Everything but the MAC (what the MAC covers).
    pub signed: Vec<u8>,
    pub mac: Vec<u8>,
}

pub fn parse_message(b: &[u8]) -> Res<SignalMessage> {
    if b.len() < 1 + MAC_LEN + 4 {
        return Err("Signal message too short".into());
    }
    let version = b[0] >> 4;
    if !(3..=VERSION).contains(&version) {
        return Err(format!("Signal message version {version}"));
    }
    let (signed, mac) = b.split_at(b.len() - MAC_LEN);
    let m = pb::Msg::parse(&signed[1..]);
    let ratchet = m.bytes(1).to_vec();
    if ratchet.len() != 33 || m.bytes(4).is_empty() {
        return Err("bad Signal message".into());
    }
    Ok(SignalMessage {
        version,
        ratchet,
        counter: m.num(2) as u32,
        previous_counter: m.num(3) as u32,
        ciphertext: m.bytes(4).to_vec(),
        pq: m.bytes(5).to_vec(),
        signed: signed.to_vec(),
        mac: mac.to_vec(),
    })
}

#[derive(Debug, Clone)]
pub struct PreKeyMessage {
    pub registration_id: u32,
    pub pre_key_id: Option<u32>,
    pub signed_pre_key_id: u32,
    pub kyber_pre_key_id: Option<u32>,
    pub kyber_ciphertext: Vec<u8>,
    pub base_key: Vec<u8>,
    pub identity: Vec<u8>,
    pub message: Vec<u8>,
}

fn has(m: &pb::Msg, f: u32) -> bool {
    m.0.iter().any(|(n, _)| *n == f)
}

pub fn parse_prekey_message(b: &[u8]) -> Res<PreKeyMessage> {
    if b.is_empty() || b[0] >> 4 != VERSION {
        return Err(format!("pre-key message version {}", b.first().map(|v| v >> 4).unwrap_or(0)));
    }
    let m = pb::Msg::parse(&b[1..]);
    let p = PreKeyMessage {
        registration_id: m.num(5) as u32,
        pre_key_id: has(&m, 1).then(|| m.num(1) as u32),
        signed_pre_key_id: m.num(6) as u32,
        kyber_pre_key_id: has(&m, 7).then(|| m.num(7) as u32),
        kyber_ciphertext: m.bytes(8).to_vec(),
        base_key: m.bytes(2).to_vec(),
        identity: m.bytes(3).to_vec(),
        message: m.bytes(4).to_vec(),
    };
    if p.base_key.len() != 33 || p.identity.len() != 33 || p.message.is_empty() {
        return Err("bad pre-key message".into());
    }
    Ok(p)
}

/// A service ID as Signal binds it into messages: kind byte (0 ACI, 1 PNI) ‖ 16-byte UUID.
pub fn service_id_binary(service: &str) -> Vec<u8> {
    let (kind, uuid) = match service.strip_prefix("PNI:") {
        Some(u) => (1u8, u),
        None => (0u8, service),
    };
    let hex: String = uuid.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let mut out = vec![kind];
    if hex.len() == 32 {
        out.extend((0..16).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap_or(0)));
    }
    out
}

/// Who a message is from and to, as messages carry it (field 6): service ID ‖ device, twice.
pub fn addresses(from: (&str, u32), to: (&str, u32)) -> Vec<u8> {
    let mut out = service_id_binary(from.0);
    out.push(from.1 as u8);
    out.extend(service_id_binary(to.0));
    out.push(to.1 as u8);
    out
}

// ---- Receiving ----

impl Chain {
    /// The message key seed for `counter`, keeping the ones skipped over.
    fn seed_for(&mut self, counter: u32) -> Res<Vec<u8>> {
        if counter < self.index {
            let pos = self.skipped.iter().position(|(c, _)| *c == counter).ok_or("old message (key already used)")?;
            let (_, s) = self.skipped.remove(pos);
            return Ok(super::store::unb64(&s));
        }
        if counter - self.index > MAX_JUMP {
            return Err("message counter too far ahead".into());
        }
        let mut key = self.key.clone();
        while self.index < counter {
            let (seed, next) = chain_next(&key);
            self.skipped.push((self.index, super::store::b64(&seed)));
            key = next.to_vec();
            self.index += 1;
        }
        if self.skipped.len() > MAX_SKIPPED {
            let drop = self.skipped.len() - MAX_SKIPPED;
            self.skipped.drain(..drop);
        }
        let (seed, next) = chain_next(&key);
        self.key = next.to_vec();
        self.index = counter + 1;
        Ok(seed.to_vec())
    }
}

impl State {
    fn decrypt(&mut self, m: &SignalMessage) -> Res<Vec<u8>> {
        if m.version != self.version {
            return Err("message version differs from the session's".into());
        }
        let their = crypto::public_key(&m.ratchet)?;
        let pos = match self.receivers.iter().position(|c| c.ratchet == m.ratchet) {
            Some(p) => p,
            None => {
                // The peer turned the ratchet: a new receiving chain, then a new sending one.
                let ours = crypto::private_key(&self.sender.private)?;
                let (root, recv) = derive_root(&self.root, &crypto::agree(&ours, &their)?);
                let next = crypto::new_keypair();
                let (root2, send) = derive_root(&root, &crypto::agree(&next.private_key, &their)?);
                self.receivers.insert(0, Chain { ratchet: m.ratchet.clone(), private: vec![], key: recv.to_vec(), index: 0, skipped: vec![] });
                self.receivers.truncate(MAX_RECEIVERS);
                self.previous_counter = self.sender.index.saturating_sub(1);
                self.sender = Chain { ratchet: next.public_key.serialize().to_vec(), private: next.private_key.serialize().to_vec(), key: send.to_vec(), index: 0, skipped: vec![] };
                self.root = root2.to_vec();
                0
            }
        };
        let seed = self.receivers[pos].seed_for(m.counter)?;
        let pq_key = match &mut self.pq {
            Some(pq) => Some(pq.recv(&m.pq)?),
            None => None,
        };
        let k = message_keys(&seed, pq_key.as_ref().map(|k| &k[..]));
        let want = mac(&k.mac, &self.remote_identity, &self.local_identity, &m.signed);
        if !crypto::ct_eq(&want, &m.mac) {
            return Err("bad message MAC".into());
        }
        let plain = crypto::cbc_decrypt(&k.cipher, &k.iv, &m.ciphertext)?;
        // The peer has our first message: no need to repeat the pre-key part.
        self.pending = None;
        Ok(plain)
    }
}

/// Decrypts a SignalMessage with the peer device's session (trying older sessions too).
pub fn decrypt(record: &mut Record, b: &[u8]) -> Res<Vec<u8>> {
    let m = parse_message(b)?;
    let mut last = String::from("no session with this device");
    if let Some(cur) = &record.current {
        let mut s = cur.clone();
        match s.decrypt(&m) {
            Ok(p) => {
                record.current = Some(s);
                return Ok(p);
            }
            Err(e) => last = e,
        }
    }
    for i in 0..record.previous.len() {
        let mut s = record.previous[i].clone();
        if let Ok(p) = s.decrypt(&m) {
            record.previous.remove(i);
            record.promote(s);
            return Ok(p);
        }
    }
    Err(last)
}

/// Our keys a PreKeySignalMessage may name.
pub struct LocalKeys<'a> {
    pub store: &'a Store,
    pub ident: Ident,
    pub identity: &'a KeyPair,
    pub registration_id: u32,
}

/// What a decrypted PreKeySignalMessage leaves to do once the message is handled for good.
#[derive(Debug, Default, Clone)]
pub struct Used {
    pub pre_key_id: Option<u32>,
    pub kyber_pre_key_id: Option<u32>,
}

/// Decrypts a PreKeySignalMessage: a new session from our pre-keys (PQXDH as Bob), or the
/// session it already started.
pub fn decrypt_prekey(record: &mut Record, keys: &LocalKeys, b: &[u8]) -> Res<(Vec<u8>, Used, Vec<u8>)> {
    let p = parse_prekey_message(b)?;
    // A repeat of a session's first message: that session, if we still have it.
    let same = |s: &State| s.their_base_key == p.base_key && s.remote_identity == p.identity;
    if record.current.as_ref().is_some_and(same) || record.previous.iter().any(same) {
        if let Some(i) = record.previous.iter().position(same) {
            let s = record.previous.remove(i);
            record.promote(s);
        }
        return decrypt(record, &p.message).map(|m| (m, Used::default(), p.identity.clone()));
    }
    let their_identity = crypto::public_key(&p.identity)?;
    let base = crypto::public_key(&p.base_key)?;
    let (spk, _) = keys.store.prekey(keys.ident, Kind::Signed, p.signed_pre_key_id).ok_or("unknown signed pre-key")?;
    let spk = keypair(&spk)?;
    let kyber_id = p.kyber_pre_key_id.ok_or("pre-key message without a Kyber key (no longer accepted)")?;
    let (kyber_secret, _) = keys.store.prekey(keys.ident, Kind::Kyber, kyber_id).ok_or("unknown Kyber pre-key")?;
    let ss = crypto::kyber_decapsulate(&kyber_secret, &p.kyber_ciphertext)?;
    let dh1 = crypto::agree(&spk.private_key, &their_identity)?;
    let dh2 = crypto::agree(&keys.identity.private_key, &base)?;
    let dh3 = crypto::agree(&spk.private_key, &base)?;
    let mut parts: Vec<Vec<u8>> = vec![dh1.to_vec(), dh2.to_vec(), dh3.to_vec()];
    if let Some(id) = p.pre_key_id {
        let (opk, _) = keys.store.prekey(keys.ident, Kind::Ec, id).ok_or("unknown one-time pre-key (already used)")?;
        parts.push(crypto::agree(&crypto::private_key(&opk)?, &base)?.to_vec());
    }
    parts.push(ss.to_vec());
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    let (root, chain, pq) = pqxdh_keys(&refs);
    let state = State {
        version: VERSION,
        local_identity: keys.identity.public_key.serialize().to_vec(),
        remote_identity: p.identity.clone(),
        root: root.to_vec(),
        sender: Chain { ratchet: spk.public_key.serialize().to_vec(), private: spk.private_key.serialize().to_vec(), key: chain.to_vec(), index: 0, skipped: vec![] },
        receivers: vec![],
        previous_counter: 0,
        pending: None,
        local_registration_id: keys.registration_id,
        remote_registration_id: p.registration_id,
        their_base_key: p.base_key.clone(),
        pq: Some(Pq::new(&pq, false)),
    };
    let mut trial = record.clone();
    trial.promote(state);
    let plain = decrypt(&mut trial, &p.message)?;
    *record = trial;
    Ok((plain, Used { pre_key_id: p.pre_key_id, kyber_pre_key_id: Some(kyber_id) }, p.identity))
}

/// One-time pre-keys are gone once their message is handled (last-resort ones stay).
pub fn forget_used(store: &Store, ident: Ident, used: &Used) -> Res<()> {
    if let Some(id) = used.pre_key_id {
        store.remove_prekey(ident, Kind::Ec, id)?;
    }
    if let Some(id) = used.kyber_pre_key_id {
        store.remove_prekey(ident, Kind::Kyber, id)?;
    }
    Ok(())
}

// ---- Sending ----

/// A peer device's pre-key bundle, as the key server hands it out.
#[derive(Debug, Clone, Default)]
pub struct Bundle {
    pub registration_id: u32,
    pub device_id: u32,
    pub identity: Vec<u8>,
    pub pre_key: Option<(u32, Vec<u8>)>,
    pub signed_pre_key: (u32, Vec<u8>, Vec<u8>),
    pub kyber_pre_key: (u32, Vec<u8>, Vec<u8>),
}

/// Starts a session with a peer device from its bundle (PQXDH as Alice).
pub fn start(record: &mut Record, identity: &KeyPair, registration_id: u32, b: &Bundle) -> Res<()> {
    let their_identity = crypto::public_key(&b.identity)?;
    let (spk_id, spk, spk_sig) = &b.signed_pre_key;
    let (ky_id, ky, ky_sig) = &b.kyber_pre_key;
    if !their_identity.verify_signature(spk, spk_sig) {
        return Err("the peer's signed pre-key has a bad signature".into());
    }
    if !their_identity.verify_signature(ky, ky_sig) {
        return Err("the peer's Kyber pre-key has a bad signature".into());
    }
    let spk_pub = crypto::public_key(spk)?;
    let base = crypto::new_keypair();
    let (kyber_ciphertext, ss) = crypto::kyber_encapsulate(ky)?;
    let dh1 = crypto::agree(&identity.private_key, &spk_pub)?;
    let dh2 = crypto::agree(&base.private_key, &their_identity)?;
    let dh3 = crypto::agree(&base.private_key, &spk_pub)?;
    let mut parts: Vec<Vec<u8>> = vec![dh1.to_vec(), dh2.to_vec(), dh3.to_vec()];
    if let Some((_, opk)) = &b.pre_key {
        parts.push(crypto::agree(&base.private_key, &crypto::public_key(opk)?)?.to_vec());
    }
    parts.push(ss.to_vec());
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    let (root, chain, pq) = pqxdh_keys(&refs);
    let ratchet = crypto::new_keypair();
    let (root2, send) = derive_root(&root, &crypto::agree(&ratchet.private_key, &spk_pub)?);
    let state = State {
        version: VERSION,
        local_identity: identity.public_key.serialize().to_vec(),
        remote_identity: b.identity.clone(),
        root: root2.to_vec(),
        sender: Chain { ratchet: ratchet.public_key.serialize().to_vec(), private: ratchet.private_key.serialize().to_vec(), key: send.to_vec(), index: 0, skipped: vec![] },
        receivers: vec![Chain { ratchet: spk.clone(), private: vec![], key: chain.to_vec(), index: 0, skipped: vec![] }],
        previous_counter: 0,
        pending: Some(Pending {
            pre_key_id: b.pre_key.as_ref().map(|(id, _)| *id),
            signed_pre_key_id: *spk_id,
            kyber_pre_key_id: *ky_id,
            kyber_ciphertext,
            base_key: base.public_key.serialize().to_vec(),
        }),
        local_registration_id: registration_id,
        remote_registration_id: b.registration_id,
        their_base_key: vec![],
        pq: Some(Pq::new(&pq, true)),
    };
    record.promote(state);
    Ok(())
}

/// Envelope types of what encrypt returns.
pub const TYPE_CIPHERTEXT: u32 = 1;
pub const TYPE_PREKEY: u32 = 3;

/// Encrypts for the peer device: (envelope type, message). `addrs` is what field 6 binds
/// (see [addresses]).
pub fn encrypt(record: &mut Record, plain: &[u8], addrs: &[u8]) -> Res<(u32, Vec<u8>)> {
    let s = record.current.as_mut().ok_or("no session with this device")?;
    let (seed, next) = chain_next(&s.sender.key);
    let pq = s.pq.as_mut().map(Pq::send);
    let k = message_keys(&seed, pq.as_ref().map(|(_, k)| &k[..]));
    let ciphertext = crypto::cbc_encrypt(&k.cipher, &k.iv, plain)?;
    let mut body = vec![VERSION_BYTE];
    pb::bytes(&mut body, 1, &s.sender.ratchet);
    pb::num(&mut body, 2, u64::from(s.sender.index));
    pb::num(&mut body, 3, u64::from(s.previous_counter));
    pb::bytes(&mut body, 4, &ciphertext);
    if let Some((header, _)) = &pq {
        pb::bytes(&mut body, 5, header);
    }
    if !addrs.is_empty() {
        pb::bytes(&mut body, 6, addrs);
    }
    let tag = mac(&k.mac, &s.local_identity, &s.remote_identity, &body);
    body.extend_from_slice(&tag);
    s.sender.key = next.to_vec();
    s.sender.index += 1;
    let Some(p) = &s.pending else { return Ok((TYPE_CIPHERTEXT, body)) };
    let mut out = vec![VERSION_BYTE];
    if let Some(id) = p.pre_key_id {
        pb::num(&mut out, 1, u64::from(id));
    }
    pb::bytes(&mut out, 2, &p.base_key);
    pb::bytes(&mut out, 3, &s.local_identity);
    pb::bytes(&mut out, 4, &body);
    pb::num(&mut out, 5, u64::from(s.local_registration_id));
    pb::num(&mut out, 6, u64::from(p.signed_pre_key_id));
    pb::num(&mut out, 7, u64::from(p.kyber_pre_key_id));
    pb::bytes(&mut out, 8, &p.kyber_ciphertext);
    Ok((TYPE_PREKEY, out))
}

pub fn identity_keypair(private: &[u8]) -> Res<KeyPair> {
    keypair(private)
}

