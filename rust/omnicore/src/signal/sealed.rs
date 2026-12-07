//! Sealed sender: most Signal messages reach this device without the server knowing who sent
//! them. The sender is inside, encrypted to our identity key, with a short-lived certificate
//! from the server that binds their account and device to their identity key.
//!
//! Version 1 (first byte 0x11): protobuf { ephemeralPublic 1, encryptedStatic 2,
//! encryptedMessage 3 }; two layers of AES-256-CTR (zero nonce) + truncated HMAC-SHA256 (10
//! bytes), keyed by HKDF from the ephemeral then the sender's identity agreement.
//! Version 2 (0x22/0x23, what one copy per recipient of a multi-recipient send looks like):
//! encrypted message key (32) ‖ authentication tag (16) ‖ ephemeral X25519 key (32) ‖
//! AES-256-GCM-SIV ciphertext.
//! Inside both: UnidentifiedSenderMessage.Message { type 1, senderCertificate 2, content 3,
//! contentHint 4, groupId 5 }.

use aes_gcm_siv::aead::{Aead, KeyInit};
use wacore::libsignal::protocol::{KeyPair, PublicKey};

use super::crypto::{self, Res};
use super::store::unb64;
use crate::tt::pb;

/// Signal's production trust roots for server certificates.
const TRUST_ROOTS: [&str; 2] = ["BXu6QIKVz5MA8gstzfOgRQGqyLqOwNKHL6INkv3IHWMF", "BUkY0I+9+oPgDCn4+Ac6Iu813yvqkDr/ga8DzLxFxuk6"];

/// Server certificates that sender certificates name by ID instead of carrying them.
const KNOWN_SERVER_CERTS: &[(u32, &str)] = &[(
    3,
    "0a250803122105bc9d1d290be964810dfa7e94856480a3f7060d004c9762c24c575a1522353a5a1240c11ec3c401eb0107ab38f8600e8720a63169e0e2eb8a3fae24f63099f85ea319c3c1c46d3454706ae2a679d1fee690a488adda98a2290b66c906bb60295ed781",
)];
const REVOKED_SERVER_IDS: &[u32] = &[0xDEAD_C357];

const SALT_PREFIX: &[u8] = b"UnidentifiedDelivery";
const LABEL_R: &[u8] = b"Sealed Sender v2: r (2023-08)";
const LABEL_K: &[u8] = b"Sealed Sender v2: K";
const LABEL_DH: &[u8] = b"Sealed Sender v2: DH";
const LABEL_DH_S: &[u8] = b"Sealed Sender v2: DH-sender";

/// Inner message types.
pub const TYPE_PREKEY: u64 = 1;
pub const TYPE_MESSAGE: u64 = 2;
pub const TYPE_SENDER_KEY: u64 = 7;
pub const TYPE_PLAINTEXT: u64 = 8;

#[derive(Debug, Clone)]
pub struct Unsealed {
    pub sender: String,
    pub device: u32,
    pub identity: Vec<u8>,
    pub kind: u64,
    pub content: Vec<u8>,
    #[allow(dead_code)]
    pub group_id: Vec<u8>,
}

pub fn trust_roots() -> Vec<PublicKey> {
    TRUST_ROOTS.iter().filter_map(|r| crypto::public_key(&unb64(r)).ok()).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).filter_map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn ctr_hmac_decrypt(data: &[u8], key: &[u8], mac_key: &[u8]) -> Res<Vec<u8>> {
    if data.len() < 10 {
        return Err("sealed message cut short".into());
    }
    let (ct, mac) = data.split_at(data.len() - 10);
    if !crypto::ct_eq(&crypto::hmac256(mac_key, &[ct])[..10], mac) {
        return Err("sealed message: bad MAC".into());
    }
    let mut out = ct.to_vec();
    crypto::ctr(key.try_into().map_err(|_| "bad key")?, &[0u8; 16], &mut out);
    Ok(out)
}

