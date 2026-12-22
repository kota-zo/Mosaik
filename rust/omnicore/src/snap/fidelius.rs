//! Native Rust Fidelius E2EE (EEL) for Snapchat Web without any WebView.
//!
//! Registers a persistent P-256 Fidelius web identity key with Snapchat's
//! `FideliusIdentityService/InitializeWebKey`, decrypts `EelEncryption` (arm 5) envelopes using
//! Snapchat Web's exact `EelEncryptionStrategy` (P-256 ECDH + HKDF-SHA256 with 2-byte big-endian
//! length-prefixed 7-part info + AES-128-GCM key unwrap and content decryption), and requests
//! re-encryption (`AddEelReEncryptionInit`) for messages sent before registration.

use super::kraken::GroupKeys;
use super::wire::{Fields, Value, WireResult, bytes, only, packet, put_bytes, put_id, put_num};
use aes_gcm::{Aes128Gcm, KeyInit, aead::Aead};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use p256::{
    PublicKey, SecretKey,
    ecdh::diffie_hellman,
    elliptic_curve::sec1::ToEncodedPoint,
    pkcs8::EncodePrivateKey,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Static 32-byte HKDF salt of Snapchat Web's `EelEncryptionStrategy`.
const EEL_SALT: [u8; 32] = [
    0x81, 0xfa, 0xfb, 0x78, 0xda, 0xc6, 0xc6, 0x18, 0xff, 0xa0, 0xaa, 0x0c, 0x0b, 0x70, 0x98, 0xc0,
    0x29, 0xe7, 0x9e, 0x0f, 0x64, 0xfa, 0x58, 0x98, 0x6f, 0x9c, 0x30, 0xa1, 0x8a, 0xea, 0x7a, 0xed,
];

const KEY_VERSION: u64 = 10;

/// Why a message encrypted for devices (EEL) can't be opened here. Counted (never logged one
/// by one, nor anything of the message) so a sync's log says which case it is: a message not
/// encrypted for this device's key waits for the phone to encrypt it again (or another session
/// holds the account's web key); one encrypted for it that still doesn't open is a fault here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EelMiss {
    /// No Fidelius key on this device (it could not be read or made).
    NoKeyHere = 0,
    /// The message's keys or parameters are missing or not of the expected shape.
    Malformed = 1,
    /// None of the message's keys is for this device's key.
    NotForUs = 2,
    /// A key for this device's key is there, but it doesn't open the message.
    OursNotOpened = 3,
}

static MISSES: [std::sync::atomic::AtomicUsize; 4] = [const { std::sync::atomic::AtomicUsize::new(0) }; 4];

