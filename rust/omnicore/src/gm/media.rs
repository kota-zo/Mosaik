//! Photos, videos and files of Google Messages: they go through Google's upload server
//! encrypted with a key of their own (AES-256-GCM in chunks), the key travelling in the
//! message. Written from the behaviour of Google Messages for web, with mautrix-gmessages
//! (AGPL) read as a description only.
//!
//! - The encrypted form: a 0, then the chunk size as a power of two (15: 32 KiB), then the
//!   chunks, each a 12-byte nonce, the ciphertext and its 16-byte tag. A chunk's associated
//!   data is 5 bytes: 1 for the last chunk (else 0), then its index (big-endian u32).
//! - Download: GET `/upload` with `x-goog-download-metadata`, base64 of {attachment ID,
//!   encrypted, the auth message}.
//! - Upload: a resumable upload started with the auth message and the phone's device (base64
//!   of a protobuf), then the whole file sent to the URL the answer gives; Google answers with
//!   the media's ID.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::Aes256Gcm;

use crate::tt::pb;

pub const UPLOAD_URL: &str = "https://instantmessaging-pa.googleapis.com/upload";

/// The chunk size of what we send (as Google Messages for web does).
const OUT_CHUNK_LOG2: u8 = 15;
/// The largest chunk size we accept (4 MiB): a bigger one is a broken file.
const MAX_CHUNK_LOG2: u8 = 22;
const NONCE: usize = 12;
const TAG: usize = 16;

fn aad(index: u32, last: bool) -> [u8; 5] {
    let mut a = [0u8; 5];
    a[0] = last as u8;
    a[1..].copy_from_slice(&index.to_be_bytes());
    a
}

/// Encrypts a file under `key` (32 bytes) in Google's chunked form.
pub fn encrypt(key: &[u8], data: &[u8]) -> Vec<u8> {
    let cipher = Aes256Gcm::new_from_slice(key).expect("32-byte key");
    let size = (1usize << OUT_CHUNK_LOG2) - NONCE - TAG;
    let count = data.len().div_ceil(size);
    let mut out = Vec::with_capacity(2 + data.len() + count * (NONCE + TAG));
    out.extend_from_slice(&[0, OUT_CHUNK_LOG2]);
    for (i, chunk) in data.chunks(size).enumerate() {
        let mut nonce = [0u8; NONCE];
        getrandom::getrandom(&mut nonce).expect("random");
        let a = aad(i as u32, i + 1 == count);
        let ct = cipher.encrypt((&nonce).into(), Payload { msg: chunk, aad: &a }).expect("gcm");
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ct);
    }
    out
}

/// Opens a file encrypted in Google's chunked form; None when the key doesn't fit or the
/// file is cut.
pub fn decrypt(key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    if data.len() < 2 || data[0] != 0 || data[1] > MAX_CHUNK_LOG2 {
        return None;
    }
    let size = 1usize << data[1];
    if size <= NONCE + TAG {
        return None;
    }
    let body = &data[2..];
    let count = body.len().div_ceil(size);
    let mut out = Vec::with_capacity(body.len());
    for (i, chunk) in body.chunks(size).enumerate() {
        if chunk.len() < NONCE + TAG {
            return None;
        }
        let (nonce, ct) = chunk.split_at(NONCE);
        let nonce: [u8; NONCE] = nonce.try_into().ok()?;
        let a = aad(i as u32, i + 1 == count);
        out.extend(cipher.decrypt((&nonce).into(), Payload { msg: ct, aad: &a }).ok()?);
    }
    Some(out)
}

/// The MIME type of one of Google's media formats (MediaFormats), when the message has none.
pub fn mime_of_format(f: u64) -> &'static str {
    match f {
        1 | 2 => "image/jpeg",
        3 => "image/png",
        4 => "image/gif",
        5 => "image/wbmp",
        6 => "image/bmp",
        7 => "image/*",
        8 => "video/mp4",
        9 => "video/3gpp2",
        10 => "video/3gpp",
        11 => "video/webm",
        12 => "video/x-matroska",
        13 => "video/*",
        14 => "audio/aac",
        15 => "audio/amr",
        16 => "audio/mp3",
        17 => "audio/mpeg",
        18 => "audio/mpg",
        19 => "audio/mp4",
        20 => "audio/mp4-latm",
        21 => "audio/3gpp",
        22 => "audio/ogg",
        23 => "audio/*",
        24 => "text/vcard",
        25 => "application/pdf",
        26 => "text/plain",
        27 => "text/html",
        28 => "application/msword",
        29 => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        30 => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        31 => "application/vnd.ms-powerpoint",
        32 => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        33 => "application/vnd.ms-excel",
        34 => "application/vnd.android.package-archive",
        35 => "application/zip",
        36 => "application/java-archive",
        38 | 39 | 41 => "text/x-calendar",
        40 | 42 => "text/calendar",
        _ => "application/octet-stream",
    }
}