#[cfg(test)]
fn ctr_hmac_encrypt(plain: &[u8], key: &[u8], mac_key: &[u8]) -> Vec<u8> {
    let mut out = plain.to_vec();
    crypto::ctr(key.try_into().expect("32-byte key"), &[0u8; 16], &mut out);
    let mac = crypto::hmac256(mac_key, &[&out]);
    out.extend_from_slice(&mac[..10]);
    out
}

/// v1 keys from the ephemeral agreement: (chain key, cipher key, MAC key).
fn ephemeral_keys(recipient: &[u8], ephemeral: &[u8], secret: &[u8; 32]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let salt = [SALT_PREFIX, recipient, ephemeral].concat();
    let k = crypto::hkdf(Some(&salt), secret, &[], 96);
    (k[..32].to_vec(), k[32..64].to_vec(), k[64..].to_vec())
}

/// v1 keys from the identity agreement: (cipher key, MAC key).
fn static_keys(chain: &[u8], encrypted_static: &[u8], secret: &[u8; 32]) -> (Vec<u8>, Vec<u8>) {
    let salt = [chain, encrypted_static].concat();
    let k = crypto::hkdf(Some(&salt), secret, &[], 96);
    (k[32..64].to_vec(), k[64..].to_vec())
}

/// Opens a sealed message to us (`ours` = our identity key pair) and checks the sender's
/// certificate against `roots` at `now_ms` (the server's timestamp of the envelope).
pub fn open(ours: &KeyPair, data: &[u8], roots: &[PublicKey], now_ms: u64) -> Res<Unsealed> {
    let (&version, rest) = data.split_first().ok_or("empty sealed message")?;
    let our_pub = ours.public_key.serialize();
    let (inner, sender_key) = match version >> 4 {
        0 | 1 => {
            let m = pb::Msg::parse(rest);
            let eph = crypto::public_key(m.bytes(1))?;
            let (chain, ck, mk) = ephemeral_keys(&our_pub, &eph.serialize(), &crypto::agree(&ours.private_key, &eph)?);
            let encrypted_static = m.bytes(2);
            let static_key = ctr_hmac_decrypt(encrypted_static, &ck, &mk)?;
            let sender = crypto::public_key(&static_key)?;
            let (ck2, mk2) = static_keys(&chain, encrypted_static, &crypto::agree(&ours.private_key, &sender)?);
            let inner = ctr_hmac_decrypt(m.bytes(3), &ck2, &mk2)?;
            (inner, Some(static_key))
        }
        2 => {
            if rest.len() < 32 + 16 + 32 {
                return Err("sealed message cut short".into());
            }
            let (c, rest) = rest.split_at(32);
            let (tag, rest) = rest.split_at(16);
            let (e_raw, ct) = rest.split_at(32);
            let e = PublicKey::from_djb_public_key_bytes(e_raw).map_err(|e| format!("{e:?}"))?;
            let dh = crypto::agree(&ours.private_key, &e)?;
            let mask = crypto::hkdf(None, &[&dh[..], &e.serialize(), &our_pub].concat(), LABEL_DH, 32);
            let m: Vec<u8> = mask.iter().zip(c).map(|(a, b)| a ^ b).collect();
            let r = crypto::hkdf(None, &m, LABEL_R, 32);
            let derived = crypto::private_key(&r)?.public_key().map_err(|e| format!("{e:?}"))?;
            if !crypto::ct_eq(derived.public_key_bytes(), e_raw) {
                return Err("sealed message: ephemeral key mismatch".into());
            }
            let k = crypto::hkdf(None, &m, LABEL_K, 32);
            let cipher = aes_gcm_siv::Aes256GcmSiv::new_from_slice(&k).map_err(|_| "bad key")?;
            let inner = cipher.decrypt(&Default::default(), ct).map_err(|_| "sealed message: bad ciphertext".to_string())?;
            let parsed = parse_inner(&inner)?;
            let sender = crypto::public_key(&parsed.identity)?;
            let ours_dh = crypto::agree(&ours.private_key, &sender)?;
            let want = crypto::hkdf(None, &[&ours_dh[..], &e.serialize(), c, &sender.serialize(), &our_pub].concat(), LABEL_DH_S, 16);
            if !crypto::ct_eq(&want, tag) {
                return Err("sealed message: sender doesn't match".into());
            }
            (inner, None)
        }
        v => return Err(format!("sealed sender version {v}")),
    };
    let u = parse_inner(&inner)?;
    if let Some(k) = sender_key {
        if !crypto::ct_eq(&k, &u.identity) {
            return Err("sealed message: sender certificate doesn't match".into());
        }
    }
    check_certificate(&inner, roots, now_ms)?;
    Ok(u)
}

