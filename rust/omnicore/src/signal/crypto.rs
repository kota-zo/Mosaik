//! Signal's small cryptographic layers that sit around the Signal protocol itself: the
//! provisioning envelope a phone sends when it links this device, the encrypted device name,
//! Kyber-1024 pre-keys and the content padding. Written for Mosaik from the public behaviour
//! (signal.org docs, what the servers and apps exchange); no code taken from Signal's libraries.

use hmac::{Hmac, Mac};
use sha2::Sha256;
use wacore::libsignal::crypto::{aes_256_cbc_decrypt_into, aes_256_cbc_encrypt_into, aes_256_ctr_apply};
use wacore::libsignal::protocol::{KeyPair, PrivateKey, PublicKey};

use crate::tt::pb;

pub type Res<T> = Result<T, String>;

pub fn hmac256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("any key length");
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

/// HKDF-SHA256 (RFC 5869); `salt` None is the zero-length salt.
pub fn hkdf(salt: Option<&[u8]>, ikm: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    hkdf::Hkdf::<Sha256>::new(salt, ikm).expand(info, &mut out).expect("hkdf length");
    out
}

/// Constant-time comparison.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("random bytes");
    b
}

pub fn new_keypair() -> KeyPair {
    KeyPair::generate(&mut rand::rng())
}

pub fn public_key(serialized: &[u8]) -> Res<PublicKey> {
    PublicKey::deserialize(serialized).map_err(|e| format!("bad public key: {e:?}"))
}

pub fn private_key(raw: &[u8]) -> Res<PrivateKey> {
    PrivateKey::deserialize(raw).map_err(|e| format!("bad private key: {e:?}"))
}

pub fn agree(private: &PrivateKey, public: &PublicKey) -> Res<[u8; 32]> {
    private.calculate_agreement(public).map_err(|e| format!("key agreement: {e:?}"))
}

/// An XEdDSA signature with a Curve25519 identity key.
pub fn sign(private: &PrivateKey, message: &[u8]) -> Res<[u8; 64]> {
    private.calculate_signature(message, &mut rand::rng()).map_err(|e| format!("signature: {e:?}"))
}

pub fn cbc_encrypt(key: &[u8], iv: &[u8], plain: &[u8]) -> Res<Vec<u8>> {
    let mut out = Vec::new();
    aes_256_cbc_encrypt_into(plain, key, iv, &mut out).map_err(|e| format!("aes-cbc: {e:?}"))?;
    Ok(out)
}

/// AES-256-CBC with PKCS#7 padding removed.
pub fn cbc_decrypt(key: &[u8], iv: &[u8], data: &[u8]) -> Res<Vec<u8>> {
    let mut out = Vec::new();
    aes_256_cbc_decrypt_into(data, key, iv, &mut out).map_err(|e| format!("aes-cbc: {e:?}"))?;
    Ok(out)
}

pub fn ctr(key: &[u8; 32], iv: &[u8; 16], data: &mut [u8]) {
    aes_256_ctr_apply(key, iv, data)
}

// ---- Provisioning envelope (the phone → this device, while linking) ----

const PROVISION_INFO: &[u8] = b"TextSecure Provisioning Message";

fn provision_keys(secret: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let k = hkdf(None, secret, PROVISION_INFO, 64);
    (k[..32].try_into().unwrap(), k[32..].try_into().unwrap())
}

/// Opens a ProvisionEnvelope's body (version 1 ‖ IV ‖ AES-256-CBC ciphertext ‖ HMAC-SHA256)
/// with our provisioning key and the phone's ephemeral key; the MAC is checked first.
pub fn provision_decrypt(ours: &PrivateKey, their_public: &[u8], body: &[u8]) -> Res<Vec<u8>> {
    if body.len() < 1 + 16 + 16 + 32 {
        return Err("provisioning message too short".into());
    }
    if body[0] != 1 {
        return Err(format!("provisioning message version {}", body[0]));
    }
    let secret = agree(ours, &public_key(their_public)?)?;
    let (aes, mac_key) = provision_keys(&secret);
    let (signed, mac) = body.split_at(body.len() - 32);
    if !ct_eq(&hmac256(&mac_key, &[signed]), mac) {
        return Err("provisioning message: bad MAC".into());
    }
    cbc_decrypt(&aes, &signed[1..17], &signed[17..])
}

/// What the primary phone does (for tests, and for linking a device of our own later).
#[cfg(test)]
pub fn provision_encrypt(their_public: &PublicKey, plain: &[u8]) -> Res<(Vec<u8>, Vec<u8>)> {
    let eph = new_keypair();
    let secret = agree(&eph.private_key, their_public)?;
    let (aes, mac_key) = provision_keys(&secret);
    let iv = random::<16>();
    let mut body = vec![1u8];
    body.extend_from_slice(&iv);
    body.extend(cbc_encrypt(&aes, &iv, plain)?);
    let mac = hmac256(&mac_key, &[&body]);
    body.extend_from_slice(&mac);
    Ok((eph.public_key.serialize().to_vec(), body))
}