/// The media format Google expects for a MIME type (the general one of its kind otherwise).
pub fn format_of_mime(mime: &str) -> u64 {
    let exact = match mime {
        "image/jpeg" => 1,
        "image/jpg" => 2,
        "image/png" => 3,
        "image/gif" => 4,
        "image/wbmp" => 5,
        "image/bmp" | "image/x-ms-bmp" => 6,
        "video/mp4" => 8,
        "video/3gpp2" => 9,
        "video/3gpp" => 10,
        "video/webm" => 11,
        "video/x-matroska" => 12,
        "audio/aac" => 14,
        "audio/amr" => 15,
        "audio/mp3" => 16,
        "audio/mpeg" => 17,
        "audio/mpg" => 18,
        "audio/mp4" => 19,
        "audio/mp4-latm" => 20,
        "audio/3gpp" => 21,
        "audio/ogg" => 22,
        "text/vcard" | "text/x-vcard" => 24,
        "application/pdf" => 25,
        "text/plain" => 26,
        "text/html" => 27,
        "application/msword" => 28,
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => 29,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => 30,
        "application/vnd.ms-powerpoint" => 31,
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => 32,
        "application/vnd.ms-excel" => 33,
        "application/vnd.android.package-archive" => 34,
        "application/zip" => 35,
        "application/java-archive" => 36,
        "text/x-calendar" => 38,
        "text/calendar" => 40,
        _ => 0,
    };
    if exact != 0 {
        return exact;
    }
    match mime.split('/').next().unwrap_or_default() {
        "image" => 7,
        "video" => 13,
        "audio" => 23,
        "text" => 26,
        _ => 37,
    }
}

/// The `x-goog-download-metadata` of a download: base64 of {{attachment ID, encrypted}, auth}.
pub fn download_metadata(media_id: &str, auth: &[u8]) -> String {
    use base64::Engine as _;
    let mut info = vec![];
    pb::bytes(&mut info, 1, media_id.as_bytes());
    pb::num(&mut info, 2, 1);
    let mut req = vec![];
    pb::bytes(&mut req, 1, &info);
    pb::bytes(&mut req, 2, auth);
    base64::engine::general_purpose::STANDARD.encode(req)
}

/// The body that starts an upload: base64 of {attachment type 1, auth, the phone's device}.
pub fn upload_start_body(auth: &[u8], mobile: &[u8]) -> String {
    use base64::Engine as _;
    let mut req = vec![];
    pb::num(&mut req, 1, 1);
    pb::bytes(&mut req, 2, auth);
    pb::bytes(&mut req, 3, mobile);
    base64::engine::general_purpose::STANDARD.encode(req)
}

/// The media ID in the upload's final answer (protobuf, sometimes sent as base64).
pub fn uploaded_id(body: &[u8]) -> Option<String> {
    use base64::Engine as _;
    let text = std::str::from_utf8(body).ok().map(str::trim);
    let decoded = text
        .filter(|t| !t.is_empty() && t.len() % 4 == 0 && t.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=')))
        .and_then(|t| base64::engine::general_purpose::STANDARD.decode(t).ok());
    let raw = decoded.as_deref().unwrap_or(body);
    let id = pb::Msg::parse(raw).msg(1).str(1);
    (!id.is_empty()).then_some(id)
}

/// The MediaContent of a message we send.
pub fn content(media_id: &str, key: &[u8], name: &str, size: usize, mime: &str) -> Vec<u8> {
    let mut m = vec![];
    pb::num(&mut m, 1, format_of_mime(mime));
    pb::bytes(&mut m, 2, media_id.as_bytes());
    pb::bytes(&mut m, 4, name.as_bytes());
    pb::num(&mut m, 5, size as u64);
    pb::bytes(&mut m, 11, key);
    pb::bytes(&mut m, 14, mime.as_bytes());
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_go_through_in_chunks_and_come_back() {
        let key = [7u8; 32];
        for len in [0usize, 1, 32_740, 32_741, 100_000] {
            let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let sealed = encrypt(&key, &data);
            assert_eq!(&sealed[..2], &[0, 15]);
            assert_eq!(decrypt(&key, &sealed).as_deref(), Some(data.as_slice()), "length {len}");
        }
        let sealed = encrypt(&key, &[1u8; 70_000]);
        // The wrong key, a cut file, a chunk moved: refused.
        assert!(decrypt(&[8u8; 32], &sealed).is_none());
        assert!(decrypt(&key, &sealed[..sealed.len() - 40_000]).is_none());
        assert!(decrypt(&key, &[1, 15]).is_none());
    }

    #[test]
    fn formats_and_types() {
        assert_eq!(format_of_mime("image/jpeg"), 1);
        assert_eq!(format_of_mime("image/heic"), 7);
        assert_eq!(format_of_mime("application/x-thing"), 37);
        assert_eq!(mime_of_format(format_of_mime("video/mp4")), "video/mp4");
        assert_eq!(mime_of_format(99), "application/octet-stream");
    }

    #[test]
    fn the_upload_answer_gives_the_media_id() {
        let mut media = vec![];
        pb::bytes(&mut media, 1, b"MEDIA-ID");
        pb::num(&mut media, 2, 3);
        let mut resp = vec![];
        pb::bytes(&mut resp, 1, &media);
        assert_eq!(uploaded_id(&resp).as_deref(), Some("MEDIA-ID"));
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&resp);
        assert_eq!(uploaded_id(b64.as_bytes()).as_deref(), Some("MEDIA-ID"));
        assert_eq!(uploaded_id(b""), None);
    }
}