/// Counts one message that could not be opened, by its reason.
pub(crate) fn note_miss(miss: EelMiss) {
    MISSES[miss as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// The messages counted since the last call, by reason (`EelMiss` order), and starts again.
pub(crate) fn take_misses() -> [usize; 4] {
    std::array::from_fn(|i| MISSES[i].swap(0, std::sync::atomic::Ordering::Relaxed))
}

/// One log line for the messages that could not be opened since the last one (none: nothing).
pub(crate) fn log_misses(context: &str) {
    let [none_here, malformed, not_for_us, not_opened] = take_misses();
    let total = none_here + malformed + not_for_us + not_opened;
    if total > 0 {
        log::info!(
            "snapchat fidelius ({context}): {total} message(s) not readable here: {not_for_us} not encrypted for this device's key, \
             {not_opened} encrypted for it but not opened, {malformed} without usable keys, {none_here} with no key on this device",
        );
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredIdentity {
    secret_b64: String,
    rwk_b64: String,
    version: u64,
    #[serde(default)]
    registered_at_ms: i64,
    /// Each group's current epoch: group ID (base64), number.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    group_epochs: Vec<(String, u32)>,
    /// The epochs' keys: group ID, number, key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    group_keys: Vec<(String, u32, String)>,
}

#[derive(Clone)]
pub(crate) struct FideliusIdentity {
    pub(super) secret: SecretKey,
    pub_uncompressed: Vec<u8>,
    pub(super) pub_compressed: Vec<u8>,
    rwk: Vec<u8>,
    key_pair_id: Vec<u8>,
    key_id_compressed: [u8; 5],
    key_id_uncompressed: [u8; 5],
    version: u64,
    pub(crate) registered_at_ms: i64,
    /// What this device was given to read group chats, the same for every copy of the identity.
    pub(super) groups: Arc<Mutex<GroupKeys>>,
}

impl FideliusIdentity {
    /// Generates a new persistent P-256 identity keypair + root wrapping key (RWK).
    pub(crate) fn generate() -> Result<Self, &'static str> {
        let mut raw_secret = [0u8; 32];
        let mut rwk = [0u8; 16];
        getrandom::getrandom(&mut raw_secret).map_err(|_| "fidelius rng failed")?;
        getrandom::getrandom(&mut rwk).map_err(|_| "fidelius rwk rng failed")?;
        let secret = SecretKey::from_slice(&raw_secret).map_err(|_| "invalid P-256 secret")?;
        Self::from_parts(secret, rwk.to_vec(), KEY_VERSION, 0)
    }

    fn from_parts(secret: SecretKey, rwk: Vec<u8>, version: u64, registered_at_ms: i64) -> Result<Self, &'static str> {
        let public = secret.public_key();
        let pub_uncompressed = public.to_encoded_point(false).as_bytes().to_vec();
        let pub_compressed = public.to_encoded_point(true).as_bytes().to_vec();
        let pkcs8 = secret
            .to_pkcs8_der()
            .map_err(|_| "fidelius pkcs8 encode failed")?;
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&rwk).map_err(|_| "fidelius hmac init failed")?;
        mac.update(pkcs8.as_bytes());
        let key_pair_id = mac.finalize().into_bytes().to_vec();
        let hc = Sha256::digest(&pub_compressed);
        let hu = Sha256::digest(&pub_uncompressed);
        let mut key_id_compressed = [0u8; 5];
        let mut key_id_uncompressed = [0u8; 5];
        key_id_compressed.copy_from_slice(&hc[..5]);
        key_id_uncompressed.copy_from_slice(&hu[..5]);
        Ok(Self {
            secret,
            pub_uncompressed,
            pub_compressed,
            rwk,
            key_pair_id,
            key_id_compressed,
            key_id_uncompressed,
            version,
            registered_at_ms,
            groups: Default::default(),
        })
    }

    /// Loads an existing identity from disk or creates and saves a new one (0600 permissions).
    /// A file that can't be read now (an I/O error) is an error, never replaced: the identity
    /// decrypts what was sent to its key. A file that is there but can't be parsed is moved
    /// aside (`.bad-<ms>`, kept) before a new identity is made. A new identity that can't be
    /// saved is an error too, so a different key isn't registered at each start.
    pub(crate) fn load_or_create(path: &Path) -> Result<Self, &'static str> {
        match crate::at_rest::read_file(path) {
            Ok(raw) => {
                if let Some(id) = Self::parse(&raw) {
                    return Ok(id);
                }
                let aside = path.with_extension(format!("bad-{}", crate::inbox::now_ms()));
                if std::fs::rename(path, &aside).is_err() {
                    log::error!("snapchat: the Fidelius identity can't be read and can't be moved aside; left as it is");
                    return Err("Snapchat encryption identity unreadable");
                }
                log::error!("snapchat: the Fidelius identity could not be read; kept aside as {}", aside.display());
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                log::error!("snapchat: the Fidelius identity can't be read now ({:?}); not replaced", e.kind());
                return Err("Snapchat encryption identity unreadable");
            }
        }
        let id = Self::generate()?;
        if let Err(e) = id.save(path) {
            log::error!("snapchat: a new Fidelius identity could not be saved ({:?})", e.kind());
            return Err("Snapchat encryption identity could not be saved");
        }
        Ok(id)
    }

    fn parse(raw: &[u8]) -> Option<Self> {
        let st = serde_json::from_slice::<StoredIdentity>(raw).ok()?;
        let (sec_bytes, rwk) = (B64.decode(&st.secret_b64).ok()?, B64.decode(&st.rwk_b64).ok()?);
        let secret = SecretKey::from_slice(&sec_bytes).ok()?;
        let id = Self::from_parts(secret, rwk, st.version.max(9), st.registered_at_ms).ok()?;
        let bytes16 = |b64: &str| -> Option<[u8; 16]> { B64.decode(b64).ok()?.try_into().ok() };
        *id.groups.lock().unwrap() = GroupKeys {
            current: st.group_epochs.iter().filter_map(|(g, n)| Some((bytes16(g)?, *n))).collect(),
            keys: st
                .group_keys
                .iter()
                .filter_map(|(g, n, key)| Some(((bytes16(g)?, *n), bytes16(key)?)))
                .collect(),
        };
        Some(id)
    }

    pub(crate) fn save(&self, path: &Path) -> std::io::Result<()> {
        let groups = self.groups.lock().unwrap().clone();
        let stored = StoredIdentity {
            secret_b64: B64.encode(self.secret.to_bytes()),
            rwk_b64: B64.encode(&self.rwk),
            version: self.version,
            registered_at_ms: self.registered_at_ms,
            group_epochs: groups.current.iter().map(|(g, n)| (B64.encode(g), *n)).collect(),
            group_keys: groups.keys.iter().map(|((g, n), key)| (B64.encode(g), *n, B64.encode(key))).collect(),
        };
        // Sealed with the device's data key, if any (at_rest.rs).
        crate::at_rest::write_file(path, &serde_json::to_vec(&stored)?)
    }

    /// Snapchat Web's 5-byte device key ID is `SHA-256(pub_uncompressed)[..5]`.
    pub(crate) fn primary_key_id(&self) -> &[u8; 5] {
        &self.key_id_uncompressed
    }

    pub(crate) fn matches_key_id(&self, kid: &[u8]) -> bool {
        kid == self.key_id_uncompressed || kid == self.key_id_compressed
    }

    /// The secret shared with another device's key, then both public keys (theirs, ours) in full.
    pub(super) fn shared_with(&self, theirs: &[u8]) -> Option<([u8; 32], Vec<u8>, Vec<u8>)> {
        let theirs = PublicKey::from_sec1_bytes(theirs).ok()?;
        let shared = diffie_hellman(self.secret.to_nonzero_scalar(), theirs.as_affine());
        let theirs = theirs.to_encoded_point(false).as_bytes().to_vec();
        Some(((*shared.raw_secret_bytes()).into(), theirs, self.pub_uncompressed.clone()))
    }

    /// Builds `FideliusIdentityService/InitializeWebKey` gRPC-Web request.
    pub(crate) fn init_web_key_request(&self) -> WireResult<Vec<u8>> {
        let mut tentative = Vec::new();
        put_bytes(&mut tentative, 1, &self.pub_uncompressed);
        put_bytes(&mut tentative, 2, &self.key_pair_id);
        put_bytes(&mut tentative, 3, &self.rwk);
        put_num(&mut tentative, 4, self.version);

        let mut req = Vec::new();
        if self.registered_at_ms > 0 {
            put_bytes(&mut req, 1, &self.key_pair_id);
        }
        put_bytes(&mut req, 2, &tentative);
        packet(req)
    }

    /// Decrypts an `EelEncryption` (arm 5) envelope using this device's P-256 key and
    /// `DeliveryDestination.f99.f5` (`EelDestinationEncryption`).
    ///
    /// Interoperates with Snapchat Web's `EelEncryptionStrategy` decryption.
    pub(crate) fn decrypt_eel(
        &self,
        eel_params: &[u8],
        destination: &[u8],
        sender_uid: &[u8],
        recipient_uid: &[u8],
        ciphertext: &[u8],
    ) -> Result<Vec<u8>, EelMiss> {
        self.open_eel(eel_params, destination, sender_uid, recipient_uid, ciphertext).map(|(plain, _)| plain)
    }

    /// [Self::decrypt_eel], with the message's own key: saving the message in the chat gives it
    /// to Snapchat (see `chat_text::save_encryption`).
    pub(crate) fn open_eel(
        &self,
        eel_params: &[u8],
        destination: &[u8],
        sender_uid: &[u8],
        recipient_uid: &[u8],
        ciphertext: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), EelMiss> {
        use EelMiss::Malformed;
        if ciphertext.len() < 16 || recipient_uid.len() != 16 {
            return Err(Malformed);
        }
        let cek_iv: [u8; 12] = bytes(eel_params, 1).ok().flatten().ok_or(Malformed)?.try_into().map_err(|_| Malformed)?;
        let nonce = bytes(eel_params, 2).ok().flatten().ok_or(Malformed)?;
        if nonce.is_empty() {
            return Err(Malformed);
        }
        let sender_pub = bytes(eel_params, 3).ok().flatten().unwrap_or_default();
        let sender_ver = match only(eel_params, 4).ok().flatten() {
            Some(Value::Varint(v)) => v as u32,
            _ => 0,
        };

        // Extract `EelDestinationEncryption` from destination.f99 (EncryptionInfo) -> f5.
        let enc_info = bytes(destination, 99).ok().flatten().ok_or(Malformed)?;
        let eel_dest = bytes(enc_info, 5).ok().flatten().ok_or(Malformed)?;

        // Collect all (encryptor_uid, encryptor_pubkey, encryptor_version, kid, recipient_version, cek_ct) tuples.
        struct Candidate<'a> {
            enc_uid: &'a [u8],
            enc_pub: &'a [u8],
            enc_ver: u32,
            kid: &'a [u8],
            rec_ver: u32,
            cek_ct: &'a [u8],
            is_override: bool,
        }
        let mut candidates: Vec<Candidate<'_>> = Vec::new();
        for f in Fields::new(eel_dest).flatten() {
            match f {
                // Direct `EelDeviceEncryption` entries encrypted by the original sender.
                (1, Value::Bytes(dev)) if !sender_pub.is_empty() && sender_ver > 0 && sender_uid.len() == 16 => {
                    if let Some((kid, rec_ver, cek_ct)) = parse_device_enc(dev) {
                        candidates.push(Candidate {
                            enc_uid: sender_uid,
                            enc_pub: sender_pub,
                            enc_ver: sender_ver,
                            kid,
                            rec_ver,
                            cek_ct,
                            is_override: false,
                        });
                    }
                }
                // `OverrideEncryptorInfo` (re-encrypted by another device, e.g. the user's phone):
                // f1 = encryptor_public_key (33B), f2 = encryptor_version (u32),
                // f3 = repeated EelDeviceEncryption, f4 = UUID { f1: override_encryptor_user_id (16B) }.
                (2, Value::Bytes(ovr)) => {
                    let enc_pub = bytes(ovr, 1).ok().flatten().unwrap_or(sender_pub);
                    let enc_ver = match only(ovr, 2).ok().flatten() {
                        Some(Value::Varint(v)) if v > 0 => v as u32,
                        _ => sender_ver,
                    };
                    let ovr_uid = bytes(ovr, 4)
                        .ok()
                        .flatten()
                        .and_then(|u| bytes(u, 1).ok().flatten())
                        .filter(|u| u.len() == 16)
                        .unwrap_or(sender_uid);
                    if enc_pub.is_empty() || enc_ver == 0 || ovr_uid.len() != 16 {
                        continue;
                    }
                    for of in Fields::new(ovr).flatten() {
                        if let (3, Value::Bytes(dev)) = of
                            && let Some((kid, rec_ver, cek_ct)) = parse_device_enc(dev)
                        {
                            candidates.push(Candidate {
                                enc_uid: ovr_uid,
                                enc_pub,
                                enc_ver,
                                kid,
                                rec_ver,
                                cek_ct,
                                is_override: true,
                            });
                        }
                    }
                }
                _ => {}
            }
        }

        let mut matched = 0usize;
        for c in &candidates {
            if !self.matches_key_id(c.kid) {
                continue;
            }
            matched += 1;
            if let Some((plain, cek)) = self.unwrap_and_decrypt(
                c.enc_uid,
                c.enc_pub,
                c.enc_ver,
                recipient_uid,
                c.rec_ver,
                nonce,
                &cek_iv,
                c.cek_ct,
                ciphertext,
            ) {
                static OK_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                let n = OK_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                if n <= 5 || n.is_multiple_of(50) {
                    log::info!(
                        "snapchat fidelius: decrypted EEL message #{n} ({} B, override={})",
                        plain.len(),
                        c.is_override,
                    );
                }
                return Ok((plain, cek));
            }
        }

        // Compact diagnostic without any secret material.
        static SEEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        if SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 20 {
            let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
            let kids: Vec<String> = candidates.iter().map(|c| format!("{}v{}", hex(c.kid), c.rec_ver)).collect();
            let overrides = Fields::new(eel_dest).flatten().filter(|f| f.0 == 2).count();
            log::info!(
                "snapchat fidelius: not decrypted; ours {} (v{}), {} entries [{}], {} re-encryptions, ours present {}",
                hex(self.primary_key_id()), self.version, candidates.len(), kids.join(" "), overrides, matched,
            );
        }
        Err(if matched > 0 { EelMiss::OursNotOpened } else { EelMiss::NotForUs })
    }

    #[allow(clippy::too_many_arguments)]
    fn unwrap_and_decrypt(
        &self,
        enc_uid: &[u8],
        enc_pub_bytes: &[u8],
        enc_ver: u32,
        rec_uid: &[u8],
        rec_ver: u32,
        nonce: &[u8],
        cek_iv: &[u8; 12],
        cek_ct: &[u8],
        ciphertext: &[u8],
    ) -> Option<(Vec<u8>, Vec<u8>)> {
        if enc_uid.len() != 16 || rec_uid.len() != 16 || enc_ver == 0 || rec_ver == 0 || cek_ct.len() < 32 {
            return None;
        }
        let enc_pub = PublicKey::from_sec1_bytes(enc_pub_bytes).ok()?;
        let enc_pub_uncompressed = enc_pub.to_encoded_point(false);
        let enc_pub_u = enc_pub_uncompressed.as_bytes();
        if enc_pub_u.len() != 65 || self.pub_uncompressed.len() != 65 {
            return None;
        }
        let shared = diffie_hellman(self.secret.to_nonzero_scalar(), enc_pub.as_affine());
        let (wk, wk_iv) = eel_derive_wrapping_key_and_iv(
            shared.raw_secret_bytes().as_slice(),
            enc_uid,
            rec_uid,
            enc_pub_u,
            enc_ver,
            &self.pub_uncompressed,
            rec_ver,
            nonce,
        )?;
        let wk_cipher = Aes128Gcm::new_from_slice(&wk).ok()?;
        let cek = wk_cipher.decrypt((&wk_iv).into(), cek_ct).ok()?;
        let cek_cipher = Aes128Gcm::new_from_slice(&cek).ok()?;
        let plain = cek_cipher.decrypt(cek_iv.into(), ciphertext).ok()?;
        Some((plain, cek))
    }
}