// ---- Device name (shown in the phone's list of linked devices) ----

/// DeviceName { ephemeralPublic = 1, syntheticIv = 2, ciphertext = 3 }: AES-256-CTR under a key
/// both the account's devices can derive from the ACI identity key.
pub fn encrypt_device_name(name: &str, identity: &PublicKey) -> Res<Vec<u8>> {
    let eph = new_keypair();
    let master = agree(&eph.private_key, identity)?;
    let mut text = name.as_bytes().to_vec();
    let siv: [u8; 16] = hmac256(&hmac256(&master, &[b"auth"]), &[&text])[..16].try_into().unwrap();
    let key = hmac256(&hmac256(&master, &[b"cipher"]), &[&siv]);
    ctr(&key, &[0u8; 16], &mut text);
    let mut out = Vec::new();
    pb::bytes(&mut out, 1, &eph.public_key.serialize());
    pb::bytes(&mut out, 2, &siv);
    pb::bytes(&mut out, 3, &text);
    Ok(out)
}

#[cfg(test)]
pub fn decrypt_device_name(wrapped: &[u8], identity: &PrivateKey) -> Res<String> {
    let m = pb::Msg::parse(wrapped);
    let master = agree(identity, &public_key(m.bytes(1))?)?;
    let siv = m.bytes(2);
    let key = hmac256(&hmac256(&master, &[b"cipher"]), &[siv]);
    let mut text = m.bytes(3).to_vec();
    ctr(&key, &[0u8; 16], &mut text);
    let check = &hmac256(&hmac256(&master, &[b"auth"]), &[&text])[..16];
    if !ct_eq(check, siv) {
        return Err("device name: bad synthetic IV".into());
    }
    String::from_utf8(text).map_err(|e| e.to_string())
}

// ---- Kyber-1024 (NIST round 3, Signal's key type 0x08) ----

pub const KYBER1024: u8 = 0x08;

pub struct KyberKeys {
    /// 0x08 ‖ 1568-byte public key: what is signed and uploaded.
    pub public: Vec<u8>,
    /// The 3168-byte secret key.
    pub secret: Vec<u8>,
}

pub fn kyber_generate() -> KyberKeys {
    let kp = libcrux_ml_kem::kyber1024::generate_key_pair(random::<64>());
    let mut public = vec![KYBER1024];
    public.extend_from_slice(kp.pk());
    KyberKeys { public, secret: kp.sk().to_vec() }
}

/// The 32-byte shared secret of a Kyber ciphertext (0x08 ‖ 1568 bytes).
pub fn kyber_decapsulate(secret: &[u8], ciphertext: &[u8]) -> Res<[u8; 32]> {
    let ct = match ciphertext.split_first() {
        Some((&KYBER1024, ct)) => ct,
        _ => return Err("unsupported KEM ciphertext".into()),
    };
    let sk: [u8; 3168] = secret.try_into().map_err(|_| "bad Kyber secret key")?;
    let ct: [u8; 1568] = ct.try_into().map_err(|_| "bad Kyber ciphertext")?;
    let ss = libcrux_ml_kem::kyber1024::decapsulate(&sk.into(), &ct.into());
    Ok(ss)
}

/// (0x08 ‖ ciphertext, shared secret) for a peer's Kyber public key (0x08 ‖ 1568 bytes).
pub fn kyber_encapsulate(public: &[u8]) -> Res<(Vec<u8>, [u8; 32])> {
    let pk = match public.split_first() {
        Some((&KYBER1024, pk)) => pk,
        _ => return Err("unsupported KEM key".into()),
    };
    let pk: [u8; 1568] = pk.try_into().map_err(|_| "bad Kyber public key")?;
    let pk = pk.into();
    // A key whose coefficients aren't reduced is refused, as Signal's own library does since
    // v0.108.8 (Kyber-1024 and ML-KEM-1024 keys are encoded alike).
    if !libcrux_ml_kem::mlkem1024::validate_public_key(&pk) {
        return Err("malformed Kyber public key".into());
    }
    let (ct, ss) = libcrux_ml_kem::kyber1024::encapsulate(&pk, random::<32>());
    let mut out = vec![KYBER1024];
    out.extend_from_slice(ct.as_ref());
    Ok((out, ss))
}

// ---- Content padding (before the Signal protocol encrypts a Content) ----

/// 0x80 then zeros, up to a multiple of 160 bytes.
pub fn pad(content: &[u8]) -> Vec<u8> {
    let mut out = content.to_vec();
    out.push(0x80);
    while out.len() % 160 != 0 {
        out.push(0);
    }
    out
}

