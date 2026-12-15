//! Labyrinth, Meta's encrypted message storage for Messenger (stage 3 of `backup`): with the
//! backup's recovery code, this device joins the backup and reads its mailbox.
//!
//! - **The virtual device**: HKDF over the recovery code gives the ID of the backup's "virtual
//!   device" and the key of its blobs (`BackupRecoveryCode_v…`). Its info (asked by ID) holds the
//!   backup's secrets, each encrypted with that key: the base epoch, the mailbox root key, the
//!   OCMF client state, the epoch storage key.
//! - **Epochs**: each epoch has a decimal "anonymous ID" and a 32-byte root key. Forward edges
//!   give the next epoch's entropy, sealed to the storage key (X25519, AES-GCM, the chain's PSK
//!   mixed in); backward edges give the previous epoch's root, encrypted under a key of the newer
//!   epoch. Answers of the mailbox may bring more edges.
//! - **This device**: fresh device, storage and auth keys, signed with XEdDSA, and the OCMF state
//!   rotated by a random factor (its inverse sent to the server) — `EBAddDeviceMutation`.
//! - **Messages**: older ones are encrypted per epoch and thread (HKDF of the epoch root, AES-GCM
//!   with an HChaCha20-derived key); newer ones ("Minos") use per-message-key (MEK) envelopes,
//!   opened with the epoch's mailbox key pair (X25519 + ML-KEM-768, HPKE-style), then AES-GCM or
//!   the key-committing DNDK construction. Plaintexts are `BackupMessage` protobufs whose payload
//!   is a Messenger `MessageApplication`, decoded as for live encrypted messages.
//!
//! Written from the behaviour of the protocol (Meta's client as reimplemented by mautrix-meta,
//! read for behaviour only); the tests use fixtures made by the test-only "seal" halves below.

use std::collections::BTreeMap;

use base64::Engine as _;
use curve25519_dalek::montgomery::MontgomeryPoint;
use curve25519_dalek::scalar::Scalar;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use zeroize::Zeroizing;

use super::pb::each;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, PartialEq)]
pub struct LabyrinthError(pub String);

impl std::fmt::Display for LabyrinthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

type Res<T> = Result<T, LabyrinthError>;

fn bad<T>(what: impl Into<String>) -> Res<T> {
    Err(LabyrinthError(what.into()))
}

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Standard base64, with or without padding (Go's `[]byte` JSON encoding).
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    B64.decode(s).ok().or_else(|| base64::engine::general_purpose::STANDARD_NO_PAD.decode(s.trim_end_matches('=')).ok())
}

/// Serde helpers for byte fields sent as base64 strings (absent or null = empty).
mod bytes_b64 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        use base64::Engine as _;
        s.serialize_str(&super::B64.encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s: Option<String> = Option::deserialize(d)?;
        match s {
            None => Ok(Vec::new()),
            Some(s) => super::b64_decode(&s).ok_or_else(|| serde::de::Error::custom("bad base64")),
        }
    }
}

/// Serde helper for int64 fields sent as decimal strings (or numbers).
mod int_str {
    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        let v: Option<serde_json::Value> = Option::deserialize(d)?;
        Ok(match v {
            Some(serde_json::Value::String(s)) => s.parse().map_err(serde::de::Error::custom)?,
            Some(serde_json::Value::Number(n)) => n.as_i64().unwrap_or_default(),
            _ => 0,
        })
    }
}

/// Serde helper for fields the server may send as an explicit `null` (read as the default).
fn null_default<'de, D: serde::Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

// ---- Primitives ----

fn hkdf256(ikm: &[u8], salt: Option<&[u8]>, info: &[u8], len: usize) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(vec![0u8; len]);
    hkdf::Hkdf::<Sha256>::new(salt, ikm).expand(info, &mut out).expect("hkdf length");
    out
}

fn quarter(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(16);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(12);
    s[a] = s[a].wrapping_add(s[b]);
    s[d] = (s[d] ^ s[a]).rotate_left(8);
    s[c] = s[c].wrapping_add(s[d]);
    s[b] = (s[b] ^ s[c]).rotate_left(7);
}

/// HChaCha20 (draft-irtf-cfrg-xchacha section 2.2): a 32-byte subkey from a key and 16 bytes.
pub fn hchacha20(key: &[u8; 32], input: &[u8; 16]) -> Zeroizing<[u8; 32]> {
    let mut s = [0u32; 16];
    s[..4].copy_from_slice(&[0x61707865, 0x3320646e, 0x79622d32, 0x6b206574]);
    for i in 0..8 {
        s[4 + i] = u32::from_le_bytes(key[4 * i..4 * i + 4].try_into().unwrap());
    }
    for i in 0..4 {
        s[12 + i] = u32::from_le_bytes(input[4 * i..4 * i + 4].try_into().unwrap());
    }
    for _ in 0..10 {
        quarter(&mut s, 0, 4, 8, 12);
        quarter(&mut s, 1, 5, 9, 13);
        quarter(&mut s, 2, 6, 10, 14);
        quarter(&mut s, 3, 7, 11, 15);
        quarter(&mut s, 0, 5, 10, 15);
        quarter(&mut s, 1, 6, 11, 12);
        quarter(&mut s, 2, 7, 8, 13);
        quarter(&mut s, 3, 4, 9, 14);
    }
    let mut out = Zeroizing::new([0u8; 32]);
    for (i, w) in s[..4].iter().chain(s[12..].iter()).enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    s.iter_mut().for_each(|w| *w = 0);
    out
}

/// AES-GCM (128 or 256 by key length), 12-byte nonce, tag at the end.
fn gcm_open(key: &[u8], nonce: &[u8], ct: &[u8], aad: &[u8]) -> Option<Vec<u8>> {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    let nonce: [u8; 12] = nonce.try_into().ok()?;
    let payload = Payload { msg: ct, aad };
    match key.len() {
        16 => aes_gcm::Aes128Gcm::new_from_slice(key).ok()?.decrypt((&nonce).into(), payload).ok(),
        32 => aes_gcm::Aes256Gcm::new_from_slice(key).ok()?.decrypt((&nonce).into(), payload).ok(),
        _ => None,
    }
}

#[cfg(test)]
fn gcm_seal(key: &[u8], nonce: &[u8; 12], pt: &[u8], aad: &[u8]) -> Vec<u8> {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    let payload = Payload { msg: pt, aad };
    match key.len() {
        16 => aes_gcm::Aes128Gcm::new_from_slice(key).unwrap().encrypt(nonce.into(), payload).unwrap(),
        _ => aes_gcm::Aes256Gcm::new_from_slice(key).unwrap().encrypt(nonce.into(), payload).unwrap(),
    }
}

/// The blob cipher (`decryptData`): `salt (16) || nonce (12) || AES-256-GCM`, the AES key being
/// HChaCha20(key, salt); the plaintext starts with its length (4 bytes, big-endian).
pub fn decrypt_data(key: &[u8], ct: &[u8], aad: &[u8]) -> Res<Zeroizing<Vec<u8>>> {
    let Ok(key) = <&[u8; 32]>::try_from(key) else { return bad("blob key length") };
    if ct.len() < 44 {
        return bad("blob too short");
    }
    let sub = hchacha20(key, ct[..16].try_into().unwrap());
    let Some(pt) = gcm_open(&sub[..], &ct[16..28], &ct[28..], aad) else { return bad("blob doesn't open") };
    let pt = Zeroizing::new(pt);
    if pt.len() < 4 {
        return bad("blob without length");
    }
    let n = u32::from_be_bytes(pt[..4].try_into().unwrap()) as usize;
    if n > pt.len() - 4 {
        return bad("blob length");
    }
    Ok(Zeroizing::new(pt[4..4 + n].to_vec()))
}

#[cfg(test)]
pub fn encrypt_data(key: &[u8; 32], pt: &[u8], aad: &[u8], salt: [u8; 16], nonce: [u8; 12]) -> Vec<u8> {
    let sub = hchacha20(key, &salt);
    let mut framed = (pt.len() as u32).to_be_bytes().to_vec();
    framed.extend_from_slice(pt);
    let mut out = salt.to_vec();
    out.extend_from_slice(&nonce);
    out.extend(gcm_seal(&sub[..], &nonce, &framed, aad));
    out
}

/// X25519 (clamped scalar); None for a low-order result (all zeros), as Go's `ECDH` refuses.
fn x25519(private: &[u8; 32], public: &[u8]) -> Option<[u8; 32]> {
    let public: [u8; 32] = public.try_into().ok()?;
    let shared = MontgomeryPoint(public).mul_clamped(*private).to_bytes();
    (shared != [0u8; 32]).then_some(shared)
}

