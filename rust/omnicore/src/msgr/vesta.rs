//! Vesta, Meta's HSM fleet for backup PINs: the OPAQUE login that turns the 6-digit PIN into the
//! backup's recovery code (stage 2 of `backup`).
//!
//! The OPAQUE flavour is the one of bytemare's Go libraries of March 2021 (MIT; `opaque`
//! 16a10d18, `voprf` f0af88d2, `cryptotools` f9985b05), which is an early IETF draft, not RFC 9807:
//!
//! - OPRF: ristretto255 / SHA-512, "VOPRF06" context strings, base (non-verifiable) mode;
//! - the OPRF output is stretched with PBKDF2-HMAC-SHA512, 100 000 rounds, the salt being the
//!   ASCII text `OPAQUE_PBKDF2_SALT`, 64 bytes out;
//! - envelope in "base" mode (`mode || nonce || sk ⊕ pad || HMAC tag`), keys by HKDF-SHA512 with
//!   the labels `Pad`, `AuthKey`, `ExportKey`;
//! - 3DH key exchange with TLS-1.3-style labels ("OPAQUE " prefix), KE2 carrying a
//!   length-prefixed encrypted server info.
//!
//! Message sizes: KE1 = 98 bytes, KE2 = 323 bytes + server info, KE3 = 64 bytes. Written here from
//! the library's behaviour; the tests check it against a transcript produced by that library.
//!
//! Each wrong login uses one of the PIN's few attempts, so nothing here is ever tried against
//! Meta's servers blindly: every check that can be made before sending a message is made.

use curve25519_dalek::constants::RISTRETTO_BASEPOINT_POINT;
use curve25519_dalek::ristretto::{CompressedRistretto, RistrettoPoint};
use curve25519_dalek::scalar::Scalar;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256, Sha512};
use zeroize::{Zeroize, Zeroizing};

use super::pb::each;
#[cfg(test)]
use super::pb::W;

type HmacSha512 = Hmac<Sha512>;

/// The KSF's rounds and salt (`Core.Harden`).
const PBKDF2_ROUNDS: u32 = 100_000;
const PBKDF2_SALT: &[u8] = b"OPAQUE_PBKDF2_SALT";
/// VOPRF06 context string for (base mode, suite 1 = ristretto255-SHA512).
const OPRF_CONTEXT: [u8; 3] = [0, 0, 1];
/// Envelope mode "base" (the server's long-term key is the only cleartext credential).
const ENVELOPE_BASE: u8 = 1;
const NONCE_LEN: usize = 32;
const POINT_LEN: usize = 32;
const HASH_LEN: usize = 64;
/// KE1 = blinded element, client nonce, empty client info (2-byte length), ephemeral key.
pub const KE1_LEN: usize = POINT_LEN + NONCE_LEN + 2 + POINT_LEN;
/// KE2 without server info: evaluated element, server key, envelope (1 + 32 + 32 + 64), server
/// nonce, server ephemeral key, info length (2), MAC.
const KE2_MIN: usize = 2 * POINT_LEN + ENVELOPE_LEN + NONCE_LEN + POINT_LEN + 2 + HASH_LEN;
const ENVELOPE_LEN: usize = 1 + NONCE_LEN + 32 + HASH_LEN;

#[derive(Debug, Clone, PartialEq)]
pub enum VestaError {
    /// The PIN didn't open the envelope (or the server's MAC didn't match it).
    WrongPin,
    /// Something Meta sent doesn't have the expected form or signature: nothing more is sent.
    Invalid(&'static str),
}

impl std::fmt::Display for VestaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongPin => f.write_str("wrong PIN"),
            Self::Invalid(what) => write!(f, "invalid Vesta answer: {what}"),
        }
    }
}

pub type Res<T> = Result<T, VestaError>;

// ---- Small primitives ----

fn hmac512(key: &[u8], parts: &[&[u8]]) -> [u8; 64] {
    let mut m = HmacSha512::new_from_slice(key).expect("hmac key");
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> [u8; 64] {
    let (prk, _) = hkdf::Hkdf::<Sha512>::extract(Some(salt), ikm);
    prk.into()
}

fn hkdf_expand(prk: &[u8], info: &[u8], len: usize) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(vec![0u8; len]);
    hkdf::Hkdf::<Sha512>::from_prk(prk).expect("prk length").expand(info, &mut out).expect("hkdf length");
    out
}