/// The padding removed: trailing zeros, then the 0x80 that ends the content.
pub fn unpad(padded: &[u8]) -> Res<&[u8]> {
    for i in (0..padded.len()).rev() {
        match padded[i] {
            0 => continue,
            0x80 => return Ok(&padded[..i]),
            _ => return Err("bad content padding".into()),
        }
    }
    Err("bad content padding".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn hkdf_rfc5869_case1() {
        let okm = hkdf(Some(&unhex("000102030405060708090a0b0c")), &[0x0b; 22], &unhex("f0f1f2f3f4f5f6f7f8f9"), 42);
        assert_eq!(okm, unhex("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"));
    }

    #[test]
    fn hmac_rfc4231_case2() {
        let mac = hmac256(b"Jefe", &[b"what do ya want ", b"for nothing?"]);
        assert_eq!(mac.to_vec(), unhex("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"));
    }

    #[test]
    fn x25519_rfc7748() {
        let a = private_key(&unhex("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a")).unwrap();
        let b_pub = PublicKey::from_djb_public_key_bytes(&unhex("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f")).unwrap();
        assert_eq!(agree(&a, &b_pub).unwrap().to_vec(), unhex("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742"));
        assert_eq!(a.public_key().unwrap().public_key_bytes().to_vec(), unhex("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a"));
    }

    #[test]
    fn provisioning_round_trip_and_mac() {
        let ours = new_keypair();
        let msg = b"provision message bytes".repeat(5);
        let (eph, body) = provision_encrypt(&ours.public_key, &msg).unwrap();
        assert_eq!(provision_decrypt(&ours.private_key, &eph, &body).unwrap(), msg);
        let mut bad = body.clone();
        bad[20] ^= 1;
        assert!(provision_decrypt(&ours.private_key, &eph, &bad).unwrap_err().contains("MAC"));
        let mut v2 = body;
        v2[0] = 2;
        assert!(provision_decrypt(&ours.private_key, &eph, &v2).is_err());
    }

    #[test]
    fn provisioning_known_keys() {
        // Fixed keys: the HKDF split and CBC layout stay as written (a regression vector).
        let ours = private_key(&[7u8; 32]).unwrap();
        let theirs = private_key(&[9u8; 32]).unwrap();
        let secret = agree(&theirs, &ours.public_key().unwrap()).unwrap();
        let (aes, mac_key) = provision_keys(&secret);
        let iv = [3u8; 16];
        let mut body = vec![1u8];
        body.extend_from_slice(&iv);
        body.extend(cbc_encrypt(&aes, &iv, b"hello").unwrap());
        let mac = hmac256(&mac_key, &[&body]);
        body.extend_from_slice(&mac);
        let plain = provision_decrypt(&ours, &theirs.public_key().unwrap().serialize(), &body).unwrap();
        assert_eq!(plain, b"hello");
        assert_eq!(body.len(), 1 + 16 + 16 + 32);
    }

    #[test]
    fn device_name_round_trip() {
        let id = new_keypair();
        let w = encrypt_device_name("Mosaik", &id.public_key).unwrap();
        assert_eq!(decrypt_device_name(&w, &id.private_key).unwrap(), "Mosaik");
        let other = new_keypair();
        assert!(decrypt_device_name(&w, &other.private_key).is_err());
    }

    #[test]
    fn kyber_round_trip() {
        let k = kyber_generate();
        assert_eq!(k.public.len(), 1569);
        assert_eq!(k.secret.len(), 3168);
        let (ct, ss) = kyber_encapsulate(&k.public).unwrap();
        assert_eq!(ct.len(), 1569);
        assert_eq!(kyber_decapsulate(&k.secret, &ct).unwrap(), ss);
        // First coefficient set to 4095, above the modulus 3329: refused.
        let mut bad = k.public.clone();
        bad[2] = 0xff;
        bad[3] |= 0x0f;
        assert!(kyber_encapsulate(&bad).is_err());
    }

    #[test]
    fn xeddsa_signature_verifies() {
        let id = new_keypair();
        let k = kyber_generate();
        let sig = sign(&id.private_key, &k.public).unwrap();
        assert!(id.public_key.verify_signature(&k.public, &sig));
        assert!(!id.public_key.verify_signature(&k.public[1..], &sig));
    }

    #[test]
    fn padding() {
        let p = pad(b"abc");
        assert_eq!(p.len(), 160);
        assert_eq!(unpad(&p).unwrap(), b"abc");
        assert_eq!(unpad(b"abc").unwrap_err(), "bad content padding");
        assert_eq!(unpad(&[1, 2, 0x80, 0, 0]).unwrap(), &[1, 2]);
    }
}
