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
}