/// PBKDF2-HMAC-SHA512 (RFC 8018), `len` ≤ 64 (one block).
fn pbkdf2_sha512(password: &[u8], salt: &[u8], rounds: u32, len: usize) -> Zeroizing<Vec<u8>> {
    debug_assert!(len <= 64);
    let keyed = HmacSha512::new_from_slice(password).expect("hmac key");
    let mut m = keyed.clone();
    m.update(salt);
    m.update(&1u32.to_be_bytes());
    let mut u: [u8; 64] = m.finalize().into_bytes().into();
    let mut t = u;
    for _ in 1..rounds {
        let mut m = keyed.clone();
        m.update(&u);
        u = m.finalize().into_bytes().into();
        for (a, b) in t.iter_mut().zip(u.iter()) {
            *a ^= b;
        }
    }
    let out = Zeroizing::new(t[..len].to_vec());
    t.zeroize();
    u.zeroize();
    out
}

/// `expand_message_xmd` (hash-to-curve) with SHA-512, for 64 output bytes (one block).
fn expand_xmd_64(msg: &[u8], dst: &[u8]) -> [u8; 64] {
    let dst_len = [dst.len() as u8];
    let b0 = Sha512::new().chain_update([0u8; 128]).chain_update(msg).chain_update(64u16.to_be_bytes()).chain_update([0u8]).chain_update(dst).chain_update(dst_len).finalize();
    Sha512::new().chain_update(b0).chain_update([1u8]).chain_update(dst).chain_update(dst_len).finalize().into()
}

/// A 2-byte big-endian length then the bytes (`EncodeVector`).
fn vec2(b: &[u8]) -> Vec<u8> {
    let mut v = (b.len() as u16).to_be_bytes().to_vec();
    v.extend_from_slice(b);
    v
}

fn point(b: &[u8]) -> Option<RistrettoPoint> {
    CompressedRistretto::from_slice(b).ok()?.decompress()
}

fn wide_scalar(bytes: &[u8; 64]) -> Scalar {
    Scalar::from_bytes_mod_order_wide(bytes)
}

fn random_64() -> [u8; 64] {
    let mut b = [0u8; 64];
    getrandom::getrandom(&mut b).expect("system RNG");
    b
}

/// The OPRF's hash-to-group: the PIN to a ristretto255 point.
fn hash_to_group(input: &[u8]) -> RistrettoPoint {
    let mut dst = b"VOPRF06-HashToGroup-".to_vec();
    dst.extend_from_slice(&OPRF_CONTEXT);
    RistrettoPoint::from_uniform_bytes(&expand_xmd_64(input, &dst))
}

/// The OPRF output for an unblinded element (`hashTranscript`).
fn oprf_output(input: &[u8], unblinded: &[u8; 32]) -> Zeroizing<Vec<u8>> {
    let mut dst = b"VOPRF06-Finalize-".to_vec();
    dst.extend_from_slice(&OPRF_CONTEXT);
    Zeroizing::new(Sha512::new().chain_update(vec2(input)).chain_update(vec2(unblinded)).chain_update(vec2(&dst)).finalize().to_vec())
}

/// HKDF-Expand-Label of the 3DH (`buildLabel`): length, "OPAQUE " + label, context.
fn expand_label(secret: &[u8], label: &str, context: &[u8]) -> Zeroizing<Vec<u8>> {
    let full = format!("OPAQUE {label}");
    let mut info = (HASH_LEN as u16).to_be_bytes().to_vec();
    info.push(full.len() as u8);
    info.extend_from_slice(full.as_bytes());
    info.push(context.len() as u8);
    info.extend_from_slice(context);
    hkdf_expand(secret, &info, HASH_LEN)
}

// ---- The client ----

/// A login in progress: what `finish` needs from `begin`. Dropped (and wiped) after use.
pub struct Login {
    pin: Zeroizing<Vec<u8>>,
    blind: Scalar,
    esk: Scalar,
    ke1: Vec<u8>,
}

impl Drop for Login {
    fn drop(&mut self) {
        self.blind.zeroize();
        self.esk.zeroize();
    }
}