/// A device of an account that reads messages encrypted for devices: its public key (65 bytes,
/// uncompressed), checked when it is read, and the version of its key.
#[derive(Clone)]
pub(crate) struct DeviceKey {
    public: PublicKey,
    uncompressed: Vec<u8>,
    version: u32,
}

impl DeviceKey {
    pub(super) fn key_id(&self) -> [u8; 5] {
        let mut id = [0u8; 5];
        id.copy_from_slice(&Sha256::digest(&self.uncompressed)[..5]);
        id
    }
}

/// The devices of each friend, and of the account itself (Snapchat lists it among them).
/// `None`: one of the person's keys can't be used, so nothing is encrypted for them, since that
/// device could not open it.
pub(crate) type FriendKeys = HashMap<[u8; 16], Option<Vec<DeviceKey>>>;

/// `AtlasGw/SyncFriendData` for the whole list, as Snapchat Web asks for it at each start.
pub(crate) fn friend_keys_request() -> WireResult<Vec<u8>> {
    let mut body = Vec::new();
    put_bytes(&mut body, 5, &[]); // outgoingSyncRequest, without a token of an earlier answer
    packet(body)
}

/// The friends' keys in the answer: `1: {2: [{1: user id, 15: [{1: public key, 2: version}]}]}`.
pub(crate) fn friend_keys(grpc_web: &[u8]) -> WireResult<FriendKeys> {
    let list = bytes(super::wire::unary(grpc_web)?, 1)?.ok_or("missing Snapchat friend list")?;
    let mut out = FriendKeys::new();
    for field in Fields::new(list) {
        let (2, Value::Bytes(friend)) = field? else { continue };
        let (mut id, mut devices) = (None, Some(Vec::new()));
        for item in Fields::new(friend) {
            match item? {
                (1, Value::Bytes(halves)) => id = user_id(halves),
                (15, Value::Bytes(device)) => {
                    devices = match (devices, device_key(device)) {
                        (Some(mut all), Some(key)) => {
                            all.push(key);
                            Some(all)
                        }
                        _ => None,
                    }
                }
                _ => {}
            }
        }
        if let Some(id) = id {
            out.insert(id, devices);
        }
    }
    Ok(out)
}