fn x25519_public(private: &[u8; 32]) -> [u8; 32] {
    MontgomeryPoint::mul_base_clamped(*private).to_bytes()
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// An XEdDSA signature (libsignal's) by an X25519 key.
fn xeddsa_verify(public: &[u8; 32], message: &[u8], signature: &[u8]) -> bool {
    wacore::libsignal::protocol::PublicKey::from_djb_public_key_bytes(public).is_ok_and(|k| k.verify_signature(message, signature))
}

fn xeddsa_sign(private: &[u8; 32], message: &[u8]) -> Res<[u8; 64]> {
    let key = wacore::libsignal::protocol::PrivateKey::deserialize(private).map_err(|_| LabyrinthError("signing key".into()))?;
    key.calculate_signature(message, &mut rand::rng()).map_err(|_| LabyrinthError("signature".into()))
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("system RNG");
    b
}

// ---- The virtual device ----

/// Valid epoch anonymous IDs are 1 to 11 ASCII digits.
fn valid_anon(id: &[u8]) -> bool {
    !id.is_empty() && id.len() <= 11 && id.iter().all(u8::is_ascii_digit)
}

/// The virtual device's ID and blob key, from the 40-character recovery code and the backup's
/// owner (the delegator ID, or the account's fbid).
pub fn derive_virtual_device(code: &[u8], owner: &str) -> Res<(Vec<u8>, Zeroizing<[u8; 32]>)> {
    if code.len() != 40 || !(code[0] == b'1' || code[0] == b'2') || owner.is_empty() {
        return bad("recovery code");
    }
    let (secret_len, id_len) = if code[0] == b'1' { (35, 8) } else { (34, 16) };
    let info = format!("BackupRecoveryCode_v{}_{}_{owner}", code[0] as char, code[1] as char);
    let out = hkdf256(&code[2..2 + secret_len], None, info.as_bytes(), id_len + 32);
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&out[id_len..]);
    Ok((out[..id_len].to_vec(), key))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EncryptedSecrets {
    #[serde(with = "bytes_b64")]
    pub encrypted_epoch_anon_id: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub encrypted_epoch_root_key: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub encrypted_epoch_storage_private_key: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub encrypted_mailbox_root_key_blob: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub encrypted_ocmf_client_state: Vec<u8>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EpochData {
    #[serde(with = "bytes_b64")]
    pub epoch_anon_id: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub epoch_root_key: Vec<u8>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SyncEpoch {
    pub epoch_id: String,
    /// Plain decimal text here.
    pub epoch_anon_id: String,
    #[serde(with = "bytes_b64")]
    pub epoch_auth_public_key: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub encrypted_epoch_key: Vec<u8>,
    pub next_epoch_id: Option<String>,
    pub prev_epoch_id: Option<String>,
    pub epoch_data_v2: Option<EpochData>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct VirtualDeviceInfo {
    pub encrypted_secret_values: Option<EncryptedSecrets>,
    pub epoch_id: String,
    #[serde(with = "bytes_b64")]
    pub epoch_storage_public_key: Vec<u8>,
    pub last_epoch_id: String,
    pub sync_epochs: Vec<SyncEpoch>,
}

pub struct VirtualDevice {
    pub id: Vec<u8>,
    pub blob_key: Zeroizing<[u8; 32]>,
    pub info: VirtualDeviceInfo,
}

/// Reads `fetch_virtual_device_info_for_device_addition_v2` (`{ok, error {code}, data}`).
pub fn parse_virtual_device(v: &Value) -> Res<VirtualDeviceInfo> {
    if v["ok"].as_bool() != Some(true) || v["data"].is_null() {
        let code = v["error"]["code"].as_str().unwrap_or("no data");
        return bad(format!("backup device query failed: {code}"));
    }
    serde_json::from_value(v["data"].clone()).map_err(|e| LabyrinthError(format!("backup device info: {e}")))
}

impl VirtualDevice {
    /// A secret of the device: tried with the AAD `virtual_device:<name>`, then
    /// `secret_values_metadata`; the plaintext is base64 text.
    pub fn secret(&self, ct: &[u8], name: &str) -> Res<Zeroizing<Vec<u8>>> {
        for aad in [format!("virtual_device:{name}"), "secret_values_metadata".to_string()] {
            if let Ok(v) = decrypt_data(&self.blob_key[..], ct, aad.as_bytes())
                && let Some(d) = std::str::from_utf8(&v).ok().and_then(b64_decode)
            {
                return Ok(Zeroizing::new(d));
            }
        }
        bad(format!("backup secret {name} doesn't open"))
    }
}

// ---- Epochs ----

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Epoch {
    pub id: String,
    /// Decimal text.
    pub anon_id: String,
    #[serde(with = "bytes_b64")]
    pub root_key: Vec<u8>,
}

impl Epoch {
    fn valid(&self) -> bool {
        self.root_key.len() == 32 && valid_anon(self.anon_id.as_bytes())
    }

    /// A key of this epoch: HKDF(root, info `<name>_<base64 of the anonymous ID>`).
    fn key(&self, name: &str, len: usize) -> Res<Zeroizing<Vec<u8>>> {
        if !self.valid() {
            return bad("epoch");
        }
        Ok(hkdf256(&self.root_key, None, format!("{name}_{}", B64.encode(self.anon_id.as_bytes())).as_bytes(), len))
    }
}

fn fingerprint(key: &[u8], name: &str) -> String {
    B64.encode(&hkdf256(key, None, format!("meb/debug/fingerprint/{name}").as_bytes(), 18)[..])
}

/// The public-key envelope of forward edges: `1 || ephemeral (32) || AES-256-GCM` (zero nonce),
/// the key from both DH results with the PSK as HKDF salt.
fn decrypt_public(public: &[u8], private: &[u8; 32], sender: &[u8], psk: &[u8], aad: &[u8], ct: &[u8]) -> Res<Zeroizing<Vec<u8>>> {
    if ct.len() < 49 || ct[0] != 1 || public.len() != 32 || psk.len() > 32 {
        return bad("epoch envelope");
    }
    let eph = &ct[1..33];
    let (Some(a), Some(b)) = (x25519(private, sender), x25519(private, eph)) else { return bad("epoch envelope keys") };
    let mut secret = Zeroizing::new(a.to_vec());
    secret.extend_from_slice(&b);
    let mut inner = vec![1u8];
    inner.extend_from_slice(sender);
    inner.extend_from_slice(public);
    inner.extend_from_slice(eph);
    inner.extend_from_slice(aad);
    let key = hkdf256(&secret, Some(psk), &inner, 32);
    gcm_open(&key, &[0u8; 12], &ct[33..], &inner).map(Zeroizing::new).ok_or_else(|| LabyrinthError("epoch envelope doesn't open".into()))
}

#[cfg(test)]
fn encrypt_public(recipient_pub: &[u8; 32], sender_priv: &[u8; 32], eph_priv: &[u8; 32], psk: &[u8], aad: &[u8], pt: &[u8]) -> Vec<u8> {
    let sender = x25519_public(sender_priv);
    let eph = x25519_public(eph_priv);
    let mut secret = x25519(sender_priv, recipient_pub).unwrap().to_vec();
    secret.extend_from_slice(&x25519(eph_priv, recipient_pub).unwrap());
    let mut inner = vec![1u8];
    inner.extend_from_slice(&sender);
    inner.extend_from_slice(recipient_pub);
    inner.extend_from_slice(&eph);
    inner.extend_from_slice(aad);
    let key = hkdf256(&secret, Some(psk), &inner, 32);
    let mut out = vec![1u8];
    out.extend_from_slice(&eph);
    out.extend(gcm_seal(&key, &[0u8; 12], pt, &inner));
    out
}

/// The next epoch from a forward edge: the chain key of the current epoch (its second half is
/// the PSK), the entropy sealed to the storage key, then the new root.
#[allow(clippy::too_many_arguments)]
fn next_epoch(current: &Epoch, id: &str, anon: &str, auth_pk: &[u8], encrypted: &[u8], storage_pub: &[u8], storage_priv: &[u8; 32], psk_fingerprint: Option<&str>) -> Res<Epoch> {
    if !valid_anon(anon.as_bytes()) || current.root_key.len() != 32 {
        return bad("forward epoch");
    }
    let chain = hkdf256(&current.root_key, None, format!("epoch_chaining_{}_{}", current.anon_id, current.id).as_bytes(), 64);
    if let Some(fp) = psk_fingerprint
        && fingerprint(&chain[32..], "MEBCryptoPreSharedKey") != fp
    {
        return bad("epoch PSK fingerprint");
    }
    let entropy = decrypt_public(storage_pub, storage_priv, auth_pk, &chain[32..], format!("epoch__{anon}").as_bytes(), encrypted)?;
    let root = hkdf256(&entropy, Some(&chain[..32]), b"epoch_root_key", 32);
    Ok(Epoch { id: id.to_string(), anon_id: anon.to_string(), root_key: root.to_vec() })
}

/// A value of `epoch_data_v2` / a backward edge: blob cipher, AAD `epoch_data_metadata`, base64.
fn epoch_value(key: &[u8], ct: &[u8]) -> Res<Zeroizing<Vec<u8>>> {
    let v = decrypt_data(key, ct, b"epoch_data_metadata")?;
    std::str::from_utf8(&v).ok().and_then(b64_decode).map(Zeroizing::new).ok_or_else(|| LabyrinthError("epoch value".into()))
}

/// All the epochs the virtual device opens: its base epoch, forward to the last one, and
/// backward as far as the server's `epoch_data_v2` go.
pub fn derive_epochs(dev: &VirtualDevice) -> Res<BTreeMap<String, Epoch>> {
    let info = &dev.info;
    let Some(secrets) = &info.encrypted_secret_values else { return bad("backup epoch metadata") };
    if info.epoch_id.is_empty() || info.last_epoch_id.is_empty() {
        return bad("backup epoch metadata");
    }
    let anon = dev.secret(&secrets.encrypted_epoch_anon_id, "epoch_anon_id")?;
    let root = dev.secret(&secrets.encrypted_epoch_root_key, "epoch_root_key")?;
    let base = Epoch { id: info.epoch_id.clone(), anon_id: String::from_utf8_lossy(&anon).into_owned(), root_key: root.to_vec() };
    if !base.valid() {
        return bad("backup base epoch");
    }
    let server: BTreeMap<&str, &SyncEpoch> = info.sync_epochs.iter().map(|e| (e.epoch_id.as_str(), e)).collect();
    let mut epochs = BTreeMap::from([(base.id.clone(), base.clone())]);
    if base.id != info.last_epoch_id {
        let private = dev.secret(&secrets.encrypted_epoch_storage_private_key, "epoch_storage_private_key")?;
        let Ok(private) = <[u8; 32]>::try_from(&private[..]) else { return bad("epoch storage key") };
        let private = Zeroizing::new(private);
        let mut current = base.clone();
        while current.id != info.last_epoch_id {
            let Some(next_id) = server.get(current.id.as_str()).and_then(|s| s.next_epoch_id.as_deref()).filter(|n| !n.is_empty()) else {
                return bad("missing forward epoch edge");
            };
            if epochs.contains_key(next_id) {
                return bad("cycle in the epoch chain");
            }
            let Some(next) = server.get(next_id) else { return bad("missing forward epoch") };
            current = next_epoch(&current, &next.epoch_id, &next.epoch_anon_id, &next.epoch_auth_public_key, &next.encrypted_epoch_key, &info.epoch_storage_public_key, &private, None)?;
            epochs.insert(current.id.clone(), current.clone());
        }
    }
    let mut current = base;
    loop {
        let Some(s) = server.get(current.id.as_str()) else { break };
        let Some(prev_id) = s.prev_epoch_id.as_deref().filter(|p| !p.is_empty()) else { break };
        if epochs.contains_key(prev_id) {
            return bad("cycle in the epoch chain");
        }
        let (Some(prev), Some(data)) = (server.get(prev_id), s.epoch_data_v2.as_ref()) else { return bad("missing backward epoch edge") };
        let key = current.key("epoch_data_storage", 32)?;
        let anon = epoch_value(&key, &data.epoch_anon_id)?;
        let root = epoch_value(&key, &data.epoch_root_key)?;
        current = Epoch { id: prev.epoch_id.clone(), anon_id: String::from_utf8_lossy(&anon).into_owned(), root_key: root.to_vec() };
        if !current.valid() {
            return bad("recovered epoch");
        }
        epochs.insert(current.id.clone(), current.clone());
    }
    Ok(epochs)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EpochRef {
    pub epoch_id: String,
    /// Base64 of the decimal text, in edges.
    pub epoch_anon_id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ForwardEdge {
    #[serde(with = "bytes_b64")]
    pub auth_public_key: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub encrypted_entropy: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub epoch_storage_public_key: Vec<u8>,
    pub psk_fingerprint: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EpochEdge {
    pub from_epoch: EpochRef,
    pub to_epoch: EpochRef,
    #[serde(with = "bytes_b64")]
    pub backward_edge: Vec<u8>,
    pub forward_edge: Option<ForwardEdge>,
    pub from_epoch_fingerprint: String,
    pub to_epoch_fingerprint: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EpochDerivationSet {
    pub epoch_edges: Vec<EpochEdge>,
}

// ---- This device ----

/// This device's membership in the backup, kept between restores (its keys are secrets: the
/// store keeps it next to the encrypted chats' keys).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HistoryDevice {
    /// Given by `EBAddDeviceMutation`; empty while the enrollment isn't confirmed.
    pub id: String,
    pub backup_id: String,
    #[serde(with = "bytes_b64")]
    pub storage_public_key: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub storage_private_key: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub mailbox_root_key: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub ocmf_client_state: Vec<u8>,
    pub epochs: BTreeMap<String, Epoch>,
}

impl HistoryDevice {
    /// Adds the epochs a mailbox answer brings (each edge checked by its fingerprints).
    pub fn apply_epochs(&mut self, set: &EpochDerivationSet) -> Res<()> {
        for edge in &set.epoch_edges {
            let Some(source) = self.epochs.get(&edge.from_epoch.epoch_id).cloned() else { return bad("epoch edge source") };
            if B64.encode(source.anon_id.as_bytes()) != edge.from_epoch.epoch_anon_id || fingerprint(&source.root_key, "MEBEpochRootKey") != edge.from_epoch_fingerprint {
                return bad("epoch edge source mismatch");
            }
            let anon = b64_decode(&edge.to_epoch.epoch_anon_id).filter(|a| valid_anon(a)).map(|a| String::from_utf8_lossy(&a).into_owned());
            let (Some(anon), false) = (anon, edge.to_epoch.epoch_id.is_empty()) else { return bad("epoch edge destination") };
            let from: u64 = source.anon_id.parse().map_err(|_| LabyrinthError("epoch number".into()))?;
            let to: u64 = anon.parse().map_err(|_| LabyrinthError("epoch number".into()))?;
            let target = if let Some(f) = &edge.forward_edge {
                if to != from + 1 || f.epoch_storage_public_key != self.storage_public_key || f.psk_fingerprint.is_empty() {
                    return bad("forward epoch edge mismatch");
                }
                let Ok(private) = <[u8; 32]>::try_from(&self.storage_private_key[..]) else { return bad("storage key") };
                let private = Zeroizing::new(private);
                next_epoch(&source, &edge.to_epoch.epoch_id, &anon, &f.auth_public_key, &f.encrypted_entropy, &self.storage_public_key, &private, Some(&f.psk_fingerprint))?
            } else {
                if from != to + 1 || edge.backward_edge.is_empty() {
                    return bad("backward epoch edge mismatch");
                }
                let key = source.key("epoch_data_storage", 32)?;
                Epoch { id: edge.to_epoch.epoch_id.clone(), anon_id: anon, root_key: epoch_value(&key, &edge.backward_edge)?.to_vec() }
            };
            if target.root_key.len() != 32 || fingerprint(&target.root_key, "MEBEpochRootKey") != edge.to_epoch_fingerprint {
                return bad("epoch edge destination fingerprint");
            }
            self.epochs.insert(target.id.clone(), target);
        }
        Ok(())
    }
}

/// An enrollment ready to send: the device to keep and `device_info` for `EBAddDeviceMutation`.
pub struct Enrollment {
    pub device: HistoryDevice,
    pub info: Value,
}

/// The OCMF client state times a random non-zero factor; the factor's inverse is the rotation
/// token the server applies on its side.
fn evolve_ocmf(state: &[u8]) -> Res<(Vec<u8>, Vec<u8>)> {
    let Ok(bytes) = <[u8; 32]>::try_from(state) else { return bad("OCMF state") };
    let Some(current) = Option::<Scalar>::from(Scalar::from_canonical_bytes(bytes)).filter(|s| *s != Scalar::ZERO) else { return bad("OCMF state") };
    let mut factor = Scalar::ZERO;
    while factor == Scalar::ZERO {
        factor = Scalar::from_bytes_mod_order_wide(&random::<64>());
    }
    Ok(((current * factor).to_bytes().to_vec(), factor.invert().to_bytes().to_vec()))
}

/// `0xFF 0x03 || XEdDSA(device key, domain || data)`.
fn sign_device_key(device_priv: &[u8; 32], domain: u8, data: &[u8]) -> Res<Vec<u8>> {
    let mut msg = vec![domain];
    msg.extend_from_slice(data);
    let mut out = vec![0xff, 0x03];
    out.extend_from_slice(&xeddsa_sign(device_priv, &msg)?);
    Ok(out)
}

/// A fresh X25519 key pair (private, public).
fn keypair() -> (Zeroizing<[u8; 32]>, [u8; 32]) {
    let private = Zeroizing::new(random::<32>());
    let public = x25519_public(&private);
    (private, public)
}

/// Prepares this device's enrollment in the backup, from the latest epoch. `armadillo` is the
/// encrypted chats' identity key (private, public); `registration_id` the page's session ID.
pub fn prepare_enrollment(dev: &VirtualDevice, backup_id: &str, registration_id: &str, armadillo: (&[u8; 32], &[u8; 32]), epochs: BTreeMap<String, Epoch>) -> Res<Enrollment> {
    let Some(secrets) = &dev.info.encrypted_secret_values else { return bad("backup secrets") };
    if backup_id.is_empty() || registration_id.is_empty() {
        return bad("backup or device identity");
    }
    let Some(epoch) = epochs.get(&dev.info.last_epoch_id).filter(|e| e.valid()).cloned() else { return bad("latest epoch") };
    let mailbox_root_key = dev.secret(&secrets.encrypted_mailbox_root_key_blob, "mailbox_root_key")?;
    let ocmf = dev.secret(&secrets.encrypted_ocmf_client_state, "ocmf_client_state")?;
    let (ocmf_client_state, token) = evolve_ocmf(&ocmf)?;
    let (device_priv, device_pub) = keypair();
    let (storage_priv, storage_pub) = keypair();
    let (_auth_priv, auth_pub) = keypair();
    let mut device_public_key = vec![0xff, 0x01];
    device_public_key.extend_from_slice(&device_pub);
    let devices_key = epoch.key("epoch_devices", 32)?;
    let mut mac = HmacSha256::new_from_slice(&devices_key).expect("hmac key");
    mac.update(&device_public_key);
    let device_hmac = mac.finalize().into_bytes().to_vec();
    let root_fingerprint = hkdf256(&epoch.root_key, None, b"meb/debug/fingerprint/MEBEpochRootKey", 18);
    let labyrinth_sig = xeddsa_sign(armadillo.0, &device_public_key)?;
    let b = |v: &[u8]| B64.encode(v);
    let info = json!({
        "backup_id": backup_id,
        "base_epoch_id": epoch.id,
        "device_epoch_hmac": b(&device_hmac),
        "device_public_key": b(&device_public_key),
        "device_registration_id": registration_id,
        "epoch_storage_pubkey": b(&storage_pub),
        "epoch_storage_pubkey_sig": b(&sign_device_key(&device_priv, b'0', &storage_pub)?),
        "epoch_auth_pubkey": b(&auth_pub),
        "epoch_auth_pubkey_sig": b(&sign_device_key(&device_priv, b'1', &auth_pub)?),
        "epoch_root_key_fingerprint": b(&root_fingerprint),
        "ocmf_rotation_token": b(&token),
        "virtual_device_id": b(&dev.id),
        "armadillo_public_key": b(armadillo.1),
        "armadillo_key_signature": b(&sign_device_key(&device_priv, b'3', armadillo.1)?),
        "labyrinth_key_signature": b(&labyrinth_sig),
        "occam_only_eligible": true,
        "trace_id": crate::instagram::uuid4(),
    });
    let device = HistoryDevice {
        id: String::new(),
        backup_id: backup_id.to_string(),
        storage_public_key: storage_pub.to_vec(),
        storage_private_key: storage_priv.to_vec(),
        mailbox_root_key: mailbox_root_key.to_vec(),
        ocmf_client_state,
        epochs,
    };
    Ok(Enrollment { device, info })
}

// ---- The mailbox ----

/// The `restore_payload_strings` entry of `EBMessageRangeQueryForThreadsQuery` for one thread:
/// `count` messages before (or after) `timestamp_ms`.
pub fn restore_payload(dev: &HistoryDevice, thread_id: &str, before: bool, timestamp_ms: i64, count: u32) -> Res<String> {
    if dev.id.is_empty() || dev.backup_id.is_empty() || dev.mailbox_root_key.is_empty() || dev.ocmf_client_state.is_empty() {
        return bad("history device not enrolled");
    }
    let thread_key: i64 = thread_id.parse().map_err(|_| LabyrinthError("thread ID".into()))?;
    if thread_key <= 0 || !(0..1 << 48).contains(&timestamp_ms) || count == 0 {
        return bad("mailbox range");
    }
    let epochs: Vec<&String> = dev.epochs.keys().collect();
    Ok(json!({
        "restore_context": { "act_thread_id": thread_id, "site": "www", "source": -1, "tam_thread_subtype": 0 },
        "success": {
            "device_context": {
                "device_id": dev.id,
                "locally_available_epochs": epochs,
                "raw_tokens": { "mailbox_root_key": B64.encode(&dev.mailbox_root_key), "ocmf_client_state_blob": B64.encode(&dev.ocmf_client_state) },
            },
            "direction": if before { 1 } else { 2 },
            "query_num_messages": count,
            "reference_timestamp": timestamp_ms.to_string(),
            "server_thread_key": thread_key,
            "source": -1,
        },
    })
    .to_string())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RangeInfo {
    pub has_more_before: Option<bool>,
    pub has_more_after: Option<bool>,
    #[serde(deserialize_with = "int_str::deserialize")]
    pub next_message_timestamp_ms_before: i64,
    #[serde(deserialize_with = "int_str::deserialize")]
    pub next_message_timestamp_ms_after: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ArchiveProtobuf {
    #[serde(with = "bytes_b64")]
    pub encrypted_protobuf_stanza: Vec<u8>,
    pub encryption_version: Option<String>,
    pub epoch_id: String,
    pub epoch_anon_id: String,
    #[serde(deserialize_with = "int_str::deserialize")]
    pub protobuf_timestamp_ms: i64,
    #[serde(with = "bytes_b64")]
    pub sk_ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MinosProtobuf {
    pub actor_token: String,
    #[serde(with = "bytes_b64")]
    pub encrypted_protobuf: Vec<u8>,
    pub mek_fbid: String,
    #[serde(with = "bytes_b64")]
    pub mek_id: Vec<u8>,
    #[serde(deserialize_with = "int_str::deserialize")]
    pub protobuf_timestamp: i64,
    #[serde(with = "bytes_b64")]
    pub transport_sender_signing_pk: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub transport_sender_message_signature: Vec<u8>,
    pub message_encryption_version: i64,
    pub message_metadata_version: i64,
    pub server_origin_content_type: Value,
    pub supplemental_key: String,
    pub supplemental_otid: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Unencrypted {
    #[serde(with = "bytes_b64")]
    pub unencrypted_protobuf: Vec<u8>,
    #[serde(deserialize_with = "int_str::deserialize")]
    pub protobuf_timestamp_ms: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Stanzas {
    pub top_level_protobuf: Option<ArchiveProtobuf>,
    #[serde(deserialize_with = "null_default")]
    pub supplemental_protobufs: Vec<ArchiveProtobuf>,
    pub top_level_protobuf_unencrypted: Option<Unencrypted>,
    pub top_level_protobuf_v2: Option<MinosProtobuf>,
    #[serde(deserialize_with = "null_default")]
    pub supplemental_protobufs_v2: Vec<MinosProtobuf>,
    #[serde(deserialize_with = "null_default")]
    pub message_tags: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Attachment {
    pub attachment_cdn_url: String,
    pub attachment_object_id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ArchiveMessage {
    pub otid: String,
    #[serde(deserialize_with = "null_default")]
    pub attachment_data: Vec<Attachment>,
    pub echo_document: Option<Value>,
    pub protobuf_stanzas: Option<Stanzas>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MekInfo {
    #[serde(with = "bytes_b64")]
    pub mek_id: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub roster_hash: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub encrypted_mek: Vec<u8>,
    pub mek_encryption_version: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct RecipientInfo {
    pub epoch_fbid: String,
    /// Base64 of the decimal text.
    #[serde(with = "bytes_b64")]
    pub epoch_anon_id: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub epoch_head: Vec<u8>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MinosSenderKeys {
    #[serde(with = "bytes_b64")]
    pub sender_auth_pk: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub sender_epoch_head: Vec<u8>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct TransportKeys {
    #[serde(with = "bytes_b64")]
    pub ephm_hpke_pk: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub ephm_signature: Vec<u8>,
    #[serde(with = "bytes_b64")]
    pub mek_creator_transport_signing_pk: Vec<u8>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CreatorInfo {
    pub minos_keys: Option<MinosSenderKeys>,
    pub transport_keys: Option<TransportKeys>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MinosKeys {
    pub mek_info: Option<MekInfo>,
    pub recipient_info: Option<RecipientInfo>,
    pub mek_creator_info: Option<CreatorInfo>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MinosKeyEntry {
    pub id: String,
    pub keys: Option<MinosKeys>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MessageRange {
    pub backup_id: String,
    #[serde(deserialize_with = "null_default")]
    pub encrypted_messages: Vec<Option<ArchiveMessage>>,
    pub message_range_info: Option<RangeInfo>,
    pub epoch_derivation_set: Option<EpochDerivationSet>,
    #[serde(deserialize_with = "null_default")]
    pub minos_decryption_keys: Vec<Option<MinosKeyEntry>>,
    pub exception_string: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub thread_not_found: bool,
    #[serde(deserialize_with = "null_default")]
    pub should_delete_mailbox: bool,
}

/// Removes an object's null fields, at every depth (array items stay: their place counts).
fn drop_nulls(v: &mut Value) {
    match v {
        Value::Object(o) => {
            o.retain(|_, x| !x.is_null());
            o.values_mut().for_each(drop_nulls);
        }
        Value::Array(a) => a.iter_mut().for_each(drop_nulls),
        _ => {}
    }
}

/// Reads the `viewer` field of `EBMessageRangeQueryForThreadsQuery`'s answer.
pub fn parse_range(viewer: &Value, backup_id: &str) -> Res<MessageRange> {
    let ranges = &viewer["encrypted_backup"]["mailbox"]["messages_from_selected_threads"];
    let Some([one]) = ranges.as_array().map(Vec::as_slice) else { return bad("missing mailbox range") };
    // Meta leaves fields null (a thread not in the backup has a null backup_id): read as absent.
    let mut one = one.clone();
    drop_nulls(&mut one);
    let r: MessageRange = serde_json::from_value(one).map_err(|e| LabyrinthError(format!("mailbox range: {e}")))?;
    if r.should_delete_mailbox {
        return bad("the backup is no longer available");
    }
    if r.thread_not_found {
        // The thread is gone from the backup (deleted, or never backed up): an empty last page.
        let info = RangeInfo { has_more_before: Some(false), has_more_after: Some(false), ..Default::default() };
        return Ok(MessageRange { encrypted_messages: Vec::new(), message_range_info: Some(info), ..r });
    }
    if r.exception_string.is_some() {
        return bad("the backup refused the range");
    }
    if !r.backup_id.is_empty() && r.backup_id != backup_id {
        return bad("range of another backup");
    }
    match &r.message_range_info {
        Some(i) if i.has_more_before.is_some() && i.has_more_after.is_some() => Ok(r),
        _ => bad("mailbox range without pagination"),
    }
}

// ---- Legacy archive messages ----

fn archive_version(v: Option<&str>) -> Res<u32> {
    Ok(match v.unwrap_or("") {
        "" | "UNKNOWN" => 0,
        "ENCRYPTION_KDF_WITH_VERSION" => 2,
        "ENCRYPTION_KDF_WITH_NULL_SALT" => 3,
        "ENCRYPTION_KDF_WITH_NULL_SALT_DF_CANARY" => 4,
        other => return bad(format!("archive encryption {other}")),
    })
}

fn archive_key(root: &[u8], anon: &str, thread: &str, version: u32) -> Res<Zeroizing<Vec<u8>>> {
    if root.len() != 32 || anon.is_empty() || thread.is_empty() {
        return bad("archive epoch or thread");
    }
    let mut info = format!("message_key_in_epoch_{anon}");
    let zeros = [0u8; 10];
    let salt: &[u8] = match version {
        0 => thread.as_bytes(),
        2 => {
            info.push_str("_cipher_version_2");
            thread.as_bytes()
        }
        3 | 4 => {
            info.push_str(&format!("_cipher_version_{version}_thread_{thread}"));
            &zeros
        }
        _ => return bad("archive encryption version"),
    };
    Ok(hkdf256(root, Some(salt), info.as_bytes(), 32))
}

/// An archive message: the epoch's message key for the thread, the blob cipher with AAD
/// `message_thread_<thread>`.
pub fn decrypt_archive(root: &[u8], anon: &str, thread: &str, version: u32, ct: &[u8]) -> Res<Zeroizing<Vec<u8>>> {
    let key = archive_key(root, anon, thread, version)?;
    decrypt_data(&key, ct, format!("message_thread_{thread}").as_bytes())
}

/// A supplemental's key name (`sk_ciphertext`).
fn supplemental_key(root: &[u8], ct: &[u8]) -> Res<String> {
    let key = hkdf256(root, Some(&[0u8; 10]), b"kdf_info:mailbox_root_key_v2>supplemental_enc_key", 32);
    Ok(String::from_utf8_lossy(&decrypt_data(&key, ct, b"supplemental_enc_aad")?).into_owned())
}

// ---- Minos ----

/// The HKDF salt of Minos's key derivations: a constant of Meta's protocol (32 bytes).
const MINOS_KDF_SALT: [u8; 32] = [
    0x62, 0xb9, 0x88, 0x19, 0xba, 0xde, 0x10, 0x74, 0xe9, 0x0f, 0x97, 0x2d, 0x80, 0x88, 0x21, 0x0b, 0xcb, 0xf8, 0x62, 0x29, 0xb0, 0xd1, 0x19, 0x0f, 0xb0, 0x96, 0x6a, 0x43, 0xb1, 0x43, 0x91, 0xf3,
];
/// HPKE suite IDs: the DH KEM (X25519, HKDF-SHA256), then the key schedule's suite. Meta's
/// hybrid KEM is not a registered one: its schedule names KEM 0x0002 (not X25519's 0x0020),
/// KDF 1 (HKDF-SHA256) and AEAD 2 (AES-256-GCM), as Meta's client does.
const KEM_SUITE: &[u8] = b"KEM\x00\x20";
const HPKE_SUITE: &[u8] = b"HPKE\x00\x02\x00\x01\x00\x02";
const MLKEM_CT_LEN: usize = 1088;

fn minos_kdf(ikm: &[u8], info: &str, len: usize) -> Zeroizing<Vec<u8>> {
    hkdf256(ikm, Some(&MINOS_KDF_SALT), info.as_bytes(), len)
}

/// HPKE LabeledExtract (RFC 9180): HMAC(salt, "HPKE-v1" || suite || label || ikm).
fn labeled_extract(suite: &[u8], salt: &[u8], label: &str, ikm: &[u8]) -> [u8; 32] {
    let mut m = HmacSha256::new_from_slice(salt).expect("hmac key");
    m.update(b"HPKE-v1");
    m.update(suite);
    m.update(label.as_bytes());
    m.update(ikm);
    m.finalize().into_bytes().into()
}

/// HPKE LabeledExpand: HKDF-Expand(prk, len (2 bytes) || "HPKE-v1" || suite || label || info).
fn labeled_expand(suite: &[u8], prk: &[u8], label: &str, info: &[u8], len: usize) -> Zeroizing<Vec<u8>> {
    let mut full = (len as u16).to_be_bytes().to_vec();
    full.extend_from_slice(b"HPKE-v1");
    full.extend_from_slice(suite);
    full.extend_from_slice(label.as_bytes());
    full.extend_from_slice(info);
    let mut out = Zeroizing::new(vec![0u8; len]);
    hkdf::Hkdf::<Sha256>::from_prk(prk).expect("prk").expand(&full, &mut out).expect("hkdf length");
    out
}

/// The epoch's mailbox key pair: an X25519 key (HPKE DeriveKeyPair) and an ML-KEM-768 key pair,
/// both from one seed of the epoch root.
struct MailboxKeys {
    x25519: Zeroizing<[u8; 32]>,
    mlkem: libcrux_ml_kem::mlkem768::MlKem768KeyPair,
}

fn mailbox_keys(epoch: &Epoch) -> Res<MailboxKeys> {
    let n: u64 = epoch.anon_id.parse().map_err(|_| LabyrinthError("Minos epoch".into()))?;
    if epoch.root_key.len() != 32 {
        return bad("Minos epoch");
    }
    let seed = minos_kdf(&epoch.root_key, &format!("minos.kdf.export_root_key.encryption_keypair:epoch_number={n}"), 32);
    let prk = labeled_extract(KEM_SUITE, &[], "dkp_prk", &seed);
    let sk = labeled_expand(KEM_SUITE, &prk, "sk", &[], 32);
    let mut x = Zeroizing::new([0u8; 32]);
    x.copy_from_slice(&sk);
    let mut kem_seed = Zeroizing::new([0u8; 64]);
    kem_seed[..32].copy_from_slice(&hkdf256(&seed, None, b"mlkem768.derive_keypair.d", 32));
    kem_seed[32..].copy_from_slice(&hkdf256(&seed, None, b"mlkem768.derive_keypair.z", 32));
    Ok(MailboxKeys { x25519: x, mlkem: libcrux_ml_kem::mlkem768::generate_key_pair(*kem_seed) })
}

/// The key schedule shared by open and seal: (AES-256 key, base nonce).
fn hpke_schedule(keys_pub: &[u8; 32], kem_pub: &[u8], eph: &[u8], auth: &[u8], dh: &[u8], kem_ct: &[u8], kem_secret: &[u8]) -> (Zeroizing<Vec<u8>>, Zeroizing<Vec<u8>>) {
    let mut kem_context = eph.to_vec();
    kem_context.extend_from_slice(keys_pub);
    kem_context.extend_from_slice(auth);
    let eae = labeled_extract(KEM_SUITE, &[], "eae_prk", dh);
    let dh_secret = labeled_expand(KEM_SUITE, &eae, "shared_secret", &kem_context, 32);
    let mut combined = Zeroizing::new(dh_secret.to_vec());
    combined.extend_from_slice(kem_secret);
    combined.extend_from_slice(eph);
    combined.extend_from_slice(kem_ct);
    combined.extend_from_slice(kem_pub);
    let shared = hkdf256(&combined, None, b"hawk_final", 32);
    let mut context = vec![2u8];
    context.extend_from_slice(&labeled_extract(HPKE_SUITE, &[], "psk_id_hash", &[]));
    context.extend_from_slice(&labeled_extract(HPKE_SUITE, &[], "info_hash", &[]));
    let secret = labeled_extract(HPKE_SUITE, &shared, "secret", &[]);
    (labeled_expand(HPKE_SUITE, &secret, "key", &context, 32), labeled_expand(HPKE_SUITE, &secret, "base_nonce", &context, 12))
}

/// Opens a MEK envelope: `3 || ephemeral X25519 (32) || ML-KEM ciphertext (1088) || AES-GCM`,
/// authenticated by the sender's key `3 || X25519 (32)` (DH-auth mode plus ML-KEM).
fn open_hpke(keys: &MailboxKeys, auth_pk: &[u8], ct: &[u8], aad: &[u8]) -> Res<Zeroizing<Vec<u8>>> {
    if auth_pk.len() != 33 || auth_pk[0] != 3 || ct.len() < 1 + 32 + MLKEM_CT_LEN + 16 || ct[0] != 3 {
        return bad("Minos envelope");
    }
    let eph = &ct[1..33];
    let (Some(dh1), Some(dh2)) = (x25519(&keys.x25519, eph), x25519(&keys.x25519, &auth_pk[1..])) else { return bad("Minos envelope keys") };
    let mut dh = Zeroizing::new(dh1.to_vec());
    dh.extend_from_slice(&dh2);
    let kem_ct: [u8; MLKEM_CT_LEN] = ct[33..33 + MLKEM_CT_LEN].try_into().unwrap();
    let kem_secret = Zeroizing::new(libcrux_ml_kem::mlkem768::decapsulate(keys.mlkem.private_key(), &kem_ct.into()));
    let public = x25519_public(&keys.x25519);
    let (key, nonce) = hpke_schedule(&public, keys.mlkem.public_key().as_slice(), eph, &auth_pk[1..], &dh, &kem_ct, &kem_secret[..]);
    gcm_open(&key, &nonce, &ct[33 + MLKEM_CT_LEN..], aad).map(Zeroizing::new).ok_or_else(|| LabyrinthError("Minos envelope doesn't open".into()))
}

#[cfg(test)]
fn seal_hpke(recipient: &MailboxKeys, auth_priv: &[u8; 32], eph_priv: &[u8; 32], kem_rand: [u8; 32], pt: &[u8], aad: &[u8]) -> Vec<u8> {
    let recipient_pub = x25519_public(&recipient.x25519);
    let eph = x25519_public(eph_priv);
    let auth = x25519_public(auth_priv);
    let mut dh = x25519(eph_priv, &recipient_pub).unwrap().to_vec();
    dh.extend_from_slice(&x25519(auth_priv, &recipient_pub).unwrap());
    let (kem_ct, kem_secret) = libcrux_ml_kem::mlkem768::encapsulate(recipient.mlkem.public_key(), kem_rand);
    let (key, nonce) = hpke_schedule(&recipient_pub, recipient.mlkem.public_key().as_slice(), &eph, &auth, &dh, kem_ct.as_slice(), &kem_secret);
    let mut out = vec![3u8];
    out.extend_from_slice(&eph);
    out.extend_from_slice(kem_ct.as_slice());
    out.extend(gcm_seal(&key, &nonce[..].try_into().unwrap(), pt, aad));
    out
}

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A Minos signature: key `4 || X25519 (32)`, signature `4 || XEdDSA (64)`.
fn minos_verify(public: &[u8], signature: &[u8], message: &[u8]) -> bool {
    if public.len() != 33 || public[0] != 4 || signature.len() != 65 || signature[0] != 4 {
        return false;
    }
    let key: [u8; 32] = public[1..].try_into().unwrap();
    // Low-order keys are refused like the reference does (an X25519 exchange with them is zero).
    x25519(&[1u8; 32], &key).is_some() && xeddsa_verify(&key, message, &signature[1..])
}

/// Opens the MEK of a key entry with the recipient epoch's mailbox keys.
fn decrypt_mek(dev: &HistoryDevice, entry: &MinosKeyEntry, transport_pk: &[u8]) -> Res<Zeroizing<Vec<u8>>> {
    let Some(keys) = &entry.keys else { return bad("incomplete MEK") };
    let (Some(mek), Some(recipient), Some(creator)) = (&keys.mek_info, &keys.recipient_info, &keys.mek_creator_info) else { return bad("incomplete MEK") };
    if mek.mek_id.len() != 12 || mek.roster_hash.len() != 32 || !(1..=2).contains(&mek.mek_encryption_version) {
        return bad("MEK metadata");
    }
    let Some(epoch) = dev.epochs.get(&recipient.epoch_fbid).filter(|e| e.anon_id.as_bytes() == recipient.epoch_anon_id.as_slice()) else { return bad("MEK recipient epoch") };
    let (suffix, recipient_ctx) = if mek.mek_encryption_version == 2 {
        if recipient.epoch_head.len() != 32 {
            return bad("MEK recipient epoch head");
        }
        ("_v2", format!(";recipient_epoch={}", hexs(&recipient.epoch_head)))
    } else {
        ("", String::new())
    };
    let (id, roster) = (hexs(&mek.mek_id), hexs(&mek.roster_hash));
    let (auth_pk, aad) = match (&creator.minos_keys, &creator.transport_keys) {
        (Some(m), None) => {
            if m.sender_epoch_head.len() != 32 {
                return bad("MEK sender epoch head");
            }
            (m.sender_auth_pk.clone(), format!("minos.hpke.mek_distribution_from_minos{suffix}:mek_id={id}{recipient_ctx};recipient_roster_hash={roster};sender_epoch={}", hexs(&m.sender_epoch_head)))
        }
        (None, Some(t)) => {
            let auth = hexs(&t.ephm_hpke_pk);
            let signed = [format!("minos.structured_signature.mek_distribution.ephemeral_auth:ephemeral_auth_pubkey={auth};mek_id={id}"), format!("minos.structured_signature.mek_distribution:ephemeral_auth_pubkey={auth};mek_id={id}")];
            if !signed.iter().any(|s| minos_verify(transport_pk, &t.ephm_signature, s.as_bytes())) {
                return bad("MEK transport signature");
            }
            (t.ephm_hpke_pk.clone(), format!("minos.hpke.mek_distribution_from_transport{suffix}:mek_id={id}{recipient_ctx};recipient_roster_hash={roster};sender_transport_pubkey={}", hexs(transport_pk)))
        }
        _ => return bad("MEK sender kind"),
    };
    open_hpke(&mailbox_keys(epoch)?, &auth_pk, &mek.encrypted_mek, aad.as_bytes())
}

/// What a Minos message's AAD names.
struct MinosMeta<'a> {
    mek_id: &'a [u8],
    message_id: &'a str,
    thread_id: &'a str,
    timestamp: u64,
}

/// (message key info, AAD) for an encryption version.
fn minos_message_context(meta: &MinosMeta, version: i64, transport_pk: &[u8]) -> (String, String) {
    let (mek, thread) = (hexs(meta.mek_id), hexs(meta.thread_id.as_bytes()));
    let (id, ts) = (meta.message_id, meta.timestamp);
    if version == 2 {
        (
            format!("minos.kdf.mek.single_message_key:;message_id={id};thread_id={thread};timestamp={ts}"),
            format!("minos.symmetric_enc.message_v2:mek_id={mek};message_id={id};sender_transport_pk={};thread_id={thread};timestamp={ts}", hexs(transport_pk)),
        )
    } else {
        ("minos.kdf.mek.sender_key".to_string(), format!("minos.symmetric_enc.message:mek_id={mek};message_id={id};thread_id={thread};timestamp={ts}"))
    }
}

/// The DNDK blocks: AES-256(key) of `nonce15 || 224+i` for i in 0..5 give the derived key
/// (b0⊕b1 || b0⊕b2) and the commitment (b0⊕b3 || b0⊕b4).
fn dndk_keys(key: &[u8], nonce15: &[u8]) -> (Zeroizing<[u8; 32]>, [u8; 32]) {
    use aes::cipher::{BlockCipherEncrypt, KeyInit};
    let cipher = aes::Aes256::new_from_slice(key).expect("key length");
    let mut blocks = [[0u8; 16]; 5];
    for (i, b) in blocks.iter_mut().enumerate() {
        b[..15].copy_from_slice(nonce15);
        b[15] = 224 + i as u8;
        let mut arr = (*b).into();
        cipher.encrypt_block(&mut arr);
        *b = arr.into();
    }
    let mut derived = Zeroizing::new([0u8; 32]);
    let mut commitment = [0u8; 32];
    for i in 0..16 {
        derived[i] = blocks[0][i] ^ blocks[1][i];
        derived[16 + i] = blocks[0][i] ^ blocks[2][i];
        commitment[i] = blocks[0][i] ^ blocks[3][i];
        commitment[16 + i] = blocks[0][i] ^ blocks[4][i];
    }
    (derived, commitment)
}

/// DNDK: `nonce15 || nonce9 || AES-256-GCM (nonce9 + 3 zero bytes) || commitment (32)`.
fn dndk_open(key: &[u8], ct: &[u8], aad: &[u8]) -> Res<Zeroizing<Vec<u8>>> {
    if key.len() != 32 || ct.len() < 72 {
        return bad("DNDK length");
    }
    let (derived, commitment) = dndk_keys(key, &ct[..15]);
    if !ct_eq(&commitment, &ct[ct.len() - 32..]) {
        return bad("DNDK commitment");
    }
    let mut nonce = [0u8; 12];
    nonce[..9].copy_from_slice(&ct[15..24]);
    gcm_open(&derived[..], &nonce, &ct[24..ct.len() - 32], aad).map(Zeroizing::new).ok_or_else(|| LabyrinthError("DNDK doesn't open".into()))
}

#[cfg(test)]
fn dndk_seal(key: &[u8], nonce15: [u8; 15], nonce9: [u8; 9], pt: &[u8], aad: &[u8]) -> Vec<u8> {
    let (derived, commitment) = dndk_keys(key, &nonce15);
    let mut nonce = [0u8; 12];
    nonce[..9].copy_from_slice(&nonce9);
    let mut out = nonce15.to_vec();
    out.extend_from_slice(&nonce9);
    out.extend(gcm_seal(&derived[..], &nonce, pt, aad));
    out.extend_from_slice(&commitment);
    out
}

/// A Minos message body with its MEK (`1 || 16` or `2 || 32` bytes).
fn decrypt_minos_message(meta: &MinosMeta, stanza: &MinosProtobuf, mek: &[u8]) -> Res<Zeroizing<Vec<u8>>> {
    if !((mek.len() == 17 && mek[0] == 1) || (mek.len() == 33 && mek[0] == 2)) {
        return bad("MEK");
    }
    let version = stanza.message_encryption_version;
    if !(1..=2).contains(&version) {
        return bad(format!("Minos message encryption {version}"));
    }
    let mut signed = b"minos.unstructured_signature.message:".to_vec();
    signed.extend_from_slice(&stanza.encrypted_protobuf);
    if !minos_verify(&stanza.transport_sender_signing_pk, &stanza.transport_sender_message_signature, &signed) {
        return bad("Minos message signature");
    }
    let (info, aad) = minos_message_context(meta, version, &stanza.transport_sender_signing_pk);
    let key = minos_kdf(mek, &info, mek.len() - 1);
    let ct = &stanza.encrypted_protobuf;
    if mek[0] == 2 {
        return dndk_open(&key, ct, aad.as_bytes());
    }
    if ct.len() < 28 {
        return bad("Minos ciphertext length");
    }
    gcm_open(&key, &ct[..12], &ct[12..], aad.as_bytes()).map(Zeroizing::new).ok_or_else(|| LabyrinthError("Minos message doesn't open".into()))
}

// ---- Plaintexts ----

/// `WAArmadilloBackupMessage.BackupMessage` (only what Mosaik uses).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BackupMessage {
    /// `encryptedTransportMessage`: an encoded `MessageApplication` (None for events, admin
    /// messages and locally transformed copies).
    pub application: Option<Vec<u8>>,
    pub sender_id: String,
    pub message_id: String,
    pub timestamp_ms: Option<i64>,
}

pub fn decode_backup_message(buf: &[u8]) -> Res<BackupMessage> {
    let mut m = BackupMessage::default();
    each(buf, |n, v| {
        match n {
            1 => each(v.bytes(), |n, v| {
                match n {
                    1 => m.sender_id = v.string(),
                    2 => m.message_id = v.string(),
                    3 => m.timestamp_ms = Some(v.u64() as i64),
                    _ => {}
                }
                Ok(())
            })?,
            2 => m.application = Some(v.bytes().to_vec()),
            _ => {}
        }
        Ok(())
    })
    .map_err(|e| LabyrinthError(format!("backup message: {}", e.0)))?;
    Ok(m)
}

/// One decrypted mailbox message: the message and its supplementals (reactions, edits…) by key.
#[derive(Debug, Clone)]
pub struct Decrypted {
    pub id: String,
    pub message: BackupMessage,
    pub timestamp_ms: i64,
    pub supplementals: Vec<(String, BackupMessage, i64)>,
}

/// Decrypts a mailbox range for one thread. Messages that don't open are logged (no content)
/// and skipped; the others are returned in the server's order.
pub fn decrypt_range(range: &MessageRange, dev: &HistoryDevice, thread_id: &str, self_id: &str, is_group: bool) -> Vec<Decrypted> {
    let keys: BTreeMap<&str, &MinosKeyEntry> = range.minos_decryption_keys.iter().flatten().map(|k| (k.id.as_str(), k)).collect();
    let mut meks: BTreeMap<String, Zeroizing<Vec<u8>>> = BTreeMap::new();
    let minos_thread = if is_group {
        thread_id.to_string()
    } else if self_id < thread_id {
        format!("{self_id}:{thread_id}")
    } else {
        format!("{thread_id}:{self_id}")
    };
    let mut minos = |stanza: &MinosProtobuf, message_id: &str| -> Res<(BackupMessage, i64)> {
        if stanza.actor_token.is_empty() || message_id.is_empty() || (!is_group && self_id.is_empty()) {
            return bad("Minos metadata");
        }
        if !stanza.server_origin_content_type.is_null() {
            return bad("Minos server-origin message");
        }
        let ts = stanza.protobuf_timestamp;
        if ts < 0 {
            return bad("Minos timestamp");
        }
        let authenticated = match stanza.message_metadata_version {
            1 => ts as u64,
            2 => message_id.parse::<u64>().map_err(|_| LabyrinthError("Minos message ID".into()))? >> 22,
            _ => return bad("Minos metadata version"),
        };
        let Some(entry) = keys.get(stanza.mek_fbid.as_str()).filter(|e| e.keys.as_ref().and_then(|k| k.mek_info.as_ref()).is_some_and(|m| m.mek_id == stanza.mek_id)) else {
            return bad("Minos message key");
        };
        if !meks.contains_key(&stanza.mek_fbid) {
            let mek = decrypt_mek(dev, entry, &stanza.transport_sender_signing_pk)?;
            meks.insert(stanza.mek_fbid.clone(), mek);
        }
        let meta = MinosMeta { mek_id: &stanza.mek_id, message_id, thread_id: &minos_thread, timestamp: authenticated };
        let pt = decrypt_minos_message(&meta, stanza, &meks[&stanza.mek_fbid])?;
        let m = decode_backup_message(&pt)?;
        if m.timestamp_ms != Some(ts) || m.sender_id != stanza.actor_token {
            return bad("Minos sender or timestamp");
        }
        Ok((m, ts))
    };
    let legacy = |p: &ArchiveProtobuf| -> Res<(BackupMessage, i64, String)> {
        let Some(epoch) = dev.epochs.get(&p.epoch_id).filter(|e| e.anon_id == p.epoch_anon_id) else { return bad("archive epoch") };
        let version = archive_version(p.encryption_version.as_deref())?;
        let pt = decrypt_archive(&epoch.root_key, &p.epoch_anon_id, thread_id, version, &p.encrypted_protobuf_stanza)?;
        let key = if p.sk_ciphertext.is_empty() { String::new() } else { supplemental_key(&epoch.root_key, &p.sk_ciphertext)? };
        Ok((decode_backup_message(&pt)?, p.protobuf_timestamp_ms, key))
    };
    let mut out = Vec::new();
    for m in range.encrypted_messages.iter().flatten() {
        let Some(st) = &m.protobuf_stanzas else {
            log::info!("messenger backup: message without stanzas skipped (echo document: {})", m.echo_document.is_some());
            continue;
        };
        if st.message_tags.iter().any(|t| t == "EB_VISIBILITY_METADATA") {
            continue;
        }
        let one = (|| -> Res<Decrypted> {
            if m.otid.is_empty() {
                return bad("message ID");
            }
            let (message, ts) = if let Some(v2) = &st.top_level_protobuf_v2 {
                minos(v2, &m.otid)?
            } else if let Some(u) = &st.top_level_protobuf_unencrypted {
                (decode_backup_message(&u.unencrypted_protobuf)?, u.protobuf_timestamp_ms)
            } else if let Some(p) = &st.top_level_protobuf {
                let (msg, ts, _) = legacy(p)?;
                (msg, ts)
            } else {
                return bad("message payload");
            };
            let mut supplementals = Vec::new();
            for s in &st.supplemental_protobufs {
                let (msg, ts, key) = legacy(s)?;
                if key.is_empty() {
                    return bad("supplemental key");
                }
                supplementals.push((key, msg, ts));
            }
            for s in &st.supplemental_protobufs_v2 {
                if s.supplemental_key.is_empty() || s.supplemental_otid.is_empty() {
                    return bad("Minos supplemental metadata");
                }
                let (msg, ts) = minos(s, &s.supplemental_otid)?;
                supplementals.push((s.supplemental_key.clone(), msg, ts));
            }
            Ok(Decrypted { id: m.otid.clone(), message, timestamp_ms: ts, supplementals })
        })();
        match one {
            Ok(d) => out.push(d),
            Err(e) => log::warn!("messenger backup: a message of the mailbox didn't open ({e})"),
        }
    }
    out
}


/// Test fixture: the `fetch_virtual_device_info…` data of a backup opened by `code` (epochs
/// 5 → 6 → 7, base 6), and the epochs' roots.
#[cfg(test)]
pub(crate) fn fixture_info(code: &[u8], owner: &str) -> (Value, [[u8; 32]; 4]) {
    fn secret_blob(key: &[u8; 32], name: &str, value: &[u8], n: u8) -> String {
        B64.encode(encrypt_data(key, B64.encode(value).as_bytes(), format!("virtual_device:{name}").as_bytes(), [n; 16], [n; 12]))
    }
    let (_, blob_key) = derive_virtual_device(code, owner).unwrap();
    let storage_priv = [0x31u8; 32];
    let storage_pub = x25519_public(&storage_priv);
    let root5 = [5u8; 32];
    let root6 = [6u8; 32];
    let e6 = Epoch { id: "E6".into(), anon_id: "6".into(), root_key: root6.to_vec() };
    // Forward 6 → 7.
    let chain = hkdf256(&root6, None, b"epoch_chaining_6_E6", 64);
    let auth_priv = [0x41u8; 32];
    let entropy = [0x77u8; 32];
    let sealed = encrypt_public(&storage_pub, &auth_priv, &[0x42; 32], &chain[32..], b"epoch__7", &entropy);
    let root7: [u8; 32] = hkdf256(&entropy, Some(&chain[..32]), b"epoch_root_key", 32)[..].try_into().unwrap();
    // Backward 6 → 5.
    let k6 = e6.key("epoch_data_storage", 32).unwrap();
    let k6: [u8; 32] = k6[..].try_into().unwrap();
    let back_anon = encrypt_data(&k6, B64.encode(b"5").as_bytes(), b"epoch_data_metadata", [3; 16], [3; 12]);
    let back_root = encrypt_data(&k6, B64.encode(root5).as_bytes(), b"epoch_data_metadata", [4; 16], [4; 12]);
    let info = json!({
        "encrypted_secret_values": {
            "encrypted_epoch_anon_id": secret_blob(&blob_key, "epoch_anon_id", b"6", 1),
            "encrypted_epoch_root_key": secret_blob(&blob_key, "epoch_root_key", &root6, 2),
            "encrypted_epoch_storage_private_key": secret_blob(&blob_key, "epoch_storage_private_key", &storage_priv, 3),
            "encrypted_mailbox_root_key_blob": secret_blob(&blob_key, "mailbox_root_key", b"mailbox", 4),
            "encrypted_ocmf_client_state": secret_blob(&blob_key, "ocmf_client_state", Scalar::from(7u64).as_bytes(), 5),
        },
        "epoch_id": "E6", "last_epoch_id": "E7", "epoch_storage_public_key": B64.encode(storage_pub),
        "sync_epochs": [
            { "epoch_id": "E6", "epoch_anon_id": "6", "next_epoch_id": "E7", "prev_epoch_id": "E5",
              "epoch_data_v2": { "epoch_anon_id": B64.encode(back_anon), "epoch_root_key": B64.encode(back_root) } },
            { "epoch_id": "E7", "epoch_anon_id": "7", "prev_epoch_id": "E6", "epoch_auth_public_key": B64.encode(x25519_public(&auth_priv)), "encrypted_epoch_key": B64.encode(sealed) },
            { "epoch_id": "E5", "epoch_anon_id": "5", "next_epoch_id": "E6" },
        ],
    });
    (info, [root5, root6, root7, [8u8; 32]])
}

#[cfg(test)]
fn backup_message(sender: &str, id: &str, ts: i64, app: &[u8]) -> Vec<u8> {
    let mut w = super::pb::W::new();
    w.msg(1, |m| {
        m.string(1, sender);
        m.string(2, id);
        m.int(3, ts);
    });
    w.bytes(2, app);
    w.finish()
}

/// Test fixture: a mailbox answer for thread 200 between 100 (us) and 200, for an enrolled
/// device of `fixture_info`: a legacy message with a reaction, a hidden one, a Minos one and a
/// broken one.
#[cfg(test)]
pub(crate) struct RangeFixture {
    pub viewer: Value,
    pub otid: u64,
    pub ts: i64,
    pub body: Vec<u8>,
    pub mkey: Zeroizing<Vec<u8>>,
    pub maad: String,
}

#[cfg(test)]
pub(crate) fn fixture_range_parts(dev: &HistoryDevice) -> RangeFixture {
    let e6 = &dev.epochs["E6"];
    let thread = "200";
    // A legacy (version 3) archive message and its reaction supplemental.
    let legacy_pt = backup_message("200", "m1", 1000, b"app-1");
    let k3 = archive_key(&e6.root_key, "6", thread, 3).unwrap();
    let legacy_ct = encrypt_data(&k3[..].try_into().unwrap(), &legacy_pt, b"message_thread_200", [7; 16], [7; 12]);
    let sk = hkdf256(&e6.root_key, Some(&[0u8; 10]), b"kdf_info:mailbox_root_key_v2>supplemental_enc_key", 32);
    let sk_ct = encrypt_data(&sk[..].try_into().unwrap(), b"reaction:100", b"supplemental_enc_aad", [8; 16], [8; 12]);
    let sup_pt = backup_message("100", "m1r", 1100, b"app-1r");
    let k0 = archive_key(&e6.root_key, "6", thread, 0).unwrap();
    let sup_ct = encrypt_data(&k0[..].try_into().unwrap(), &sup_pt, b"message_thread_200", [9; 16], [9; 12]);

    // A Minos message (MEK v2 from transport, DNDK body, metadata v2).
    let e7 = &dev.epochs["E7"];
    let mailbox = mailbox_keys(e7).unwrap();
    let identity = [0x71u8; 32];
    let transport_pk = { let mut k = vec![4u8]; k.extend(x25519_public(&identity)); k };
    let mek = { let mut k = vec![2u8]; k.extend([0xabu8; 32]); k };
    let (mek_id, roster, head) = ([0x12u8; 12], [0x34u8; 32], [0x56u8; 32]);
    let eph_auth = [0x72u8; 32];
    let auth_pk = { let mut k = vec![3u8]; k.extend(x25519_public(&eph_auth)); k };
    let signed = format!("minos.structured_signature.mek_distribution.ephemeral_auth:ephemeral_auth_pubkey={};mek_id={}", hexs(&auth_pk), hexs(&mek_id));
    let ephm_sig = { let mut s = vec![4u8]; s.extend(xeddsa_sign(&identity, signed.as_bytes()).unwrap()); s };
    let aad = format!("minos.hpke.mek_distribution_from_transport_v2:mek_id={};recipient_epoch={};recipient_roster_hash={};sender_transport_pubkey={}", hexs(&mek_id), hexs(&head), hexs(&roster), hexs(&transport_pk));
    let encrypted_mek = seal_hpke(&mailbox, &eph_auth, &[0x73; 32], [0x74; 32], &mek, aad.as_bytes());
    let otid: u64 = (1_700_000_000_123u64 << 22) | 77;
    let ts = 1_700_000_000_123i64;
    let minos_thread = "100:200";
    let meta = MinosMeta { mek_id: &mek_id, message_id: &otid.to_string(), thread_id: minos_thread, timestamp: otid >> 22 };
    let (info, maad) = minos_message_context(&meta, 2, &transport_pk);
    let mkey = minos_kdf(&mek, &info, 32);
    let body = dndk_seal(&mkey, [0x75; 15], [0x76; 9], &backup_message("100", "m2", ts, b"app-2"), maad.as_bytes());
    let mut signed_body = b"minos.unstructured_signature.message:".to_vec();
    signed_body.extend_from_slice(&body);
    let msig = { let mut s = vec![4u8]; s.extend(xeddsa_sign(&identity, &signed_body).unwrap()); s };

    let viewer = json!({ "encrypted_backup": { "mailbox": { "messages_from_selected_threads": [{
        "backup_id": "B1",
        "message_range_info": { "has_more_before": true, "has_more_after": false, "next_message_timestamp_ms_before": "999", "next_message_timestamp_ms_after": "0" },
        "encrypted_messages": [
            { "otid": "m1", "protobuf_stanzas": {
                "top_level_protobuf": { "encrypted_protobuf_stanza": B64.encode(&legacy_ct), "encryption_version": "ENCRYPTION_KDF_WITH_NULL_SALT", "epoch_id": "E6", "epoch_anon_id": "6", "protobuf_timestamp_ms": "1000" },
                "supplemental_protobufs": [{ "encrypted_protobuf_stanza": B64.encode(&sup_ct), "encryption_version": "UNKNOWN", "epoch_id": "E6", "epoch_anon_id": "6", "protobuf_timestamp_ms": "1100", "sk_ciphertext": B64.encode(&sk_ct) }],
                "message_tags": [] } },
            { "otid": "hidden", "protobuf_stanzas": { "message_tags": ["EB_VISIBILITY_METADATA"] } },
            { "otid": otid.to_string(), "protobuf_stanzas": { "top_level_protobuf_v2": {
                "actor_token": "100", "encrypted_protobuf": B64.encode(&body), "mek_fbid": "K1", "mek_id": B64.encode(mek_id),
                "protobuf_timestamp": ts.to_string(), "transport_sender_signing_pk": B64.encode(&transport_pk),
                "transport_sender_message_signature": B64.encode(&msig), "message_encryption_version": 2, "message_metadata_version": 2,
                "server_origin_content_type": null } } },
            { "otid": "broken", "protobuf_stanzas": { "top_level_protobuf": { "encrypted_protobuf_stanza": B64.encode([0u8; 50]), "epoch_id": "E6", "epoch_anon_id": "6" } } },
        ],
        "minos_decryption_keys": [{ "id": "K1", "keys": {
            "mek_info": { "mek_id": B64.encode(mek_id), "roster_hash": B64.encode(roster), "encrypted_mek": B64.encode(&encrypted_mek), "mek_creation_timestamp": "1", "mek_encryption_version": 2 },
            "recipient_info": { "epoch_fbid": "E7", "epoch_anon_id": B64.encode(b"7"), "epoch_head": B64.encode(head) },
            "mek_creator_info": { "transport_keys": { "ephm_hpke_pk": B64.encode(&auth_pk), "ephm_signature": B64.encode(&ephm_sig), "mek_creator_transport_signing_pk": B64.encode(&transport_pk) } } } }],
    }]}}});
    RangeFixture { viewer, otid, ts, body, mkey, maad }
}

#[cfg(test)]
pub(crate) fn fixture_range(dev: &HistoryDevice) -> Value {
    fixture_range_parts(dev).viewer
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_range_with_null_fields_is_read() {
        let viewer = serde_json::json!({ "encrypted_backup": { "mailbox": { "messages_from_selected_threads": [
            { "backup_id": null, "thread_not_found": true, "encrypted_messages": null, "message_range_info": null }
        ] } } });
        let r = parse_range(&viewer, "b1").unwrap();
        assert!(r.encrypted_messages.is_empty());
        assert_eq!(r.message_range_info.unwrap().has_more_before, Some(false));
    }

    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn hchacha20_vector() {
        // draft-irtf-cfrg-xchacha-03 section 2.2.1.
        let key: [u8; 32] = hex("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f").try_into().unwrap();
        let input: [u8; 16] = hex("000000090000004a0000000031415927").try_into().unwrap();
        assert_eq!(&hchacha20(&key, &input)[..], &hex("82413b4227b27bfed30e42508a877d73a0f9e4d58a74a853c12ec41326d3ecdc")[..]);
    }

    #[test]
    fn mlkem_matches_go() {
        let f = include_str!("testdata/mlkem768.txt");
        let get = |k: &str| hex(f.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).unwrap());
        let mut seed = [0x77u8; 64];
        seed[32..].fill(0x88);
        let pair = libcrux_ml_kem::mlkem768::generate_key_pair(seed);
        use sha2::Digest as _;
        assert_eq!(sha2::Sha256::digest(pair.public_key().as_slice()).to_vec(), get("ek_sha256"));
        let ct: [u8; MLKEM_CT_LEN] = get("ct").try_into().unwrap();
        assert_eq!(libcrux_ml_kem::mlkem768::decapsulate(pair.private_key(), &ct.into()).to_vec(), get("shared"));
    }

    #[test]
    fn blobs() {
        let key = [9u8; 32];
        let ct = encrypt_data(&key, b"hello", b"aad", [1; 16], [2; 12]);
        assert_eq!(&decrypt_data(&key, &ct, b"aad").unwrap()[..], b"hello");
        assert!(decrypt_data(&key, &ct, b"other").is_err());
        assert!(decrypt_data(&key, &ct[..43], b"aad").is_err());
    }

    #[test]
    fn virtual_device() {
        let code = b"2a3456789012345678901234567890123456789X";
        let (id, key) = derive_virtual_device(code, "100").unwrap();
        assert_eq!(id.len(), 16);
        let again = hkdf256(&code[2..36], None, b"BackupRecoveryCode_v2_a_100", 48);
        assert_eq!((&again[..16], &again[16..]), (&id[..], &key[..]));
        let (id1, _) = derive_virtual_device(b"1b34567890123456789012345678901234567890", "100").unwrap();
        assert_eq!(id1.len(), 8);
        assert!(derive_virtual_device(b"3b34567890123456789012345678901234567890", "100").is_err());
        assert!(derive_virtual_device(b"2b3456", "100").is_err());
    }

    /// A backup with three epochs (5 → 6 → 7), the device's base being 6: one forward edge to
    /// 7, one backward edge to 5; then a mailbox answer bringing epoch 8.
    struct Fixture {
        vd: VirtualDevice,
        roots: [[u8; 32]; 4],
    }

    fn fixture() -> Fixture {
        let code = b"2a3456789012345678901234567890123456789X";
        let (id, blob_key) = derive_virtual_device(code, "100").unwrap();
        let (info, roots) = fixture_info(code, "100");
        let parsed = parse_virtual_device(&json!({ "ok": true, "data": info })).unwrap();
        Fixture { vd: VirtualDevice { id, blob_key, info: parsed }, roots }
    }

    #[test]
    fn epochs_and_enrollment() {
        let f = fixture();
        let epochs = derive_epochs(&f.vd).unwrap();
        let roots: Vec<(&str, &str, Vec<u8>)> = epochs.values().map(|e| (e.id.as_str(), e.anon_id.as_str(), e.root_key.clone())).collect();
        assert_eq!(roots, vec![("E5", "5", f.roots[0].to_vec()), ("E6", "6", f.roots[1].to_vec()), ("E7", "7", f.roots[2].to_vec())]);
        let identity = [0x51u8; 32];
        let identity_pub = x25519_public(&identity);
        let e = prepare_enrollment(&f.vd, "B1", "sess", (&identity, &identity_pub), epochs).unwrap();
        assert_eq!(e.info["base_epoch_id"], "E7");
        assert_eq!(e.info["occam_only_eligible"], true);
        assert_eq!(e.device.mailbox_root_key, b"mailbox");
        // OCMF: new state × token = old state.
        let state = Scalar::from_canonical_bytes(e.device.ocmf_client_state.clone().try_into().unwrap()).unwrap();
        let token = Scalar::from_canonical_bytes(b64_decode(e.info["ocmf_rotation_token"].as_str().unwrap()).unwrap().try_into().unwrap()).unwrap();
        assert_eq!(state * token, Scalar::from(7u64));
        // The device key's signatures and the Labyrinth signature verify.
        let dpk = b64_decode(e.info["device_public_key"].as_str().unwrap()).unwrap();
        assert_eq!(&dpk[..2], &[0xff, 0x01]);
        let sig = b64_decode(e.info["epoch_storage_pubkey_sig"].as_str().unwrap()).unwrap();
        let mut msg = b"0".to_vec();
        msg.extend(b64_decode(e.info["epoch_storage_pubkey"].as_str().unwrap()).unwrap());
        assert!(xeddsa_verify(dpk[2..].try_into().unwrap(), &msg, &sig[2..]));
        let lsig = b64_decode(e.info["labyrinth_key_signature"].as_str().unwrap()).unwrap();
        assert!(xeddsa_verify(&identity_pub, &dpk, &lsig));
        // The HMAC over the device key, with the latest epoch's device key.
        let e7 = &e.device.epochs["E7"];
        let mut mac = HmacSha256::new_from_slice(&e7.key("epoch_devices", 32).unwrap()).unwrap();
        mac.update(&dpk);
        assert_eq!(mac.finalize().into_bytes().to_vec(), b64_decode(e.info["device_epoch_hmac"].as_str().unwrap()).unwrap());
        // A broken blob key opens nothing.
        let mut wrong = fixture();
        wrong.vd.blob_key = Zeroizing::new([0u8; 32]);
        assert!(derive_epochs(&wrong.vd).is_err());
    }

    fn enrolled() -> (HistoryDevice, Fixture) {
        let f = fixture();
        let epochs = derive_epochs(&f.vd).unwrap();
        let identity = [0x51u8; 32];
        let mut dev = prepare_enrollment(&f.vd, "B1", "sess", (&identity, &x25519_public(&identity)), epochs).unwrap().device;
        dev.id = "D1".into();
        (dev, f)
    }

    #[test]
    fn mailbox_edges() {
        let (mut dev, f) = enrolled();
        let storage_priv: [u8; 32] = dev.storage_private_key.clone().try_into().unwrap();
        let e7 = dev.epochs["E7"].clone();
        let chain = hkdf256(&e7.root_key, None, b"epoch_chaining_7_E7", 64);
        let auth_priv = [0x61u8; 32];
        let entropy = [0x88u8; 32];
        let sealed = encrypt_public(&dev.storage_public_key.clone().try_into().unwrap(), &auth_priv, &[0x62; 32], &chain[32..], b"epoch__8", &entropy);
        let root8 = hkdf256(&entropy, Some(&chain[..32]), b"epoch_root_key", 32);
        let edge = |psk_fp: String| -> EpochDerivationSet {
            serde_json::from_value(json!({ "epoch_edges": [{
                "from_epoch": { "epoch_id": "E7", "epoch_anon_id": B64.encode(b"7") },
                "to_epoch": { "epoch_id": "E8", "epoch_anon_id": B64.encode(b"8") },
                "forward_edge": { "auth_public_key": B64.encode(x25519_public(&auth_priv)), "encrypted_entropy": B64.encode(&sealed),
                                  "epoch_storage_public_key": B64.encode(&dev.storage_public_key), "psk_fingerprint": psk_fp },
                "from_epoch_fingerprint": fingerprint(&e7.root_key, "MEBEpochRootKey"),
                "to_epoch_fingerprint": fingerprint(&root8, "MEBEpochRootKey"),
            }]}))
            .unwrap()
        };
        assert!(dev.clone().apply_epochs(&edge("nope".into())).is_err());
        dev.apply_epochs(&edge(fingerprint(&chain[32..], "MEBCryptoPreSharedKey"))).unwrap();
        assert_eq!(dev.epochs["E8"].root_key, root8.to_vec());
        let _ = (storage_priv, f.roots);
        // The restore payload names the device and its epochs.
        let p: Value = serde_json::from_str(&restore_payload(&dev, "1234", true, 1_700_000_000_000, 50).unwrap()).unwrap();
        assert_eq!(p["success"]["device_context"]["locally_available_epochs"], json!(["E5", "E6", "E7", "E8"]));
        assert_eq!(p["success"]["direction"], 1);
        assert_eq!(p["success"]["server_thread_key"], 1234);
        assert_eq!(p["success"]["reference_timestamp"], "1700000000000");
        assert!(restore_payload(&dev, "x", true, 0, 50).is_err());
    }

    #[test]
    fn mailbox_messages() {
        let (dev, _) = enrolled();
        let thread = "200";
        let RangeFixture { viewer, otid, ts, body, mkey, maad } = fixture_range_parts(&dev);
        let range = parse_range(&viewer, "B1").unwrap();
        assert!(parse_range(&viewer, "B2").is_err());
        let got = decrypt_range(&range, &dev, thread, "100", false);
        assert_eq!(got.len(), 2, "the hidden and the broken message are skipped");
        assert_eq!(got[0].id, "m1");
        assert_eq!(got[0].message.application.as_deref(), Some(&b"app-1"[..]));
        assert_eq!(got[0].timestamp_ms, 1000);
        assert_eq!(got[0].supplementals[0].0, "reaction:100");
        assert_eq!(got[0].supplementals[0].1.message_id, "m1r");
        assert_eq!(got[1].message.application.as_deref(), Some(&b"app-2"[..]));
        assert_eq!(got[1].timestamp_ms, ts);
        // The wrong thread (AAD) or a tampered signature opens nothing.
        assert!(decrypt_range(&range, &dev, thread, "300", false).iter().all(|d| d.id != otid.to_string()));
        // DNDK refuses a broken commitment before trying AES-GCM.
        let mut broken = body.clone();
        *broken.last_mut().unwrap() ^= 1;
        assert_eq!(dndk_open(&mkey, &broken, maad.as_bytes()).err().unwrap().0, "DNDK commitment");
    }

    #[test]
    fn range_gone_thread_and_nulls() {
        // A thread missing from the backup is an empty last page, not an error.
        let gone = json!({ "encrypted_backup": { "mailbox": { "messages_from_selected_threads": [{
            "backup_id": "B1", "encrypted_messages": null, "message_range_info": null, "minos_decryption_keys": null,
            "exception_string": "thread not found", "thread_not_found": true, "should_delete_mailbox": null }] } } });
        let r = parse_range(&gone, "B1").unwrap();
        assert!(r.encrypted_messages.is_empty());
        let info = r.message_range_info.unwrap();
        assert_eq!((info.has_more_before, info.has_more_after), (Some(false), Some(false)));
        // Another refusal stays an error.
        let refused = json!({ "encrypted_backup": { "mailbox": { "messages_from_selected_threads": [{
            "backup_id": "B1", "exception_string": "nope", "thread_not_found": false }] } } });
        assert!(parse_range(&refused, "B1").is_err());
        // Null supplementals, tags and attachments read as empty lists.
        let viewer = json!({ "encrypted_backup": { "mailbox": { "messages_from_selected_threads": [{
            "backup_id": "B1",
            "message_range_info": { "has_more_before": false, "has_more_after": false },
            "encrypted_messages": [{ "otid": "m1", "attachment_data": null, "protobuf_stanzas": {
                "supplemental_protobufs": null, "supplemental_protobufs_v2": null, "message_tags": null } }] }] } } });
        let r = parse_range(&viewer, "B1").unwrap();
        let st = r.encrypted_messages[0].as_ref().unwrap().protobuf_stanzas.as_ref().unwrap();
        assert!(st.supplemental_protobufs.is_empty() && st.supplemental_protobufs_v2.is_empty() && st.message_tags.is_empty());
    }

    #[test]
    fn minos_v1_gcm() {
        let mek = { let mut k = vec![1u8]; k.extend([0x21u8; 16]); k };
        let identity = [0x22u8; 32];
        let transport_pk = { let mut k = vec![4u8]; k.extend(x25519_public(&identity)); k };
        let meta = MinosMeta { mek_id: &[1; 12], message_id: "5", thread_id: "9", timestamp: 42 };
        let (info, aad) = minos_message_context(&meta, 1, &transport_pk);
        assert_eq!(info, "minos.kdf.mek.sender_key");
        let key = minos_kdf(&mek, &info, 16);
        let mut ct = vec![0x23u8; 12];
        ct.extend(gcm_seal(&key, &[0x23; 12], b"pt", aad.as_bytes()));
        let mut signed = b"minos.unstructured_signature.message:".to_vec();
        signed.extend_from_slice(&ct);
        let sig = { let mut s = vec![4u8]; s.extend(xeddsa_sign(&identity, &signed).unwrap()); s };
        let stanza = MinosProtobuf { encrypted_protobuf: ct, transport_sender_signing_pk: transport_pk, transport_sender_message_signature: sig, message_encryption_version: 1, ..Default::default() };
        assert_eq!(&decrypt_minos_message(&meta, &stanza, &mek).unwrap()[..], b"pt");
        let mut wrong = stanza.clone();
        wrong.transport_sender_message_signature[10] ^= 1;
        assert!(decrypt_minos_message(&meta, &wrong, &mek).is_err());
    }
}