/// What a successful login gives: L3 for the server, and the two keys of the login payload.
pub struct Finished {
    pub ke3: Vec<u8>,
    pub session_key: Zeroizing<Vec<u8>>,
    pub export_key: Zeroizing<Vec<u8>>,
}

/// The parts of KE2 the client uses.
struct Ke2<'a> {
    evaluated: &'a [u8],
    server_pk: &'a [u8],
    envelope: &'a [u8],
    nonce: &'a [u8],
    epk: &'a [u8],
    info: &'a [u8],
    mac: &'a [u8],
    /// evaluated || server key || envelope (the transcript's "credential response").
    credential_response: &'a [u8],
}

fn parse_ke2(l2: &[u8]) -> Res<Ke2<'_>> {
    let bad = VestaError::Invalid("OPAQUE response");
    if l2.len() < KE2_MIN || l2.len() - KE2_MIN > 255 * 64 || l2[2 * POINT_LEN] != ENVELOPE_BASE {
        return Err(bad);
    }
    let cr_end = 2 * POINT_LEN + ENVELOPE_LEN;
    let nonce_end = cr_end + NONCE_LEN;
    let epk_end = nonce_end + POINT_LEN;
    let info_len = u16::from_be_bytes([l2[epk_end], l2[epk_end + 1]]) as usize;
    if info_len != l2.len() - KE2_MIN {
        return Err(bad);
    }
    let info_end = epk_end + 2 + info_len;
    Ok(Ke2 {
        evaluated: &l2[..POINT_LEN],
        server_pk: &l2[POINT_LEN..2 * POINT_LEN],
        envelope: &l2[2 * POINT_LEN..cr_end],
        nonce: &l2[cr_end..nonce_end],
        epk: &l2[nonce_end..epk_end],
        info: &l2[epk_end + 2..info_end],
        mac: &l2[info_end..],
        credential_response: &l2[..cr_end],
    })
}

/// Starts a login: L1 (KE1) to send. The PIN is the password (its ASCII digits).
pub fn begin(pin: &[u8]) -> Res<(Login, Vec<u8>)> {
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::getrandom(&mut nonce).expect("system RNG");
    begin_with(pin, &random_64(), &nonce, &random_64())
}

pub(crate) fn begin_with(pin: &[u8], blind: &[u8; 64], nonce: &[u8; NONCE_LEN], esk: &[u8; 64]) -> Res<(Login, Vec<u8>)> {
    if pin.is_empty() {
        return Err(VestaError::Invalid("empty PIN"));
    }
    let blind = wide_scalar(blind);
    let esk = wide_scalar(esk);
    let blinded = (hash_to_group(pin) * blind).compress();
    let epk = (RISTRETTO_BASEPOINT_POINT * esk).compress();
    let mut ke1 = Vec::with_capacity(KE1_LEN);
    ke1.extend_from_slice(blinded.as_bytes());
    ke1.extend_from_slice(nonce);
    ke1.extend_from_slice(&[0, 0]);
    ke1.extend_from_slice(epk.as_bytes());
    Ok((Login { pin: Zeroizing::new(pin.to_vec()), blind, esk, ke1: ke1.clone() }, ke1))
}