fn uuid_string(b: &[u8]) -> String {
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    if h.len() != 32 {
        return String::new();
    }
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

fn parse_inner(inner: &[u8]) -> Res<Unsealed> {
    let m = pb::Msg::parse(inner);
    let cert = pb::Msg::parse(m.bytes(2)).msg(1);
    let uuid = cert.str(6);
    let sender = if uuid.is_empty() { uuid_string(cert.bytes(7)) } else { uuid.to_ascii_lowercase() };
    let identity = cert.bytes(4).to_vec();
    if sender.is_empty() || identity.len() != 33 {
        return Err("sealed message without a sender certificate".into());
    }
    Ok(Unsealed { sender, device: cert.num(2) as u32, identity, kind: m.num(1), content: m.bytes(3).to_vec(), group_id: m.bytes(5).to_vec() })
}

/// The sender certificate: signed by a server certificate, itself signed by a trust root,
/// and not expired.
fn check_certificate(inner: &[u8], roots: &[PublicKey], now_ms: u64) -> Res<()> {
    let m = pb::Msg::parse(inner);
    let sc = pb::Msg::parse(m.bytes(2));
    let (cert_bytes, cert_sig) = (sc.bytes(1), sc.bytes(2));
    let cert = pb::Msg::parse(cert_bytes);
    let known;
    let server = if !cert.bytes(5).is_empty() {
        cert.bytes(5)
    } else {
        let id = cert.num(8) as u32;
        known = KNOWN_SERVER_CERTS.iter().find(|(i, _)| *i == id).map(|(_, h)| unhex(h)).ok_or("unknown server certificate")?;
        &known[..]
    };
    let server = pb::Msg::parse(server);
    let (server_bytes, server_sig) = (server.bytes(1), server.bytes(2));
    if !roots.iter().any(|r| r.verify_signature(server_bytes, server_sig)) {
        return Err("sender certificate: server certificate not signed by Signal".into());
    }
    let server_cert = pb::Msg::parse(server_bytes);
    if REVOKED_SERVER_IDS.contains(&(server_cert.num(1) as u32)) {
        return Err("sender certificate: revoked server certificate".into());
    }
    let server_key = crypto::public_key(server_cert.bytes(2))?;
    if !server_key.verify_signature(cert_bytes, cert_sig) {
        return Err("sender certificate: bad signature".into());
    }
    if cert.num(3) < now_ms {
        return Err("sender certificate expired".into());
    }
    Ok(())
}

/// Seals `content` (a Signal message of `kind`) from us to `recipient` (their identity key),
/// version 1, with our sender certificate.
#[cfg(test)]
pub fn seal_v1(ours: &KeyPair, recipient: &PublicKey, certificate: &[u8], kind: u64, content: &[u8], hint: u64, group_id: &[u8]) -> Res<Vec<u8>> {
    let mut inner = Vec::new();
    pb::num(&mut inner, 1, kind);
    pb::bytes(&mut inner, 2, certificate);
    pb::bytes(&mut inner, 3, content);
    if hint != 0 {
        pb::num(&mut inner, 4, hint);
    }
    if !group_id.is_empty() {
        pb::bytes(&mut inner, 5, group_id);
    }
    let eph = crypto::new_keypair();
    let eph_pub = eph.public_key.serialize();
    let (chain, ck, mk) = ephemeral_keys(&recipient.serialize(), &eph_pub, &crypto::agree(&eph.private_key, recipient)?);
    let encrypted_static = ctr_hmac_encrypt(&ours.public_key.serialize(), &ck, &mk);
    let (ck2, mk2) = static_keys(&chain, &encrypted_static, &crypto::agree(&ours.private_key, recipient)?);
    let encrypted = ctr_hmac_encrypt(&inner, &ck2, &mk2);
    let mut out = vec![0x11];
    pb::bytes(&mut out, 1, &eph_pub);
    pb::bytes(&mut out, 2, &encrypted_static);
    pb::bytes(&mut out, 3, &encrypted);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn certificate(trust: &KeyPair, sender: &str, identity: &PublicKey, expires: u64) -> Vec<u8> {
        let server = crypto::new_keypair();
        let mut sc = Vec::new();
        pb::num(&mut sc, 1, 77);
        pb::bytes(&mut sc, 2, &server.public_key.serialize());
        let mut server_cert = Vec::new();
        pb::bytes(&mut server_cert, 1, &sc);
        pb::bytes(&mut server_cert, 2, &crypto::sign(&trust.private_key, &sc).unwrap());
        let mut c = Vec::new();
        pb::bytes(&mut c, 6, sender.as_bytes());
        pb::num(&mut c, 2, 1);
        let mut exp = Vec::new();
        pb::varint((3 << 3) | 1, &mut exp);
        exp.extend_from_slice(&expires.to_le_bytes());
        c.extend(exp);
        pb::bytes(&mut c, 4, &identity.serialize());
        pb::bytes(&mut c, 5, &server_cert);
        let mut out = Vec::new();
        pb::bytes(&mut out, 1, &c);
        pb::bytes(&mut out, 2, &crypto::sign(&server.private_key, &c).unwrap());
        out
    }

    #[test]
    fn v1_round_trip_and_checks() {
        let trust = crypto::new_keypair();
        let alice = crypto::new_keypair();
        let bob = crypto::new_keypair();
        let cert = certificate(&trust, "9d0652a3-dcc3-4d11-975f-74d61598733f", &alice.public_key, 2_000);
        let sealed = seal_v1(&alice, &bob.public_key, &cert, TYPE_MESSAGE, b"inner", 2, &[]).unwrap();
        let u = open(&bob, &sealed, &[trust.public_key], 1_000).unwrap();
        assert_eq!((u.sender.as_str(), u.device, u.kind, u.content.as_slice()), ("9d0652a3-dcc3-4d11-975f-74d61598733f", 1, TYPE_MESSAGE, &b"inner"[..]));
        assert!(open(&bob, &sealed, &[trust.public_key], 3_000).unwrap_err().contains("expired"));
        assert!(open(&bob, &sealed, &[crypto::new_keypair().public_key], 1_000).is_err());
        // A certificate for someone else's identity key is refused.
        let mallory = crypto::new_keypair();
        let forged = seal_v1(&mallory, &bob.public_key, &cert, TYPE_MESSAGE, b"inner", 0, &[]).unwrap();
        assert!(open(&bob, &forged, &[trust.public_key], 1_000).is_err());
    }

    #[test]
    fn production_roots_sign_the_known_server_certificate() {
        let roots = trust_roots();
        assert_eq!(roots.len(), 2);
        let sc = unhex(KNOWN_SERVER_CERTS[0].1);
        let m = pb::Msg::parse(&sc);
        assert!(roots.iter().any(|r| r.verify_signature(m.bytes(1), m.bytes(2))));
    }
}
