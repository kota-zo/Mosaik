//! Password encryption as Meta's web login pages do it before a password leaves the browser
//! (`EnvelopeEncryption` + `FBBrowserPasswordEncryption` in their scripts): a fresh AES-256-GCM
//! key encrypts the password (zero IV, the timestamp as additional data), and a libsodium
//! sealed box carries that key to the server's X25519 public key.
//!
//! The result is `#PWD_INSTAGRAM_BROWSER:10:<ts>:<base64>` on instagram.com and
//! `#PWD_BROWSER:5:<ts>:<base64>` on messenger.com / facebook.com, where the base64 holds
//! `[1, key_id, len(sealed) as u16 LE, sealed key (80 bytes), GCM tag (16), ciphertext]`.

use aes_gcm::{Aes256Gcm, KeyInit, aead::{Aead, Payload}};
use base64::Engine as _;

/// The sealed AES key: 32 bytes plus the sealed box's 48 bytes of overhead.
const SEALED_LEN: usize = 32 + 48;

/// The envelope around `plaintext` for the server key `key_id`/`public_key_hex`.
pub fn envelope(key_id: u8, public_key_hex: &str, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
    let pk = hex32(public_key_hex).ok_or("the login page's public key is not 32 bytes of hex")?;
    let mut key = [0u8; 32];
    getrandom::getrandom(&mut key).map_err(|e| e.to_string())?;
    let sealed = crypto_box::PublicKey::from(pk).seal(&mut crypto_box::aead::OsRng, &key).map_err(|_| "sealed box failed")?;
    if sealed.len() != SEALED_LEN {
        return Err("sealed key has the wrong length".into());
    }
    let ct = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| e.to_string())?
        .encrypt((&[0u8; 12]).into(), Payload { msg: plaintext, aad })
        .map_err(|_| "AES-GCM failed")?;
    let (body, tag) = ct.split_at(ct.len() - 16);
    let mut out = Vec::with_capacity(4 + SEALED_LEN + ct.len());
    out.extend_from_slice(&[1, key_id, (sealed.len() & 0xff) as u8, (sealed.len() >> 8) as u8]);
    out.extend_from_slice(&sealed);
    out.extend_from_slice(tag);
    out.extend_from_slice(body);
    Ok(out)
}

/// `tag:version:ts:base64(envelope)`, as the login form sends it.
pub fn encrypt_password(tag: &str, version: &str, key_id: u8, public_key_hex: &str, password: &str, ts: u64) -> Result<String, String> {
    let ts = ts.to_string();
    let env = envelope(key_id, public_key_hex, password.as_bytes(), ts.as_bytes())?;
    Ok(format!("{tag}:{version}:{ts}:{}", base64::engine::general_purpose::STANDARD.encode(env)))
}

/// The native Instagram Android app's password envelope (`#PWD_INSTAGRAM:4:<ts>:<base64>`),
/// which differs from the web one above: the AES-256-GCM key (random, 12-byte random IV, the
/// timestamp as additional data) is carried to the server with RSA-PKCS1v1.5, not a sealed box.
///
/// The base64 holds `[1, key_id, iv (12), len(rsa block) as u16 LE, rsa block, GCM tag (16),
/// ciphertext]`. `pub_key` is the server's RSA public key as the `ig-set-password-encryption-pub-key`
/// header gives it (base64 of a PEM or DER SubjectPublicKeyInfo, or a raw PEM/DER string).
pub fn native_envelope(key_id: u8, pub_key: &str, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>, String> {
    let rsa = parse_rsa_public_key(pub_key)?;
    let mut key = [0u8; 32];
    getrandom::getrandom(&mut key).map_err(|e| e.to_string())?;
    let mut iv = [0u8; 12];
    getrandom::getrandom(&mut iv).map_err(|e| e.to_string())?;
    let ct = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| e.to_string())?
        .encrypt((&iv).into(), Payload { msg: plaintext, aad })
        .map_err(|_| "AES-GCM failed")?;
    let (body, tag) = ct.split_at(ct.len() - 16);
    let rsa_block = rsa
        .encrypt(&mut crypto_box::aead::OsRng, rsa::Pkcs1v15Encrypt, &key)
        .map_err(|e| format!("RSA encrypt failed: {e}"))?;
    if rsa_block.len() > u16::MAX as usize {
        return Err("RSA block too long".into());
    }
    let mut out = Vec::with_capacity(1 + 1 + 12 + 2 + rsa_block.len() + 16 + body.len());
    out.push(1);
    out.push(key_id);
    out.extend_from_slice(&iv);
    out.extend_from_slice(&[(rsa_block.len() & 0xff) as u8, (rsa_block.len() >> 8) as u8]);
    out.extend_from_slice(&rsa_block);
    out.extend_from_slice(tag);
    out.extend_from_slice(body);
    Ok(out)
}

/// `#PWD_INSTAGRAM:4:<ts>:<base64(native_envelope)>`, as the native app's login sends it.
pub fn encrypt_password_native(key_id: u8, pub_key: &str, password: &str, ts: u64) -> Result<String, String> {
    let ts = ts.to_string();
    let env = native_envelope(key_id, pub_key, password.as_bytes(), ts.as_bytes())?;
    Ok(format!("#PWD_INSTAGRAM:4:{ts}:{}", base64::engine::general_purpose::STANDARD.encode(env)))
}

