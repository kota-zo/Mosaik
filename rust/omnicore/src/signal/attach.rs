//! Attachments: encrypted on the sender's phone, kept on Signal's CDNs, and described in the
//! message by an AttachmentPointer (where, the 64-byte key, the digest). Blob = IV (16) ‖
//! AES-256-CBC (PKCS#7) of the file padded with zeros to a size bucket ‖ HMAC-SHA256 (32) of
//! what comes before, keyed by the key's second half; the digest is SHA-256 of the whole blob.

use sha2::{Digest, Sha256};

use super::content::Attachment;
use super::crypto::{self, Res};

/// The CDN host of a pointer's `cdn_number`.
pub fn url(a: &Attachment) -> String {
    // The key comes from the sender: only the characters Signal's keys use go into the path
    // (no "/", "?", "#" or ".." to send the request elsewhere on the CDN).
    let key: String = a.cdn_key.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '=')).collect();
    let host = match a.cdn_number {
        0 | 1 => "cdn.signal.org",
        n => return format!("https://cdn{n}.signal.org/attachments/{key}"),
    };
    if key.is_empty() { format!("https://{host}/attachments/{}", a.cdn_id) } else { format!("https://{host}/attachments/{key}") }
}

/// The size a file is padded to before encryption (buckets 5 % apart, at least 541 bytes).
pub fn padded_size(n: usize) -> usize {
    if n <= 1 {
        return 541;
    }
    let p = 1.05f64.powf(((n as f64).ln() / 1.05f64.ln()).ceil()).floor() as usize;
    p.max(541).max(n)
}

/// The file of a downloaded blob: MAC, digest (when the pointer has one), then decryption.
pub fn decrypt(blob: &[u8], key: &[u8], digest: &[u8], size: u64) -> Res<Vec<u8>> {
    if key.len() != 64 {
        return Err("attachment: bad key".into());
    }
    if blob.len() < 16 + 16 + 32 {
        return Err("attachment cut short".into());
    }
    let (body, mac) = blob.split_at(blob.len() - 32);
    if !crypto::ct_eq(&crypto::hmac256(&key[32..], &[body]), mac) {
        return Err("attachment: bad MAC".into());
    }
    if !digest.is_empty() && !crypto::ct_eq(&Sha256::digest(blob), digest) {
        return Err("attachment: bad digest".into());
    }
    let mut plain = crypto::cbc_decrypt(&key[..32], &body[..16], &body[16..])?;
    if size > 0 && (size as usize) <= plain.len() {
        plain.truncate(size as usize);
    }
    Ok(plain)
}

/// (blob, key, digest) of a file to upload.
pub fn encrypt(plain: &[u8]) -> Res<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let key = crypto::random::<64>().to_vec();
    let iv = crypto::random::<16>();
    let mut padded = plain.to_vec();
    padded.resize(padded_size(plain.len()), 0);
    let mut blob = iv.to_vec();
    blob.extend(crypto::cbc_encrypt(&key[..32], &iv, &padded)?);
    let mac = crypto::hmac256(&key[32..], &[&blob]);
    blob.extend_from_slice(&mac);
    let digest = Sha256::digest(&blob).to_vec();
    Ok((blob, key, digest))
}

/// The largest attachment downloaded (Signal's apps send up to 100 MB).
pub const MAX_DOWNLOAD: u64 = 128 << 20;
/// The largest long-text file, fetched as soon as its message comes.
pub const MAX_LONG_TEXT: u64 = 2 << 20;

/// Downloads and decrypts an attachment.
pub async fn download(http: &reqwest::Client, a: &Attachment) -> Res<Vec<u8>> {
    download_at_most(http, a, MAX_DOWNLOAD).await
}

/// Downloads and decrypts an attachment of at most `max` bytes (the encrypted file can be a
/// little larger: padding, IV and MAC); a larger one is refused, read no further.
pub async fn download_at_most(http: &reqwest::Client, a: &Attachment, max: u64) -> Res<Vec<u8>> {
    let too_big = || "This attachment is too large to download.".to_string();
    if a.size > max {
        return Err(too_big());
    }
    let limit = padded_size(max as usize) as u64 + 16 + 16 + 32;
    let mut resp = http.get(url(a)).send().await.map_err(|e| format!("attachment download: {e}"))?;
    if !resp.status().is_success() {
        return Err(match resp.status().as_u16() {
            404 | 403 => "This attachment is no longer on Signal's servers.".into(),
            s => format!("attachment download: HTTP {s}"),
        });
    }
    if resp.content_length().is_some_and(|n| n > limit) {
        return Err(too_big());
    }
    let mut blob = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("attachment download: {e}"))? {
        if (blob.len() + chunk.len()) as u64 > limit {
            return Err(too_big());
        }
        blob.extend_from_slice(&chunk);
    }
    open(&blob, a)
}