/// Whether the account's devices still include this key; `None` when the list doesn't say.
/// Several sessions keep a key each: another one's registration doesn't take ours away.
pub(crate) fn has_key(keys: &FriendKeys, me: &[u8; 16], id: &FideliusIdentity) -> Option<bool> {
    let devices = keys.get(me)?.as_ref().filter(|d| !d.is_empty())?;
    Some(devices.iter().any(|d| d.uncompressed == id.pub_uncompressed))
}

/// A user ID given as its two halves, `{1: fixed64, 2: fixed64}`.
pub(super) fn user_id(halves: &[u8]) -> Option<[u8; 16]> {
    let half = |n| match only(halves, n) {
        Ok(Some(Value::Fixed(b))) => <[u8; 8]>::try_from(b).ok().map(|b| u64::from_le_bytes(b).to_be_bytes()),
        _ => None,
    };
    let mut id = [0u8; 16];
    id[..8].copy_from_slice(&half(1)?);
    id[8..].copy_from_slice(&half(2)?);
    Some(id)
}

/// Only the keys this encryption was seen with: an uncompressed P-256 point, version 10.
fn device_key(device: &[u8]) -> Option<DeviceKey> {
    let uncompressed = bytes(device, 1).ok()??;
    let Some(Value::Varint(KEY_VERSION)) = only(device, 2).ok()? else { return None };
    if uncompressed.len() != 65 {
        return None;
    }
    let public = PublicKey::from_sec1_bytes(uncompressed).ok()?;
    Some(DeviceKey { public, uncompressed: uncompressed.to_vec(), version: KEY_VERSION as u32 })
}

/// Who a message of a one-to-one chat is encrypted for: every device of the other person, then
/// every device of the account, this one included.
pub(crate) struct Recipients {
    from: FideliusIdentity,
    me: [u8; 16],
    devices: Vec<([u8; 16], DeviceKey)>,
}

/// What the message says once encrypted.
pub(crate) struct Sealed {
    /// `EnvelopeEncryption` (envelope field 3).
    pub encryption: Vec<u8>,
    /// The destination's field 99: the message's key, wrapped for each device.
    pub keys: Vec<u8>,
    pub contents: Vec<u8>,
}

/// What a message is encrypted for.
pub(crate) trait Seal: Send + Sync {
    fn seal(&self, contents: &[u8]) -> WireResult<Sealed>;
}

impl Sealed {
    /// Contents sent in clear.
    pub(crate) fn clear(contents: Vec<u8>) -> Self {
        Self { encryption: vec![0x0a, 0], keys: vec![0x1a, 0], contents } // {1: {}} and {3: {}}
    }
}

impl Recipients {
    /// Fails, for a reason fit for a log, unless every device of both people can open it.
    pub(crate) fn new(from: FideliusIdentity, me: [u8; 16], peer: [u8; 16], keys: &FriendKeys) -> Result<Self, &'static str> {
        let of = |who: &[u8; 16], none: &'static str| match keys.get(who) {
            Some(Some(devices)) if !devices.is_empty() => Ok(devices.clone()),
            Some(None) => Err("a device's key can't be used"),
            _ => Err(none),
        };
        if me == peer {
            return Err("a chat with oneself");
        }
        if from.version != KEY_VERSION {
            return Err("this device's key is of another version");
        }
        let theirs = of(&peer, "no key for the other person")?;
        let ours = of(&me, "no key for our own devices")?;
        if !ours.iter().any(|d| d.uncompressed == from.pub_uncompressed) {
            return Err("this device's key isn't the one Snapchat has");
        }
        let devices = theirs.into_iter().map(|d| (peer, d)).chain(ours.into_iter().map(|d| (me, d))).collect();
        Ok(Self { from, me, devices })
    }
}