/// Reads the server RSA public key: the header value may be base64 of a PEM or DER key, or a
/// raw PEM/DER key. Tries, in order: raw PEM, base64 → PEM, base64 → DER (SPKI then PKCS#1).
fn parse_rsa_public_key(s: &str) -> Result<rsa::RsaPublicKey, String> {
    use rsa::pkcs1::DecodeRsaPublicKey;
    use rsa::pkcs8::DecodePublicKey;
    let s = s.trim();
    if s.contains("BEGIN") {
        if let Ok(k) = rsa::RsaPublicKey::from_public_key_pem(s) {
            return Ok(k);
        }
        if let Ok(k) = rsa::RsaPublicKey::from_pkcs1_pem(s) {
            return Ok(k);
        }
    }
    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(s) {
        if let Ok(text) = std::str::from_utf8(&bytes) {
            if text.contains("BEGIN") {
                if let Ok(k) = rsa::RsaPublicKey::from_public_key_pem(text.trim()) {
                    return Ok(k);
                }
                if let Ok(k) = rsa::RsaPublicKey::from_pkcs1_pem(text.trim()) {
                    return Ok(k);
                }
            }
        }
        if let Ok(k) = rsa::RsaPublicKey::from_public_key_der(&bytes) {
            return Ok(k);
        }
        if let Ok(k) = rsa::RsaPublicKey::from_pkcs1_der(&bytes) {
            return Ok(k);
        }
    }
    Err("the login key is not a readable RSA public key".into())
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn hex32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens an envelope the way the server does, with the matching secret key.
    fn open(sk: &crypto_box::SecretKey, env: &[u8], aad: &[u8]) -> Vec<u8> {
        assert_eq!(env[0], 1);
        let n = env[2] as usize | (env[3] as usize) << 8;
        assert_eq!(n, SEALED_LEN);
        let key = sk.unseal(&env[4..4 + n]).expect("unseal");
        let (tag, body) = env[4 + n..].split_at(16);
        let ct = [body, tag].concat();
        Aes256Gcm::new_from_slice(&key).unwrap().decrypt((&[0u8; 12]).into(), Payload { msg: &ct, aad }).expect("gcm")
    }

    #[test]
    fn round_trip() {
        let sk = crypto_box::SecretKey::from([7u8; 32]);
        let hex: String = sk.public_key().as_bytes().iter().map(|b| format!("{b:02x}")).collect();
        let s = encrypt_password("#PWD_INSTAGRAM_BROWSER", "10", 3, &hex, "hunter2 é", 1_700_000_000).unwrap();
        let parts: Vec<&str> = s.splitn(4, ':').collect();
        assert_eq!(&parts[..3], &["#PWD_INSTAGRAM_BROWSER", "10", "1700000000"]);
        let env = base64::engine::general_purpose::STANDARD.decode(parts[3]).unwrap();
        assert_eq!(env[1], 3);
        assert_eq!(env.len(), 4 + SEALED_LEN + 16 + "hunter2 é".len());
        assert_eq!(open(&sk, &env, b"1700000000"), "hunter2 é".as_bytes());
    }

    #[test]
    fn rejects_bad_key() {
        assert!(envelope(1, "abcd", b"x", b"1").is_err());
        assert!(envelope(1, &"zz".repeat(32), b"x", b"1").is_err());
    }

    #[test]
    fn native_round_trip() {
        use rsa::pkcs8::EncodePublicKey;
        // The server's keypair; the app is given the public half (as base64 DER here).
        let priv_key = rsa::RsaPrivateKey::new(&mut crypto_box::aead::OsRng, 1024).unwrap();
        let der = rsa::RsaPublicKey::from(&priv_key).to_public_key_der().unwrap();
        let pub_b64 = base64::engine::general_purpose::STANDARD.encode(der.as_bytes());

        let s = encrypt_password_native(7, &pub_b64, "hunter2 é", 1_700_000_000).unwrap();
        let parts: Vec<&str> = s.splitn(4, ':').collect();
        assert_eq!(&parts[..3], &["#PWD_INSTAGRAM", "4", "1700000000"]);
        let env = base64::engine::general_purpose::STANDARD.decode(parts[3]).unwrap();
        assert_eq!(env[0], 1);
        assert_eq!(env[1], 7);
        let iv: [u8; 12] = env[2..14].try_into().unwrap();
        let rsa_len = env[14] as usize | (env[15] as usize) << 8;
        let rsa_block = &env[16..16 + rsa_len];
        let rest = &env[16 + rsa_len..];
        let (tag, body) = rest.split_at(16);
        // The server opens it: RSA to get the AES key, then AES-GCM with the timestamp as AAD.
        let key = priv_key.decrypt(rsa::Pkcs1v15Encrypt, rsa_block).unwrap();
        let ct = [body, tag].concat();
        let msg = Aes256Gcm::new_from_slice(&key)
            .unwrap()
            .decrypt((&iv).into(), Payload { msg: &ct, aad: b"1700000000" })
            .unwrap();
        assert_eq!(msg, "hunter2 é".as_bytes());
    }

    #[test]
    fn native_rejects_bad_key() {
        assert!(encrypt_password_native(1, "not a key", "x", 1).is_err());
    }
}