impl Login {
    /// Finishes the login with the server's L2 (KE2, its signature checked by the caller):
    /// L3 (KE3) and the keys. `WrongPin` when the envelope or the server's MAC doesn't match.
    pub fn finish(self, l2: &[u8]) -> Res<Finished> {
        let k = parse_ke2(l2)?;
        let evaluated = point(k.evaluated).ok_or(VestaError::Invalid("OPAQUE point"))?;
        let server_pk = point(k.server_pk).ok_or(VestaError::Invalid("OPAQUE point"))?;
        let server_epk = point(k.epk).ok_or(VestaError::Invalid("OPAQUE point"))?;
        let identity = RistrettoPoint::default();
        if evaluated == identity || server_pk == identity || server_epk == identity {
            return Err(VestaError::Invalid("OPAQUE point"));
        }
        if k.evaluated == &self.ke1[..POINT_LEN] {
            return Err(VestaError::Invalid("reflected OPAQUE evaluation"));
        }
        // OPRF finalize, then the KSF.
        let mut unblinded = (evaluated * self.blind.invert()).compress().to_bytes();
        let output = oprf_output(&self.pin, &unblinded);
        unblinded.zeroize();
        let hardened = pbkdf2_sha512(&output, PBKDF2_SALT, PBKDF2_ROUNDS, 64);
        // Envelope: mode || nonce || encrypted client key || tag.
        let env = k.envelope;
        let (inner, tag) = env.split_at(1 + NONCE_LEN + 32);
        let mut prk = hkdf_extract(&env[1..1 + NONCE_LEN], &hardened);
        let auth_key = hkdf_expand(&prk, b"AuthKey", HASH_LEN);
        let export_key = hkdf_expand(&prk, b"ExportKey", HASH_LEN);
        let expected = hmac512(&auth_key, &[inner, k.server_pk]);
        if !ct_eq(&expected, tag) {
            prk.zeroize();
            return Err(VestaError::WrongPin);
        }
        let pad = hkdf_expand(&prk, b"Pad", 32);
        prk.zeroize();
        let mut sk_bytes = [0u8; 32];
        for (i, b) in sk_bytes.iter_mut().enumerate() {
            *b = inner[1 + NONCE_LEN + i] ^ pad[i];
        }
        let client_sk = Option::<Scalar>::from(Scalar::from_canonical_bytes(sk_bytes));
        sk_bytes.zeroize();
        let Some(mut client_sk) = client_sk else {
            return Err(VestaError::Invalid("OPAQUE client key"));
        };
        let client_pk = (RISTRETTO_BASEPOINT_POINT * client_sk).compress();
        // 3DH: (server ephemeral × our ephemeral), (server key × our ephemeral), (server
        // ephemeral × our long-term key).
        let mut ikm = Zeroizing::new(Vec::with_capacity(96));
        ikm.extend_from_slice((server_epk * self.esk).compress().as_bytes());
        ikm.extend_from_slice((server_pk * self.esk).compress().as_bytes());
        ikm.extend_from_slice((server_epk * client_sk).compress().as_bytes());
        client_sk.zeroize();
        let mut transcript = Sha512::new();
        transcript.update(b"3DH");
        transcript.update(vec2(client_pk.as_bytes()));
        transcript.update(&self.ke1);
        transcript.update(vec2(k.server_pk));
        transcript.update(k.credential_response);
        transcript.update(k.nonce);
        transcript.update(k.epk);
        let context = transcript.clone().finalize();
        let prk = Zeroizing::new(hkdf::Hkdf::<Sha512>::extract(None, &ikm).0.to_vec());
        let handshake = expand_label(&prk, "handshake secret", &context);
        let session_key = expand_label(&prk, "session secret", &context);
        let server_mac_key = expand_label(&handshake, "server mac", &[]);
        let client_mac_key = expand_label(&handshake, "client mac", &[]);
        transcript.update(vec2(k.info));
        let expected = hmac512(&server_mac_key, &[&transcript.clone().finalize()]);
        if !ct_eq(&expected, k.mac) {
            return Err(VestaError::WrongPin);
        }
        transcript.update(k.mac);
        let ke3 = hmac512(&client_mac_key, &[&transcript.finalize()]).to_vec();
        Ok(Finished { ke3, session_key, export_key })
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ---- The island keys and the login payload ----

/// Meta's RSA roots for Vesta's HSM "islands" (SubjectPublicKeyInfo, DER, base64). Public keys,
/// part of the protocol: an island key is only trusted when one of these signed it. They are
/// the roots Meta's Vesta client checks against (values as seen in Nov 2026).
pub const TRUST_ROOTS: [&str; 4] = [
    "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",
];

/// An island key is trusted when one of `roots` (normally `TRUST_ROOTS`) signed SHA-256(key)
/// (RSASSA-PKCS1-v1_5 / SHA-256).
pub fn island_key_trusted(roots: &[&str], key: &[u8], signature: &[u8]) -> bool {
    use base64::Engine as _;
    use rsa::pkcs8::DecodePublicKey;
    if key.is_empty() {
        return false;
    }
    let digest = Sha256::digest(key);
    roots.iter().any(|root| {
        let Ok(der) = base64::engine::general_purpose::STANDARD.decode(root) else { return false };
        let Ok(public) = rsa::RsaPublicKey::from_public_key_der(&der) else { return false };
        // The DigestInfo prefix of SHA-256 (RFC 8017 section 9.2, note 1).
        let scheme = rsa::Pkcs1v15Sign { hash_len: Some(32), prefix: Box::new(*b"\x30\x31\x30\x0d\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x01\x05\x00\x04\x20") };
        public.verify(scheme, &digest, signature).is_ok()
    })
}

/// L2 is signed by the island's Ed25519 key, over `0x02 || L2`.
pub fn l2_signed(island_ed25519: &[u8], l2: &[u8], signature: &[u8]) -> bool {
    let Ok(key) = <[u8; 32]>::try_from(island_ed25519) else { return false };
    let Ok(key) = ed25519_dalek::VerifyingKey::from_bytes(&key) else { return false };
    let Ok(sig) = ed25519_dalek::Signature::from_slice(signature) else { return false };
    let mut msg = Vec::with_capacity(l2.len() + 1);
    msg.push(2);
    msg.extend_from_slice(l2);
    key.verify_strict(&msg, &sig).is_ok() || ed25519_dalek::Verifier::verify(&key, &msg, &sig).is_ok()
}

/// AES-128-GCM with the first 16 bytes of a 64-byte key (`decryptGCM`).
fn open_with_64(key: &[u8], nonce: &[u8], ct: &[u8]) -> Res<Zeroizing<Vec<u8>>> {
    use aes_gcm::{Aes128Gcm, KeyInit, aead::Aead};
    let bad = VestaError::Invalid("login payload");
    let nonce: [u8; 12] = nonce.try_into().map_err(|_| bad.clone())?;
    if key.len() != 64 {
        return Err(bad);
    }
    let gcm = Aes128Gcm::new_from_slice(&key[..16]).map_err(|_| bad.clone())?;
    gcm.decrypt((&nonce).into(), ct).map(Zeroizing::new).map_err(|_| bad)
}

/// For the fuzz test.
#[cfg(test)]
pub(crate) fn fuzz_two_fields(b: &[u8]) -> bool {
    two_fields(b).is_some()
}

/// Two bytes fields (1, 2) of a small protobuf message.
fn two_fields(buf: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let (mut a, mut b) = (None, None);
    each(buf, |n, v| {
        match n {
            1 => a = Some(v.bytes().to_vec()),
            2 => b = Some(v.bytes().to_vec()),
            _ => {}
        }
        Ok(())
    })
    .ok()?;
    Some((a?, b?))
}

/// The login payload to the recovery code: `LoginPayload {1: encrypted key data, 2: nonce}`
/// opened with the session key, giving `WaBackupKeyData {1: encrypted code, 2: nonce}` opened
/// with the export key.
pub fn unpack_login_payload(payload: &[u8], session_key: &[u8], export_key: &[u8]) -> Res<Zeroizing<Vec<u8>>> {
    let (outer_ct, outer_nonce) = two_fields(payload).ok_or(VestaError::Invalid("login payload"))?;
    let inner = open_with_64(session_key, &outer_nonce, &outer_ct)?;
    let (ct, nonce) = two_fields(&inner).ok_or(VestaError::Invalid("backup key data"))?;
    open_with_64(export_key, &nonce, &ct)
}

/// Test-only builder of a login payload (the server's side of `unpack_login_payload`).
#[cfg(test)]
pub fn pack_login_payload(code: &[u8], session_key: &[u8], export_key: &[u8], nonces: ([u8; 12], [u8; 12])) -> Vec<u8> {
    use aes_gcm::{Aes128Gcm, KeyInit, aead::Aead};
    let inner_ct = Aes128Gcm::new_from_slice(&export_key[..16]).unwrap().encrypt((&nonces.1).into(), code).unwrap();
    let mut inner = W::new();
    inner.bytes(1, &inner_ct);
    inner.bytes(2, &nonces.1);
    let outer_ct = Aes128Gcm::new_from_slice(&session_key[..16]).unwrap().encrypt((&nonces.0).into(), inner.finish().as_slice()).unwrap();
    let mut outer = W::new();
    outer.bytes(1, &outer_ct);
    outer.bytes(2, &nonces.0);
    outer.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn pbkdf2_vector() {
        // PBKDF2-HMAC-SHA512 of "password" / "salt", 1 and 2 rounds (Python's hashlib gives the same).
        let one = pbkdf2_sha512(b"password", b"salt", 1, 64);
        assert_eq!(&one[..16], &hex("867f70cf1ade02cff3752599a3a53dc4")[..]);
        let two = pbkdf2_sha512(b"password", b"salt", 2, 64);
        assert_eq!(&two[..16], &hex("e1d9c16aa681708a45f5c7c4e215ceb6")[..]);
    }

    #[test]
    fn ke2_shape() {
        let mut l2 = vec![0u8; KE2_MIN];
        assert!(parse_ke2(&l2).is_err()); // mode byte 0
        l2[64] = ENVELOPE_BASE;
        assert!(parse_ke2(&l2).is_ok());
        l2.push(7);
        assert!(parse_ke2(&l2).is_err()); // info length says 0
        l2[257 + 1] = 1;
        let k = parse_ke2(&l2).unwrap();
        assert_eq!(k.info.len(), 1);
        assert_eq!(k.mac.len(), 64);
    }

    fn fixture(name: &str) -> Vec<u8> {
        let line = include_str!("testdata/vesta_opaque.txt").lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('=')).unwrap();
        hex(line)
    }

    /// The whole login against a transcript of the Go library: same L1 from the same
    /// randomness, the same L3 and keys, and the recovery code out of the login payload.
    #[test]
    fn login_matches_reference() {
        let (login, l1) = begin_with(b"123456", &[0x11; 64], &[0x22; 32], &[0x33; 64]).unwrap();
        assert_eq!(l1, fixture("ok.l1"));
        let done = login.finish(&fixture("ok.l2")).unwrap();
        assert_eq!(done.ke3, fixture("ok.l3"));
        assert_eq!(&done.session_key[..], &fixture("ok.session")[..]);
        assert_eq!(&done.export_key[..], &fixture("ok.export")[..]);
        let code = unpack_login_payload(&fixture("ok.payload"), &done.session_key, &done.export_key).unwrap();
        assert_eq!(&code[..], &fixture("ok.code")[..]);
        assert!(unpack_login_payload(&fixture("ok.payload"), &done.export_key, &done.session_key).is_err());
        let again = pack_login_payload(&code, &done.session_key, &done.export_key, ([0x55; 12], [0x66; 12]));
        assert_eq!(again, fixture("ok.payload"));
    }

    #[test]
    fn wrong_pin_is_detected_locally() {
        let (login, l1) = begin_with(b"654321", &[0x11; 64], &[0x22; 32], &[0x33; 64]).unwrap();
        assert_eq!(l1, fixture("wrong.l1"));
        assert_eq!(login.finish(&fixture("wrong.l2")).err(), Some(VestaError::WrongPin));
        // A tampered server MAC with the right PIN is reported the same way.
        let (login, _) = begin_with(b"123456", &[0x11; 64], &[0x22; 32], &[0x33; 64]).unwrap();
        let mut l2 = fixture("ok.l2");
        *l2.last_mut().unwrap() ^= 1;
        assert_eq!(login.finish(&l2).err(), Some(VestaError::WrongPin));
        // A reflected evaluation (our own blinded element) is refused before anything else.
        let (login, l1) = begin_with(b"123456", &[0x11; 64], &[0x22; 32], &[0x33; 64]).unwrap();
        let mut l2 = fixture("ok.l2");
        l2[..32].copy_from_slice(&l1[..32]);
        assert!(matches!(login.finish(&l2), Err(VestaError::Invalid(_))));
    }

    #[test]
    fn roots_parse() {
        use base64::Engine as _;
        use rsa::pkcs8::DecodePublicKey;
        for r in TRUST_ROOTS {
            let der = base64::engine::general_purpose::STANDARD.decode(r).unwrap();
            let key = rsa::RsaPublicKey::from_public_key_der(&der).unwrap();
            assert_eq!(rsa::traits::PublicKeyParts::size(&key), 384);
        }
        assert!(!island_key_trusted(&TRUST_ROOTS, b"key", &[0u8; 384]));
    }

    #[test]
    fn begin_shape() {
        let (_, ke1) = begin(b"123456").unwrap();
        assert_eq!(ke1.len(), KE1_LEN);
        assert_eq!(&ke1[64..66], &[0, 0]);
        assert!(begin(b"").is_err());
    }
}