impl Seal for Recipients {
    /// Encrypts the contents under a key of their own, wrapped for each device: what
    /// [FideliusIdentity::open_eel] opens.
    fn seal(&self, contents: &[u8]) -> WireResult<Sealed> {
        const FAILED: &str = "Snapchat message encryption failed";
        let (mut key, mut iv, mut nonce) = ([0u8; 16], [0u8; 12], [0u8; 16]);
        for part in [&mut key[..], &mut iv[..], &mut nonce[..]] {
            getrandom::getrandom(part).map_err(|_| FAILED)?;
        }
        let sealed = Aes128Gcm::new_from_slice(&key).map_err(|_| FAILED)?.encrypt((&iv).into(), contents).map_err(|_| FAILED)?;

        let mut eel = Vec::new();
        put_bytes(&mut eel, 1, &iv);
        put_bytes(&mut eel, 2, &nonce);
        put_bytes(&mut eel, 3, &self.from.pub_compressed);
        put_num(&mut eel, 4, self.from.version);
        let mut encryption = Vec::new();
        put_bytes(&mut encryption, 5, &eel);

        let mut wrapped = Vec::new();
        for (owner, device) in &self.devices {
            let shared = diffie_hellman(self.from.secret.to_nonzero_scalar(), device.public.as_affine());
            let (wk, wk_iv) = eel_derive_wrapping_key_and_iv(
                shared.raw_secret_bytes().as_slice(),
                &self.me,
                owner,
                &self.from.pub_uncompressed,
                self.from.version as u32,
                &device.uncompressed,
                device.version,
                &nonce,
            )
            .ok_or(FAILED)?;
            let for_device = Aes128Gcm::new_from_slice(&wk).map_err(|_| FAILED)?.encrypt((&wk_iv).into(), &key[..]).map_err(|_| FAILED)?;
            let mut entry = Vec::new();
            put_bytes(&mut entry, 1, &device.key_id());
            put_num(&mut entry, 2, u64::from(device.version));
            put_bytes(&mut entry, 3, &for_device);
            put_bytes(&mut wrapped, 1, &entry);
        }
        let mut keys = Vec::new();
        put_bytes(&mut keys, 5, &wrapped);
        Ok(Sealed { encryption, keys, contents: sealed })
    }
}

fn append_len_prefixed(out: &mut Vec<u8>, data: &[u8]) {
    let len = data.len() as u16;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(data);
}

/// HKDF-SHA256 wrapping key + IV derivation, as Snapchat Web does it.
/// Produces 28 bytes: `wk = out[0..16]` (AES-128-GCM key), `wk_iv = out[16..28]` (12B GCM IV).
#[allow(clippy::too_many_arguments)]
fn eel_derive_wrapping_key_and_iv(
    shared_x: &[u8],
    enc_uid: &[u8],
    rec_uid: &[u8],
    enc_pub_uncompressed: &[u8],
    enc_ver: u32,
    rec_pub_uncompressed: &[u8],
    rec_ver: u32,
    nonce: &[u8],
) -> Option<([u8; 16], [u8; 12])> {
    let mut info = Vec::with_capacity(200);
    append_len_prefixed(&mut info, enc_uid);
    append_len_prefixed(&mut info, rec_uid);
    append_len_prefixed(&mut info, enc_pub_uncompressed);
    append_len_prefixed(&mut info, &enc_ver.to_be_bytes());
    append_len_prefixed(&mut info, rec_pub_uncompressed);
    append_len_prefixed(&mut info, &rec_ver.to_be_bytes());
    append_len_prefixed(&mut info, nonce);

    let hk = Hkdf::<Sha256>::new(Some(&EEL_SALT), shared_x);
    let mut okm = [0u8; 28];
    hk.expand(&info, &mut okm).ok()?;
    let mut wk = [0u8; 16];
    let mut wk_iv = [0u8; 12];
    wk.copy_from_slice(&okm[..16]);
    wk_iv.copy_from_slice(&okm[16..28]);
    Some((wk, wk_iv))
}

fn parse_device_enc(dev: &[u8]) -> Option<(&[u8], u32, &[u8])> {
    let kid = bytes(dev, 1).ok().flatten()?;
    let ver = match only(dev, 2).ok().flatten() {
        Some(Value::Varint(v)) => v as u32,
        _ => 0,
    };
    let ct = bytes(dev, 3).ok().flatten()?;
    Some((kid, ver, ct))
}

/// Builds `UpdateContentMessage` with `AddEelReEncryptionInit` (UpdateAction field 18) so Snapchat
/// notifies the sender / user's phone to re-encrypt a message for our 5-byte `key_id`.
#[allow(dead_code)]
pub(crate) fn reencryption_init_request(
    sender: &str,
    conversation: &str,
    version: i64,
    message_id: i64,
    resolution: u64,
    now_ms: i64,
    key_id: &[u8; 5],
) -> WireResult<Vec<u8>> {
    let mut init = Vec::new();
    put_bytes(&mut init, 1, key_id);

    let mut action = Vec::new();
    put_id(&mut action, 1, sender)?;
    put_num(&mut action, 2, message_id as u64);
    put_id(&mut action, 3, conversation)?;
    put_num(&mut action, 14, now_ms.max(1) as u64);
    put_bytes(&mut action, 18, &init); // UpdateAction.addEelReEncryptionInit

    let mut body = Vec::new();
    put_num(&mut body, 1, resolution);
    if version > 0 {
        put_num(&mut body, 2, version as u64);
    }
    put_bytes(&mut body, 3, &action);
    put_id(&mut body, 4, sender)?;
    packet(body)
}