/// A downloaded attachment, decrypted and checked: by its digest, or (attachments of a
/// transferred history) by the file's own hash.
pub fn open(blob: &[u8], a: &Attachment) -> Res<Vec<u8>> {
    let plain = decrypt(blob, &a.key, &a.digest, a.size)?;
    if !a.plaintext_hash.is_empty() && !crypto::ct_eq(&Sha256::digest(&plain), &a.plaintext_hash) {
        return Err("attachment: bad hash".into());
    }
    Ok(plain)
}

/// Uploads an encrypted blob with the form the chat server gave (GET /v4/attachments/form/upload):
/// CDN 3 takes one TUS "creation with upload" request, CDN 2 a resumable upload session.
/// Returns (cdn number, cdn key).
pub async fn upload(http: &reqwest::Client, form: &serde_json::Value, blob: Vec<u8>) -> Res<(u32, String)> {
    let cdn = form["cdn"].as_u64().unwrap_or(0) as u32;
    let key = form["key"].as_str().unwrap_or_default().to_string();
    let location = form["signedUploadLocation"].as_str().unwrap_or_default();
    if key.is_empty() || location.is_empty() {
        return Err("Signal gave no upload address".into());
    }
    let mut headers = reqwest::header::HeaderMap::new();
    if let Some(h) = form["headers"].as_object() {
        for (k, v) in h {
            if let (Ok(n), Some(Ok(v))) = (reqwest::header::HeaderName::from_bytes(k.as_bytes()), v.as_str().map(reqwest::header::HeaderValue::from_str)) {
                headers.insert(n, v);
            }
        }
    }
    let fail = |what: &str, e: String| format!("attachment upload ({what}): {e}");
    match cdn {
        3 => {
            use base64::Engine as _;
            // The form gives its own Upload-Metadata now: a second one made the CDN refuse
            // the upload ("upload-metadata entries must have keys"). Ours only without it.
            if !headers.contains_key("upload-metadata") {
                let meta = format!("filename {}", base64::engine::general_purpose::STANDARD.encode(&key));
                if let Ok(v) = reqwest::header::HeaderValue::from_str(&meta) {
                    headers.insert("upload-metadata", v);
                }
            }
            let r = http
                .post(location)
                .headers(headers)
                .header("Tus-Resumable", "1.0.0")
                .header("Upload-Length", blob.len().to_string())
                .header("Content-Type", "application/offset+octet-stream")
                .body(blob)
                .send()
                .await
                .map_err(|e| fail("tus", e.to_string()))?;
            if !r.status().is_success() {
                let status = r.status();
                let why: String = r.text().await.unwrap_or_default().chars().take(160).collect();
                return Err(fail("tus", format!("HTTP {status} {why}")));
            }
        }
        _ => {
            let r = http
                .post(location)
                .headers(headers)
                .header("Content-Type", "application/octet-stream")
                // An empty body, said so (Google's resumable uploads want a length).
                .body(Vec::<u8>::new())
                .send()
                .await
                .map_err(|e| fail("session", e.to_string()))?;
            let session = r.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string);
            let Some(session) = session.filter(|_| r.status().is_success()) else {
                return Err(fail("session", format!("HTTP {}", r.status())));
            };
            let r = http.put(&session).header("Content-Type", "application/octet-stream").body(blob).send().await.map_err(|e| fail("put", e.to_string()))?;
            if !r.status().is_success() {
                return Err(fail("put", format!("HTTP {}", r.status())));
            }
        }
    }
    Ok((cdn, key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_checks() {
        let file = b"a photo".repeat(100);
        let (blob, key, digest) = encrypt(&file).unwrap();
        assert_eq!(blob.len(), 16 + (padded_size(file.len()) / 16 + 1) * 16 + 32);
        assert_eq!(decrypt(&blob, &key, &digest, file.len() as u64).unwrap(), file);
        let mut bad = blob.clone();
        bad[20] ^= 1;
        assert!(decrypt(&bad, &key, &digest, 0).unwrap_err().contains("MAC"));
        assert!(decrypt(&blob, &key, &[0; 32], 0).unwrap_err().contains("digest"));
    }

    #[test]
    fn padding_buckets() {
        assert_eq!(padded_size(1), 541);
        assert_eq!(padded_size(541), 541);
        assert_eq!(padded_size(542), 568);
        assert!(padded_size(1_000_000) >= 1_000_000 && padded_size(1_000_000) < 1_050_001);
    }

    #[test]
    fn cdn_urls() {
        let a = Attachment { cdn_number: 3, cdn_key: "abc".into(), ..Default::default() };
        assert_eq!(url(&a), "https://cdn3.signal.org/attachments/abc");
        let a = Attachment { cdn_number: 0, cdn_id: 42, ..Default::default() };
        assert_eq!(url(&a), "https://cdn.signal.org/attachments/42");
    }
}
