//! USDID: the per-device signing identity the native app registers before it will log in.
//!
//! The app makes a P-256 key once, registers a "USDID" (a device-scoped uuid) by sending a
//! small signed JWS to `graphql_www`, and from then on signs an `x-meta-usdid` header on every
//! request. Without this the credential endpoint rejects the login (an edge 429), which is why
//! the login must do it before `send_login_request`.
//!
//! Written from the app's own calls and a maintained reference read only as a spec (the ES256
//! signing, the token shape), never copied.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use p256::pkcs8::EncodePublicKey;
use serde_json::json;

/// A fresh P-256 signing key; returns it with its private scalar base64 (std) for storage.
pub fn new_key() -> (SigningKey, String) {
    let key = SigningKey::random(&mut rand_core::OsRng);
    let b64 = STANDARD.encode(key.to_bytes());
    (key, b64)
}

/// Reloads a signing key from the stored base64 (std) private scalar.
pub fn load_key(priv_b64: &str) -> Option<SigningKey> {
    let bytes = STANDARD.decode(priv_b64.trim()).ok()?;
    SigningKey::from_bytes(bytes.as_slice().into()).ok()
}

/// The public key as a base64 (std) SubjectPublicKeyInfo DER, the form the registration carries.
pub fn public_key_pkix_b64(key: &SigningKey) -> Option<String> {
    let der = key.verifying_key().to_public_key_der().ok()?;
    Some(STANDARD.encode(der.as_bytes()))
}

/// ES256 over `value`: SHA-256 then ECDSA, as an ASN.1 DER signature, base64url (no pad).
fn sign_b64url(key: &SigningKey, value: &str) -> String {
    let sig: Signature = key.sign(value.as_bytes());
    URL_SAFE_NO_PAD.encode(sig.to_der().as_bytes())
}

/// The `x-meta-usdid` header: `<usdid>.<exp_unix>.<signature of "<usdid>.<exp_unix>">`.
pub fn usdid_header(usdid: &str, key: &SigningKey) -> String {
    let exp = now_secs() + 3600;
    let signed = format!("{usdid}.{exp}");
    let signature = sign_b64url(key, &signed);
    format!("{signed}.{signature}")
}

/// The USDID registration JWS: a `{payload, signatures:[{protected, signature}]}` token, each
/// part base64url (no pad), signed with the device key.
pub fn registration_token(usdid: &str, key_id: &str, key: &SigningKey, app_id: &str) -> Option<String> {
    let pub_b64 = public_key_pkix_b64(key)?;
    let now = now_secs();
    let encode = |v: &serde_json::Value| URL_SAFE_NO_PAD.encode(v.to_string());
    let payload = encode(&json!({
        "sub": usdid, "iat": now, "aud": app_id, "exp": now + 3600,
        "pub": pub_b64, "alg": "ES256",
    }));
    let protected = encode(&json!({
        "typ": "JWT", "alg": "ES256", "kid": key_id, "aid": app_id, "ver": "1",
    }));
    let signature = sign_b64url(key, &format!("{protected}.{payload}"));
    Some(encode(&json!({
        "payload": payload,
        "signatures": [{"protected": protected, "signature": signature}],
    })))
}

/// A fresh key id: 32 random bytes, base64url (no pad), as the app makes one.
pub fn new_key_id() -> String {
    let mut bytes = [0u8; 32];
    rand_core::RngCore::fill_bytes(&mut rand_core::OsRng, &mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_round_trips_and_signs() {
        let (key, b64) = new_key();
        let reloaded = load_key(&b64).expect("reload");
        // Same key signs the same value to the same signature (deterministic? ECDSA is not, so
        // instead verify both public keys match).
        assert_eq!(public_key_pkix_b64(&key), public_key_pkix_b64(&reloaded));
    }

    #[test]
    fn usdid_header_has_three_parts() {
        let (key, _) = new_key();
        let h = usdid_header("device-uuid", &key);
        let parts: Vec<&str> = h.split('.').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], "device-uuid");
        assert!(parts[1].parse::<i64>().unwrap() > 0);
        assert!(!parts[2].is_empty());
    }

    #[test]
    fn registration_token_is_three_b64url_fields() {
        let (key, _) = new_key();
        let token = registration_token("usdid", "keyid", &key, "567067343352427").expect("token");
        // The token decodes to an object with payload + signatures.
        let bytes = URL_SAFE_NO_PAD.decode(&token).expect("b64url");
        let v: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert!(v.get("payload").is_some());
        assert!(v["signatures"][0]["protected"].is_string());
        assert!(v["signatures"][0]["signature"].is_string());
    }

    #[test]
    fn key_id_is_43_chars() {
        // 32 bytes base64url no-pad = 43 chars.
        assert_eq!(new_key_id().len(), 43);
    }
}