fn push_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 128 {
        out.push((value as u8) | 128);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Builds `MessagingCoreService/BatchUpdateContentMessages` (exact Snapchat Web batch EEL
/// re-encryption init request):
/// `f1: { f1: key_id (5B), f2: { f1: UUID(conversation), f2: version, f3: packed_varints(msg_ids) } }`.
pub(crate) fn batch_reencryption_init_request(
    key_id: &[u8; 5],
    conversation: &str,
    version: i64,
    message_ids: &[i64],
) -> WireResult<Vec<u8>> {
    let mut packed_ids = Vec::with_capacity(message_ids.len() * 3);
    for &mid in message_ids {
        if mid > 0 {
            push_varint(&mut packed_ids, mid as u64);
        }
    }
    if packed_ids.is_empty() {
        return Err("no message ids for batch re-encryption");
    }
    let mut conv = Vec::new();
    put_id(&mut conv, 1, conversation)?;
    if version > 0 {
        put_num(&mut conv, 2, version as u64);
    }
    put_bytes(&mut conv, 3, &packed_ids);

    let mut batch = Vec::new();
    put_bytes(&mut batch, 1, key_id);
    put_bytes(&mut batch, 2, &conv);

    let mut req = Vec::new();
    put_bytes(&mut req, 1, &batch);
    packet(req)
}

/// Extracts the new conversation version returned in `BatchUpdateContentMessages` (`f1.f1.f1`), if any.
pub(crate) fn batch_reencryption_new_version(grpc_web: &[u8]) -> Option<i64> {
    if grpc_web.len() < 5 || grpc_web[0] != 0 {
        return None;
    }
    let size = u32::from_be_bytes(grpc_web[1..5].try_into().ok()?) as usize;
    let payload = grpc_web.get(5..5 + size)?;
    let r1 = bytes(payload, 1).ok().flatten()?;
    let delta = bytes(r1, 1).ok().flatten()?;
    match only(delta, 1).ok().flatten() {
        Some(Value::Varint(v)) if v > 0 => i64::try_from(v).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_unreadable_identity_is_kept_aside_not_overwritten() {
        let dir = std::env::temp_dir().join(format!("omni-fidelius-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fidelius.json");
        // Missing: made and saved; read back the same.
        let a = super::FideliusIdentity::load_or_create(&path).unwrap();
        let b = super::FideliusIdentity::load_or_create(&path).unwrap();
        assert_eq!(a.primary_key_id(), b.primary_key_id());
        // Damaged: moved aside with its bytes, and a new one made.
        std::fs::write(&path, b"{not json").unwrap();
        let c = super::FideliusIdentity::load_or_create(&path).unwrap();
        assert_ne!(a.primary_key_id(), c.primary_key_id());
        let kept: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".bad-")).collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read(kept[0].path()).unwrap(), b"{not json");
        // Not readable as a file (a folder in its place): an error, nothing replaced.
        let odd = dir.join("odd.json");
        std::fs::create_dir_all(&odd).unwrap();
        assert!(super::FideliusIdentity::load_or_create(&odd).is_err());
        assert!(odd.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn primary_key_id_matches_uncompressed_sha256_prefix() {
        let id = FideliusIdentity::generate().unwrap();
        let digest = Sha256::digest(&id.pub_uncompressed);
        assert_eq!(id.primary_key_id(), &digest[..5]);
    }

    #[test]
    fn round_trips_eel_direct_and_override_encryptor() {
        let sender = FideliusIdentity::generate().unwrap();
        let phone = FideliusIdentity::generate().unwrap();
        let recipient = FideliusIdentity::generate().unwrap();
        let sender_uid = [0x11u8; 16];
        let recipient_uid = [0x22u8; 16];
        let nonce = [0x42u8; 16];
        let cek = [0x33u8; 16];
        let cek_iv = [0x55u8; 12];
        let plaintext = b"\x12\x0c\x0a\x0aSalut snap";

        let content_ct = Aes128Gcm::new_from_slice(&cek)
            .unwrap()
            .encrypt((&cek_iv).into(), plaintext.as_slice())
            .unwrap();

        let mut eel = Vec::new();
        put_bytes(&mut eel, 1, &cek_iv);
        put_bytes(&mut eel, 2, &nonce);
        put_bytes(&mut eel, 3, &sender.pub_compressed);
        put_num(&mut eel, 4, 10);

        // 1) Direct EelDeviceEncryption (arm 5, destination.f99.f5.f1)
        let shared = diffie_hellman(sender.secret.to_nonzero_scalar(), recipient.secret.public_key().as_affine());
        let (wk, wk_iv) = eel_derive_wrapping_key_and_iv(
            shared.raw_secret_bytes().as_slice(),
            &sender_uid,
            &recipient_uid,
            &sender.pub_uncompressed,
            10,
            &recipient.pub_uncompressed,
            10,
            &nonce,
        )
        .unwrap();
        let cek_ct = Aes128Gcm::new_from_slice(&wk)
            .unwrap()
            .encrypt((&wk_iv).into(), cek.as_slice())
            .unwrap();

        let mut dev = Vec::new();
        put_bytes(&mut dev, 1, recipient.primary_key_id());
        put_num(&mut dev, 2, 10);
        put_bytes(&mut dev, 3, &cek_ct);
        let mut eel_dest = Vec::new();
        put_bytes(&mut eel_dest, 1, &dev);
        let mut enc_info = Vec::new();
        put_bytes(&mut enc_info, 5, &eel_dest);
        let mut dest = Vec::new();
        put_bytes(&mut dest, 99, &enc_info);

        let dec = recipient
            .decrypt_eel(&eel, &dest, &sender_uid, &recipient_uid, &content_ct)
            .expect("must decrypt direct EEL");
        assert_eq!(dec, plaintext);
        // Saved in the chat, it is kept under its own key: `6: {1: IV, 2: key}`.
        let mut mode = Vec::new();
        put_bytes(&mut mode, 5, &eel);
        let mut envelope = Vec::new();
        put_bytes(&mut envelope, 3, &mode);
        put_bytes(&mut envelope, 4, &content_ct);
        let saved = super::super::chat_text::save_encryption(&envelope, &dest, &sender_uid, &recipient_uid, Some(&recipient)).unwrap();
        let shared_key = bytes(&saved, 6).unwrap().unwrap();
        assert_eq!((bytes(shared_key, 1), bytes(shared_key, 2)), (Ok(Some(&cek_iv[..])), Ok(Some(&cek[..]))));
        assert!(super::super::chat_text::save_encryption(&envelope, &dest, &sender_uid, &recipient_uid, Some(&phone)).is_err());
        // Wrong sender or recipient UID must fail authentication: a key for this device that
        // doesn't open the message, told apart from a message for another device's key.
        assert_eq!(recipient.decrypt_eel(&eel, &dest, &[0x99u8; 16], &recipient_uid, &content_ct), Err(EelMiss::OursNotOpened));
        assert_eq!(recipient.decrypt_eel(&eel, &dest, &sender_uid, &[0x99u8; 16], &content_ct), Err(EelMiss::OursNotOpened));
        assert_eq!(phone.decrypt_eel(&eel, &dest, &sender_uid, &recipient_uid, &content_ct), Err(EelMiss::NotForUs));
        assert_eq!(recipient.decrypt_eel(&eel, &[], &sender_uid, &recipient_uid, &content_ct), Err(EelMiss::Malformed));
        assert_eq!(recipient.decrypt_eel(&eel[..14], &dest, &sender_uid, &recipient_uid, &content_ct), Err(EelMiss::Malformed));

        // 2) OverrideEncryptorInfo (re-encrypted by user's own phone, destination.f99.f5.f2)
        let shared_ovr = diffie_hellman(phone.secret.to_nonzero_scalar(), recipient.secret.public_key().as_affine());
        let (wk_ovr, wk_iv_ovr) = eel_derive_wrapping_key_and_iv(
            shared_ovr.raw_secret_bytes().as_slice(),
            &recipient_uid, // phone belongs to recipient_uid
            &recipient_uid,
            &phone.pub_uncompressed,
            9,
            &recipient.pub_uncompressed,
            10,
            &nonce,
        )
        .unwrap();
        let cek_ct_ovr = Aes128Gcm::new_from_slice(&wk_ovr)
            .unwrap()
            .encrypt((&wk_iv_ovr).into(), cek.as_slice())
            .unwrap();

        let mut dev_ovr = Vec::new();
        put_bytes(&mut dev_ovr, 1, recipient.primary_key_id());
        put_num(&mut dev_ovr, 2, 10);
        put_bytes(&mut dev_ovr, 3, &cek_ct_ovr);
        let mut ovr_uid_msg = Vec::new();
        put_bytes(&mut ovr_uid_msg, 1, &recipient_uid);
        let mut ovr = Vec::new();
        put_bytes(&mut ovr, 1, &phone.pub_compressed);
        put_num(&mut ovr, 2, 9);
        put_bytes(&mut ovr, 3, &dev_ovr);
        put_bytes(&mut ovr, 4, &ovr_uid_msg);
        let mut eel_dest_ovr = Vec::new();
        put_bytes(&mut eel_dest_ovr, 2, &ovr);
        let mut enc_info_ovr = Vec::new();
        put_bytes(&mut enc_info_ovr, 5, &eel_dest_ovr);
        let mut dest_ovr = Vec::new();
        put_bytes(&mut dest_ovr, 99, &enc_info_ovr);

        let dec_ovr = recipient
            .decrypt_eel(&eel, &dest_ovr, &sender_uid, &recipient_uid, &content_ct)
            .expect("must decrypt OverrideEncryptorInfo EEL");
        assert_eq!(dec_ovr, plaintext);
    }

    #[test]
    fn batch_reencryption_init_matches_snapchat_web_wire_format() {
        let kid = [0xa1, 0x1f, 0x21, 0x83, 0x47];
        let conv = "8ada6b11-088e-5def-0000-000000000001";
        let pkt = batch_reencryption_init_request(&kid, conv, 10880, &[3930]).unwrap();
        assert_eq!(pkt[0], 0);
        let len = u32::from_be_bytes(pkt[1..5].try_into().unwrap()) as usize;
        assert_eq!(len, pkt.len() - 5);
        let top = bytes(&pkt[5..], 1).unwrap().unwrap();
        assert_eq!(bytes(top, 1).unwrap().unwrap(), &kid);
        let c = bytes(top, 2).unwrap().unwrap();
        let cid_wrap = bytes(c, 1).unwrap().unwrap();
        assert_eq!(bytes(cid_wrap, 1).unwrap().unwrap().len(), 16);
        assert!(matches!(only(c, 2).unwrap(), Some(Value::Varint(10880))));
        // 3930 = 0x0f5a -> varint: 0xda 0x1e
        assert_eq!(bytes(c, 3).unwrap().unwrap(), &[0xda, 0x1e]);
    }

    const ME: &str = "aabbccdd-0000-4000-8000-000000000001";
    const ANA: &str = "aabbccdd-0000-4000-8000-000000000002";
    const ROOM: &str = "11557799-abcd-43ff-a4ab-010203040506";
    /// A Bolt object, as an upload answers it.
    const FILE: &[u8] = b"\x12\x17\x12\x15abcdefghijklmnopqrstu";

    fn raw(id: &str) -> [u8; 16] {
        super::super::wire::raw_id(id).unwrap()
    }

    /// A friend as `SyncFriendData` lists them: their name (2), then their devices (15).
    fn friend(id: &str, devices: &[(&[u8], u64)]) -> Vec<u8> {
        let mut halves = Vec::new();
        for (tag, half) in [(1u8, &raw(id)[..8]), (2, &raw(id)[8..])] {
            halves.push(tag << 3 | 1); // fixed64
            halves.extend(half.iter().rev());
        }
        let mut out = Vec::new();
        put_bytes(&mut out, 1, &halves);
        put_bytes(&mut out, 2, b"someone");
        for (key, version) in devices {
            let mut device = Vec::new();
            put_bytes(&mut device, 1, key);
            put_num(&mut device, 2, *version);
            put_bytes(&mut out, 15, &device);
        }
        out
    }

    fn friends(list: &[Vec<u8>]) -> FriendKeys {
        let mut all = Vec::new();
        for f in list {
            put_bytes(&mut all, 2, f);
        }
        let mut answer = Vec::new();
        put_bytes(&mut answer, 1, &all);
        let mut packet = packet(answer).unwrap();
        packet.extend_from_slice(b"\x80\0\0\0\x10grpc-status: 0\r\n");
        friend_keys(&packet).unwrap()
    }

    #[test]
    fn a_sent_text_or_snap_opens_on_every_device_of_both_people() {
        use super::super::{chat_text::decode_envelope_with_fidelius, send_ack::text_request, wire::ChatBody};
        use super::super::upload::{MediaKind, media_message_request};
        let [here, our_phone, ana_phone, ana_web, other] = [(); 5].map(|_| FideliusIdentity::generate().unwrap());
        let keys = friends(&[
            friend("aabbccdd-0000-4000-8000-000000000009", &[(&other.pub_uncompressed, 10)]),
            friend(ME, &[(&our_phone.pub_uncompressed, 10), (&here.pub_uncompressed, 10)]),
            friend(ANA, &[(&ana_phone.pub_uncompressed, 10), (&ana_web.pub_uncompressed, 10)]),
        ]);
        let to = Recipients::new(here.clone(), raw(ME), raw(ANA), &keys).ok().unwrap();
        let photo = MediaKind::Snap { is_video: false, has_audio: false, duration_secs: 5, duration_ms: 0, width: 1, height: 1 };
        let text = text_request(ME, ROOM, 42, "Bonjour", 7, [7; 16], Some(3), Some(&to)).unwrap();
        let snap = media_message_request(ME, ROOM, 42, FILE, &[7; 32], &[9; 16], photo, 7, [7; 16], Some(&to)).unwrap();
        for (request, is_text) in [(&text, true), (&snap, false)] {
            let body = super::super::wire::frame(&mut request.as_slice()).unwrap().1;
            let destination = bytes(body, 3).unwrap().unwrap();
            let envelope = bytes(body, 4).unwrap().unwrap();
            // The shape Snapchat Web sends: `5: {iv 12, nonce 16, compressed key 33, 10}`, then per
            // device `{key id 5, 10, wrapped key 32}`, the other person's first.
            let eel = bytes(bytes(envelope, 3).unwrap().unwrap(), 5).unwrap().unwrap();
            assert_eq!([1, 2, 3].map(|n| bytes(eel, n).unwrap().unwrap().len()), [12, 16, 33]);
            assert!(matches!(only(eel, 4), Ok(Some(Value::Varint(10)))));
            let wrapped = bytes(bytes(destination, 99).unwrap().unwrap(), 5).unwrap().unwrap();
            let entries: Vec<_> = Fields::new(wrapped)
                .map(|f| match f.unwrap() {
                    (1, Value::Bytes(d)) => parse_device_enc(d).unwrap(),
                    _ => panic!("only devices"),
                })
                .collect();
            let order = [&ana_phone, &ana_web, &our_phone, &here];
            assert_eq!(entries.iter().map(|e| e.0).collect::<Vec<_>>(), order.map(|d| &d.primary_key_id()[..]));
            assert!(entries.iter().all(|e| e.1 == 10 && e.2.len() == 32));
            // Nothing readable is left in it, and each device opens it as it opens any other.
            assert!(!request.windows(7).any(|w| w == b"Bonjour"));
            for (device, owner) in order.into_iter().zip([ANA, ANA, ME, ME]) {
                match decode_envelope_with_fidelius(envelope, destination, &raw(ME), &raw(owner), Some(device)).unwrap() {
                    Some(ChatBody::Text(t)) => assert!(is_text && t == "Bonjour"),
                    Some(ChatBody::Snap { viewable: true, .. }) => assert!(!is_text),
                    _ => panic!("not opened"),
                }
            }
            let contents = bytes(envelope, 4).unwrap().unwrap();
            assert_eq!(other.decrypt_eel(eel, destination, &raw(ME), &raw(ANA), contents), Err(EelMiss::NotForUs));
        }
        // A key of its own for each message.
        let again = to.seal(b"x").unwrap();
        assert_ne!(again.encryption, to.seal(b"x").unwrap().encryption);
        // A chat's photo stays in clear, saying nothing of encryption, and a voice note too.
        let photo = MediaKind::ChatMedia { is_video: false, width: 1, height: 1, duration_ms: 0 };
        for (kind, said) in [(photo, None), (MediaKind::VoiceNote { duration_ms: 1000 }, Some(&[0x1a, 0][..]))] {
            let request = media_message_request(ME, ROOM, 42, FILE, &[7; 32], &[9; 16], kind, 7, [7; 16], Some(&to)).unwrap();
            let body = super::super::wire::frame(&mut request.as_slice()).unwrap().1;
            assert_eq!(bytes(bytes(body, 3).unwrap().unwrap(), 99).unwrap(), said);
        }
    }

    #[test]
    fn nothing_is_encrypted_unless_every_device_can_open_it() {
        let [here, ana] = [(); 2].map(|_| FideliusIdentity::generate().unwrap());
        let (ours, good): ((&[u8], u64), (&[u8], u64)) = ((&here.pub_uncompressed, 10), (&ana.pub_uncompressed, 10));
        let to = |me: &[(&[u8], u64)], ana: &[(&[u8], u64)]| {
            Recipients::new(here.clone(), raw(ME), raw(ANA), &friends(&[friend(ME, me), friend(ANA, ana)])).err()
        };
        assert_eq!(to(&[ours], &[good]), None);
        // A device with a key that isn't one, is compressed, or is of another version.
        let unusable = Some("a device's key can't be used");
        assert_eq!(to(&[ours], &[good, (&[4; 65], 10)]), unusable);
        assert_eq!(to(&[ours], &[good, (&ana.pub_compressed, 10)]), unusable);
        assert_eq!(to(&[ours], &[good, (&ana.pub_uncompressed, 9)]), unusable);
        assert_eq!(to(&[ours, (&[], 10)], &[good]), unusable);
        // No device of theirs, someone who isn't a friend, no device of ours, another key than
        // this device's, oneself.
        assert_eq!(to(&[ours], &[]), Some("no key for the other person"));
        let alone = friends(&[friend(ME, &[ours])]);
        assert_eq!(Recipients::new(here.clone(), raw(ME), raw(ANA), &alone).err(), Some("no key for the other person"));
        assert_eq!(to(&[], &[good]), Some("no key for our own devices"));
        assert_eq!(to(&[good], &[good]), Some("this device's key isn't the one Snapchat has"));
        assert_eq!(Recipients::new(here.clone(), raw(ME), raw(ME), &alone).err(), Some("a chat with oneself"));
        assert_eq!(friend_keys_request().unwrap(), [0, 0, 0, 0, 2, 0x2a, 0]);
    }

    /// Seen in the captures: a session's key is added beside the others, which stay.
    #[test]
    fn our_key_counts_as_gone_only_when_the_accounts_devices_lack_it() {
        let [here, other] = [(); 2].map(|_| FideliusIdentity::generate().unwrap());
        let listed = |devices: &[(&[u8], u64)]| has_key(&friends(&[friend(ME, devices)]), &raw(ME), &here);
        assert_eq!(listed(&[(&other.pub_uncompressed, 10), (&here.pub_uncompressed, 10)]), Some(true));
        assert_eq!(listed(&[(&other.pub_uncompressed, 10)]), Some(false));
        // No device at all, one that can't be read, or no entry for the account: not known.
        assert_eq!(listed(&[]), None);
        assert_eq!(listed(&[(&other.pub_uncompressed, 9)]), None);
        assert_eq!(has_key(&friends(&[]), &raw(ME), &here), None);
    }
}
