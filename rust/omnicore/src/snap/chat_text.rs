use super::fidelius::FideliusIdentity;
use super::wire::{ChatBody, Fields, Value, WireResult, bytes, decode_text_contents, only};
use aes_gcm::{Aes128Gcm, KeyInit, aead::Aead};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, block_padding::Pkcs7};

/// Decode only ordinary chats addressed to this session.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn decode_chat(envelope: &[u8]) -> WireResult<Option<ChatBody>> {
    if !matches!(only(envelope, 2)?, Some(Value::Varint(1))) {
        return Ok(None);
    }
    let Some(plain) = decrypt_envelope_contents(envelope, &[], &[], &[], None, true)? else {
        return Ok(Some(ChatBody::DeviceEncrypted));
    };
    if plain.is_empty() {
        return Ok(None);
    }
    Ok(decode_text_contents(&plain)?.map(ChatBody::Text))
}

/// Decrypt envelope contents: returns `Ok(Some(plain))` for plaintext / ClearTextEel /
/// Eel-with-cek / native Fidelius EEL decrypt, `Ok(None)` when Eel omits the content key and
/// cannot be decrypted with our Fidelius key, or `Err` on invalid/unsupported crypto.
fn decrypt_envelope_contents(
    envelope: &[u8],
    destination: &[u8],
    sender_uid: &[u8],
    recipient_uid: &[u8],
    fidelius: Option<&FideliusIdentity>,
    require_explicit_none: bool,
) -> WireResult<Option<Vec<u8>>> {
    let mut fields = Fields::new(bytes(envelope, 3)?.unwrap_or_default());
    let method = fields.next().transpose()?;
    if fields.next().transpose()?.is_some() {
        return Ok(Some(Vec::new()));
    }
    let contents = bytes(envelope, 4)?.unwrap_or_default();
    match method {
        Some((1, Value::Bytes([]))) => Ok(Some(contents.to_vec())),
        Some((1, Value::Bytes(_))) if !require_explicit_none => Ok(Some(contents.to_vec())),
        None if !require_explicit_none => Ok(Some(contents.to_vec())),
        // ClearTextMediaKeyEncryption (arm 4): contents itself is plaintext SnapDoc/Contents.
        Some((4, Value::Bytes(_))) if !require_explicit_none => Ok(Some(contents.to_vec())),
        Some((5, Value::Bytes(params))) => {
            if contents.len() < 16 {
                return Err("Truncated Snapchat encrypted chat");
            }
            if let Some(key) = bytes(params, 16)?.filter(|k| !k.is_empty()) {
                let iv = content_iv(params)?;
                return Ok(Some(decrypt(iv, key, contents)?));
            }
            // Not opened here: counted by reason, for the sync's log (see `fidelius::log_misses`).
            let miss = match fidelius {
                Some(fid) => match fid.decrypt_eel(params, destination, sender_uid, recipient_uid, contents) {
                    Ok(plain) => return Ok(Some(plain)),
                    Err(miss) => miss,
                },
                None => super::fidelius::EelMiss::NoKeyHere,
            };
            super::fidelius::note_miss(miss);
            Ok(None)
        }
        Some((6, Value::Bytes(params))) => {
            let key = bytes(params, 2)?.ok_or("Missing Snapchat chat key")?;
            Ok(Some(decrypt(content_iv(params)?, key, contents)?))
        }
        _ => Ok(Some(Vec::new())),
    }
}

/// Encrypt plaintext `Contents` protobuf bytes using Snapchat's ClearTextEelKeyEncryption (AES-128-GCM, arm 6).
#[allow(dead_code)]
pub(crate) fn encrypt_clear_text_eel(plain: &[u8]) -> WireResult<(Vec<u8>, [u8; 12], [u8; 16])> {
    let mut iv = [0u8; 12];
    let mut key = [0u8; 16];
    getrandom::getrandom(&mut iv).map_err(|_| "random IV failed")?;
    getrandom::getrandom(&mut key).map_err(|_| "random key failed")?;
    let cipher = Aes128Gcm::new_from_slice(&key).map_err(|_| "invalid key length")?;
    let ciphertext = cipher
        .encrypt((&iv).into(), plain)
        .map_err(|_| "Snapchat chat encryption failed")?;
    Ok((ciphertext, iv, key))
}

/// Decrypt a Bolt CDN media object (AES-256-CBC with PKCS7 padding).
#[allow(dead_code)]
pub(crate) fn decrypt_bolt_media(ciphertext: &[u8], key: &[u8], iv: &[u8]) -> WireResult<Vec<u8>> {
    if key.len() != 32 || iv.len() != 16 || ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
        return Err("Invalid Snapchat media cipher parameters");
    }
    let mut buf = ciphertext.to_vec();
    let dec = cbc::Decryptor::<aes::Aes256>::new_from_slices(key, iv)
        .map_err(|_| "Invalid Snapchat media key or IV")?;
    let plain = dec
        .decrypt_padded::<Pkcs7>(&mut buf)
        .map_err(|_| "Snapchat media decryption failed")?;
    Ok(plain.to_vec())
}

/// Try parsing a `BoltContentObject` (fields 2 = content_id, 6 = packed/varint location_id).
fn parse_bolt_object(co: &[u8]) -> Option<(String, u64)> {
    let mut cid: Option<String> = None;
    let mut loc: u64 = 0;
    for bo in Fields::new(co).flatten() {
        match bo {
            (2, Value::Bytes(id_bytes)) => {
                if let Ok(s) = str::from_utf8(id_bytes)
                    && !s.is_empty()
                        && s.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.'
                        })
                    {
                        cid = Some(s.to_owned());
                    }
            }
            (6, Value::Bytes(loc_bytes)) if !loc_bytes.is_empty() => {
                let mut val = 0u64;
                let mut shift = 0u32;
                for &b in loc_bytes {
                    // Past 64 bits there is nothing to add (and the shift would overflow).
                    if shift >= 64 {
                        break;
                    }
                    val |= u64::from(b & 0x7f) << shift;
                    if b & 0x80 == 0 {
                        break;
                    }
                    shift = shift.saturating_add(7);
                }
                if val > 0 {
                    loc = val;
                }
            }
            (6, Value::Varint(v)) if v > 0 => loc = v,
            _ => {}
        }
    }
    cid.map(|id| (id, loc))
}

/// Extract Bolt `(content_id, location_id)` or direct HTTPS URL from a `MediaReference` message.
fn parse_media_ref(media_ref: &[u8], fallback: &mut Option<(String, u64)>) -> Option<(String, u64)> {
    for rf in Fields::new(media_ref).flatten() {
        if rf.0 == 1 {
            if let Value::Bytes(url_bytes) = rf.1
                && let Ok(s) = str::from_utf8(url_bytes)
                    && s.starts_with("https://") && fallback.is_none() {
                        *fallback = Some((s.to_owned(), 0));
                    }
            continue;
        }
        if rf.0 != 3 {
            continue;
        }
        let Value::Bytes(content_obj_wrap) = rf.1 else { continue };
        // Direct raw BoltContentObject (no outer field-2 wrapper).
        if let Some((id, loc)) = parse_bolt_object(content_obj_wrap) {
            if !id.contains('.') {
                return Some((id, loc));
            }
            if fallback.is_none() {
                *fallback = Some((id, loc));
            }
        }
        for cf in Fields::new(content_obj_wrap).flatten() {
            let Value::Bytes(co) = cf.1 else { continue };
            if cf.0 == 2 {
                if let Some((id, loc)) = parse_bolt_object(co) {
                    if !id.contains('.') {
                        return Some((id, loc));
                    }
                    if fallback.is_none() {
                        *fallback = Some((id, loc));
                    }
                }
            } else if cf.0 == 3
                && let Ok(s) = str::from_utf8(co)
                    && s.starts_with("https://") && fallback.is_none() {
                        *fallback = Some((s.to_owned(), 0));
                    }
        }
    }
    None
}

/// Fallback: scan decrypted `Contents` / `SnapDoc` protobuf bytes for an embedded `MediaReference`
/// or `BoltContentObject` when `envelope.mediaReferenceLists` is omitted.
fn extract_bolt_ref_deep(data: &[u8], depth: u8) -> Option<(String, u64)> {
    if depth > 8 || data.is_empty() {
        return None;
    }
    let mut fallback: Option<(String, u64)> = None;
    if let Some(found) = parse_media_ref(data, &mut fallback) {
        return Some(found);
    }
    for f in Fields::new(data).flatten() {
        if let (_, Value::Bytes(sub)) = f
            && sub.len() >= 12
                && let Some(found) = extract_bolt_ref_deep(sub, depth + 1) {
                    return Some(found);
                }
    }
    fallback
}

/// Extract the primary Bolt `(content_id, location_id)` from `mediaReferenceLists` (field 5).
/// Prefers the base asset (without `.1020` thumbnail suffix) and decodes `contentObject` field 6
/// (packed varint/byte location ID, e.g. 92 = `0x5c` for EU `bg`, 4 = `d`, 8 = `h`).
fn extract_bolt_ref(envelope: &[u8]) -> Option<(String, u64)> {
    let mut fallback: Option<(String, u64)> = None;
    for f in Fields::new(envelope).flatten() {
        if f.0 != 5 {
            continue;
        }
        let Value::Bytes(list) = f.1 else { continue };
        for item in Fields::new(list).flatten() {
            if item.0 != 1 {
                continue;
            }
            let Value::Bytes(media_ref) = item.1 else { continue };
            if let Some(found) = parse_media_ref(media_ref, &mut fallback) {
                return Some(found);
            }
        }
    }
    fallback
}

/// Snapchat video/overlay Snaps decrypt to a STORED (uncompressed) ZIP archive containing
/// `media~...` (the real MP4/JPEG) and `overlay~...` (PNG caption/stickers).
/// Extracts the `media` entry using the ZIP Central Directory (handling data descriptors cleanly).
pub(crate) fn extract_zip_media(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 22 || &data[..4] != b"PK\x03\x04" {
        return None;
    }
    // Locate End of Central Directory record (PK\x05\x06) scanning backwards.
    let min_pos = data.len().saturating_sub(65_557);
    let mut eocd = None;
    let mut pos = data.len() - 22;
    loop {
        if &data[pos..pos + 4] == b"PK\x05\x06" {
            eocd = Some(pos);
            break;
        }
        if pos == min_pos {
            break;
        }
        pos -= 1;
    }
    let eocd = eocd?;
    let cd_size = u32::from_le_bytes(data[eocd + 12..eocd + 16].try_into().ok()?) as usize;
    let cd_off = u32::from_le_bytes(data[eocd + 16..eocd + 20].try_into().ok()?) as usize;
    if cd_off.checked_add(cd_size)? > data.len() {
        return None;
    }
    let mut cur = cd_off;
    let end = cd_off + cd_size;
    let mut best_media: Option<(usize, usize)> = None;
    let mut best_other: Option<(usize, usize)> = None;
    while cur + 46 <= end && &data[cur..cur + 4] == b"PK\x01\x02" {
        let method = u16::from_le_bytes(data[cur + 10..cur + 12].try_into().ok()?);
        let comp_size = u32::from_le_bytes(data[cur + 20..cur + 24].try_into().ok()?) as usize;
        let name_len = u16::from_le_bytes(data[cur + 28..cur + 30].try_into().ok()?) as usize;
        let extra_len = u16::from_le_bytes(data[cur + 30..cur + 32].try_into().ok()?) as usize;
        let comment_len = u16::from_le_bytes(data[cur + 32..cur + 34].try_into().ok()?) as usize;
        let lfh_off = u32::from_le_bytes(data[cur + 42..cur + 46].try_into().ok()?) as usize;
        let name_end = cur + 46 + name_len;
        if name_end > end {
            break;
        }
        let name = str::from_utf8(&data[cur + 46..name_end]).unwrap_or("").to_ascii_lowercase();
        cur = name_end + extra_len + comment_len;
        if method != 0 || comp_size == 0 || lfh_off.checked_add(30).is_none_or(|end| end > data.len()) || &data[lfh_off..lfh_off + 4] != b"PK\x03\x04" {
            continue;
        }
        let l_name = u16::from_le_bytes(data[lfh_off + 26..lfh_off + 28].try_into().ok()?) as usize;
        let l_extra = u16::from_le_bytes(data[lfh_off + 28..lfh_off + 30].try_into().ok()?) as usize;
        let payload_start = lfh_off + 30 + l_name + l_extra;
        let Some(payload_end) = payload_start.checked_add(comp_size) else { continue };
        if payload_end > data.len() {
            continue;
        }
        if name.starts_with("media") {
            best_media = Some((payload_start, payload_end));
            break;
        }
        if !name.starts_with("overlay") && best_other.is_none_or(|(a, b)| comp_size > (b - a)) {
            best_other = Some((payload_start, payload_end));
        }
    }
    let (start, finish) = best_media.or(best_other)?;
    Some(data[start..finish].to_vec())
}

/// Detect real MIME & filename extension from decrypted bytes so Android decoders always recognize
/// JPEGs, MP4 videos, and M4A voice notes cleanly.
pub(crate) fn sniff_mime(data: &[u8], fallback_mime: &str, fallback_name: &str) -> (String, String) {
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return ("image/jpeg".into(), "snap.jpg".into());
    }
    if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        return ("image/png".into(), "snap.png".into());
    }
    if data.starts_with(b"GIF8") {
        return ("image/gif".into(), "snap.gif".into());
    }
    if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        return ("image/webp".into(), "snap.webp".into());
    }
    if data.len() >= 8 && &data[4..8] == b"ftyp" {
        if fallback_mime.starts_with("audio/") {
            return ("audio/mp4".into(), "voice.m4a".into());
        }
        return ("video/mp4".into(), "snap.mp4".into());
    }
    (fallback_mime.to_string(), fallback_name.to_string())
}

/// Extract (key, iv) from a Snapchat MediaEncryptionInfo message (either raw 32/16 bytes in field 19,
/// base64 44/24 ASCII strings in field 4, or a direct compact `(1: key, 2: iv)` encryption block).
fn extract_key_iv(media_msg: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    // Prefer field 19 (raw 32-byte key + 16-byte iv).
    if let Ok(Some(raw_enc)) = bytes(media_msg, 19)
        && let (Ok(Some(k)), Ok(Some(iv))) = (bytes(raw_enc, 1), bytes(raw_enc, 2))
            && k.len() == 32 && iv.len() == 16 {
                return Some((k.to_vec(), iv.to_vec()));
            }
    // Fallback to field 4 (base64 key + base64 iv).
    if let Ok(Some(b64_enc)) = bytes(media_msg, 4)
        && let (Ok(Some(k_str)), Ok(Some(iv_str))) = (bytes(b64_enc, 1), bytes(b64_enc, 2))
            && let (Ok(k), Ok(iv)) = (B64.decode(k_str), B64.decode(iv_str))
                && k.len() == 32 && iv.len() == 16 {
                    return Some((k, iv));
                }
    // Direct compact MediaEncryptionInfo sub-message (raw 32+16 or base64 44+24).
    if media_msg.len() <= 160
        && let (Ok(Some(k)), Ok(Some(iv))) = (bytes(media_msg, 1), bytes(media_msg, 2)) {
            if k.len() == 32 && iv.len() == 16 {
                return Some((k.to_vec(), iv.to_vec()));
            }
            if k.len() == 44 && iv.len() == 24
                && let (Ok(kd), Ok(ivd)) = (B64.decode(k), B64.decode(iv))
                    && kd.len() == 32 && ivd.len() == 16 {
                        return Some((kd, ivd));
                    }
        }
    None
}

/// Extract media details from a nested Snapchat media descriptor (used in SnapDoc, ExternalMedia, and Note).
struct MediaMeta {
    media_type: u64,
    width: u32,
    height: u32,
    duration_ms: i64,
    key: Vec<u8>,
    iv: Vec<u8>,
}

fn find_media_meta(data: &[u8], depth: u8) -> Option<MediaMeta> {
    if depth > 12 || data.is_empty() {
        return None;
    }
    if let Some((key, iv)) = extract_key_iv(data) {
        let mut media_type = 0u64;
        let mut width = 0u32;
        let mut height = 0u32;
        let mut duration_ms = 0i64;
        for f in Fields::new(data).flatten() {
            match f {
                (2, Value::Varint(mt)) => media_type = mt,
                (5, Value::Bytes(dim)) => {
                    for df in Fields::new(dim).flatten() {
                        match df {
                            (1, Value::Varint(w)) => width = w as u32,
                            (2, Value::Varint(h)) => height = h as u32,
                            _ => {}
                        }
                    }
                }
                (15, Value::Varint(ms)) if duration_ms == 0 => duration_ms = ms as i64,
                _ => {}
            }
        }
        return Some(MediaMeta {
            media_type,
            width,
            height,
            duration_ms,
            key,
            iv,
        });
    }
    for f in Fields::new(data).flatten() {
        if let (_, Value::Bytes(sub)) = f
            && sub.len() >= 20
                && let Some(meta) = find_media_meta(sub, depth + 1) {
                    return Some(meta);
                }
    }
    None
}

/// A Snap's timer, from its decrypted `Contents`: `snapDoc` (11) → playback (5) →
/// characteristics (2), which hold `1` (no time limit), `3` (seconds) or `2` (a video played
/// once), as Mosaik's own sender writes them (see `upload::encode_snapdoc`).
pub(super) fn snap_timer(contents: &[u8]) -> Option<u32> {
    let doc = bytes(contents, 11).ok().flatten()?;
    let playback = bytes(doc, 5).ok().flatten()?;
    let traits = bytes(playback, 2).ok().flatten()?;
    if only(traits, 1).ok().flatten().is_some() {
        return Some(0);
    }
    match only(traits, 3).ok().flatten() {
        Some(Value::Varint(n)) if n > 0 => u32::try_from(n).ok(),
        _ => None,
    }
}

/// Decode all supported Snapchat message envelopes: CHAT, SNAP, SNAP_NOT_VIEWABLE, EXTERNAL_MEDIA, NOTE, STATUS.
#[allow(dead_code)]
pub(super) fn decode_envelope(envelope: &[u8]) -> WireResult<Option<ChatBody>> {
    decode_envelope_with_fidelius(envelope, &[], &[], &[], None)
}

pub(super) fn decode_envelope_with_fidelius(
    envelope: &[u8],
    destination: &[u8],
    sender_uid: &[u8],
    recipient_uid: &[u8],
    fidelius: Option<&FideliusIdentity>,
) -> WireResult<Option<ChatBody>> {
    let content_type = match only(envelope, 2)? {
        None => 0, // proto3 default: SNAP
        Some(Value::Varint(v)) => v,
        _ => return Ok(None),
    };
    let save_policy = match only(envelope, 7)? {
        Some(Value::Varint(v)) => v,
        _ => 0,
    };
    let has_audio = bytes(envelope, 6)?
        .and_then(|d| only(d, 1).ok().flatten())
        .is_some_and(|v| matches!(v, Value::Varint(n) if n != 0));
    match content_type {
        // CHAT
        1 => {
            note_text_save_policy(save_policy);
            let Some(plain) = decrypt_envelope_contents(envelope, destination, sender_uid, recipient_uid, fidelius, true)? else {
                return Ok(Some(ChatBody::DeviceEncrypted));
            };
            if plain.is_empty() {
                return Ok(None);
            }
            Ok(decode_text_contents(&plain)?.map(ChatBody::Text))
        }
        // SNAP (0)
        0 => {
            let plain = decrypt_envelope_contents(envelope, destination, sender_uid, recipient_uid, fidelius, false)
                .ok()
                .flatten()
                .unwrap_or_default();
            let (content_id, location_id) = extract_bolt_ref(envelope)
                .or_else(|| extract_bolt_ref_deep(&plain, 0))
                .unwrap_or_default();
            let meta = find_media_meta(&plain, 0);
            let timer_secs = snap_timer(&plain);
            // Any Snap with a Bolt reference and decrypted key/iv is viewable (regardless of save_policy);
            // non-ephemeral (LIFETIME = 2) or direct HTTPS Bolt assets are also viewable without AES keys.
            let viewable = !content_id.is_empty()
                && (meta.is_some() || (!plain.is_empty() && (save_policy == 2 || content_id.starts_with("https://"))));
            let (is_video, width, height, duration_ms, key, iv) = match meta {
                Some(m) => (m.media_type == 1 || m.media_type == 2 || has_audio, m.width, m.height, m.duration_ms, m.key, m.iv),
                None => (has_audio, 0, 0, 0, Vec::new(), Vec::new()),
            };
            Ok(Some(ChatBody::Snap {
                content_id,
                location_id,
                key,
                iv,
                is_video,
                has_audio,
                duration_ms,
                width,
                height,
                viewable,
                save_policy,
                timer_secs,
            }))
        }
        // SNAP_NOT_VIEWABLE (21)
        21 => Ok(Some(ChatBody::Snap {
            content_id: String::new(),
            location_id: 0,
            key: Vec::new(),
            iv: Vec::new(),
            is_video: false,
            has_audio,
            duration_ms: 0,
            width: 0,
            height: 0,
            viewable: false,
            save_policy: 1,
            timer_secs: None,
        })),
        // EXTERNAL_MEDIA (2)
        2 => {
            let Some(plain) = decrypt_envelope_contents(envelope, destination, sender_uid, recipient_uid, fidelius, false)? else {
                return Ok(Some(ChatBody::DeviceEncrypted));
            };
            let Some((content_id, location_id)) = extract_bolt_ref(envelope)
                .or_else(|| extract_bolt_ref_deep(&plain, 0))
            else {
                return Ok(None);
            };
            let (is_video, width, height, key, iv) = match find_media_meta(&plain, 0) {
                Some(m) => (m.media_type == 1 || m.media_type == 2 || has_audio, m.width, m.height, m.key, m.iv),
                None => (has_audio, 0, 0, Vec::new(), Vec::new()),
            };
            Ok(Some(ChatBody::Media {
                content_id,
                location_id,
                key,
                iv,
                is_video,
                width,
                height,
            }))
        }
        // NOTE / Voice Note (4)
        4 => {
            let Some((content_id, location_id)) = extract_bolt_ref(envelope) else {
                return Ok(None);
            };
            let Some(plain) = decrypt_envelope_contents(envelope, destination, sender_uid, recipient_uid, fidelius, false)? else {
                return Ok(Some(ChatBody::DeviceEncrypted));
            };
            let Some(m) = find_media_meta(&plain, 0) else {
                return Ok(None);
            };
            Ok(Some(ChatBody::VoiceNote {
                content_id,
                location_id,
                key: m.key,
                iv: m.iv,
                duration_ms: m.duration_ms,
            }))
        }
        // SHARE (3) / STICKER (5)
        3 => Ok(Some(ChatBody::Status("Shared content".into()))),
        5 => {
            let Ok(Some(plain)) = decrypt_envelope_contents(envelope, destination, sender_uid, recipient_uid, fidelius, false) else {
                return Ok(Some(ChatBody::DeviceEncrypted));
            };
            Ok(Some(sticker_of(&plain).unwrap_or_else(|| {
                // Another kind (Bitmoji, GIPHY): its shape only, never its contents.
                log::info!("snapchat sticker of another kind: {}", shape_of(&plain, 0));
                ChatBody::Status("Sticker".into())
            })))
        }
        // STATUS (6), 7, LOCATION (8), SAVE_TO_CAMERA_ROLL (9), SCREENSHOT (10), SCREEN_RECORD (11),
        // missed video (12) / audio (13) calls (Snapchat's ContentType).
        6..=13 => {
            if let Ok(Some(plain)) = decrypt_envelope_contents(envelope, destination, sender_uid, recipient_uid, fidelius, false)
                && let Some(status) = decode_status_message(&plain, content_type) {
                    return Ok(Some(status));
                }
            match content_type {
                8 => Ok(Some(ChatBody::Status("Location".into()))),
                9 => Ok(Some(ChatBody::Status("Saved to camera roll".into()))),
                10 => Ok(Some(ChatBody::Status("Took a screenshot of chat!".into()))),
                11 => Ok(Some(ChatBody::Status("Screen recorded chat!".into()))),
                12 => Ok(Some(ChatBody::Status("Missed video call".into()))),
                13 => Ok(Some(ChatBody::Status("Missed voice call".into()))),
                _ => Ok(None),
            }
        }
        _ => Ok(None),
    }
}

/// A made sticker: `Contents.f14.f2.f2.f3` holds `{1: key (base64), 2: iv (base64), 4: {4: {2: Bolt
/// object}}, 6: width, 7: height}`.
fn sticker_of(contents: &[u8]) -> Option<ChatBody> {
    let mut media = bytes(contents, 14).ok()??;
    for tag in [2, 2, 3] {
        media = bytes(media, tag).ok()??;
    }
    let (key, iv) = extract_key_iv(media)?;
    let (content_id, location_id) = bolt_object_within(bytes(media, 4).ok()??, 0)?;
    let dim = |tag| match only(media, tag) {
        Ok(Some(Value::Varint(v))) => v as u32,
        _ => 0,
    };
    Some(ChatBody::Sticker { content_id, location_id, key, iv, width: dim(6), height: dim(7) })
}

/// The first Bolt object under a message, from the outside in.
fn bolt_object_within(data: &[u8], depth: u8) -> Option<(String, u64)> {
    if let Some(found) = parse_bolt_object(data).filter(|(id, _)| id.len() >= 16) {
        return Some(found);
    }
    if depth > 4 {
        return None;
    }
    Fields::new(data).flatten().find_map(|f| match f.1 {
        Value::Bytes(sub) if sub.len() >= 18 => bolt_object_within(sub, depth + 1),
        _ => None,
    })
}

/// A message's field numbers, nested: enough to learn a new format from a log, without its data.
fn shape_of(data: &[u8], depth: u8) -> String {
    let mut out = String::new();
    for (tag, v) in Fields::new(data).flatten() {
        out.push_str(&format!(" {tag}"));
        if let Value::Bytes(b) = v {
            out.push_str(&format!("[{}]", b.len()));
            if depth < 5 && b.len() > 1 && Fields::new(b).all(|f| f.is_ok()) {
                out.push_str(&format!("{{{} }}", shape_of(b, depth + 1)));
            }
        }
    }
    out
}

/// Decodes Snapchat's `Contents.status_message` (field 8): a notice as Snapchat's chat shows it
/// (screenshots, screen recordings, saves, calls), or a status kept hidden. Group changes
/// (fields 3 to 6: members, name, a deletion, the creation) are hidden: their actor and target
/// aren't read, and a line without them isn't what Snapchat shows (a member update was shown
/// in a group, "Updated group members", where Snapchat's own chat shows nothing). The same for
/// a call's joins, leaves and refusals, which Snapchat's chat doesn't list.
fn decode_status_message(contents: &[u8], content_type: u64) -> Option<ChatBody> {
    let status = bytes(contents, 8).ok().flatten()?;
    let shown = |label: &str| Some(ChatBody::Status(label.into()));
    for f in Fields::new(status).flatten() {
        match f {
            // f1 = ScreenCaptureStatusMessage { f2=capture_type (0=screenshot, 1=screen_record), f3=source (0=chat, 1=snap) }
            (1, Value::Bytes(sub)) => {
                let mut kind = 0u64;
                let mut src = 0u64;
                for sf in Fields::new(sub).flatten() {
                    match sf {
                        (2, Value::Varint(v)) => kind = v,
                        (3, Value::Varint(v)) => src = v,
                        _ => {}
                    }
                }
                return shown(match (kind, src) {
                    (1, 1) => "Screen recorded a Snap!",
                    (1, _) => "Screen recorded chat!",
                    (_, 1) => "Took a screenshot of a Snap!",
                    _ => "Took a screenshot of chat!",
                });
            }
            // f2 = CallingStatusMessage { f1=status (0=started,1=ended,2=left,3=joined,4=missed,5=rejected), f2=type (0=audio,1=video) }
            (2, Value::Bytes(sub)) => {
                let mut st = 0u64;
                let mut video = false;
                for sf in Fields::new(sub).flatten() {
                    match sf {
                        (1, Value::Varint(v)) => st = v,
                        (2, Value::Varint(v)) => video = v != 0,
                        _ => {}
                    }
                }
                return match (st, video) {
                    (4, true) => shown("Missed video call"),
                    (4, false) => shown("Missed voice call"),
                    (1, true) => shown("Video call ended"),
                    (1, false) => shown("Voice call ended"),
                    (0, true) => shown("Started a video call"),
                    (0, false) => shown("Started a voice call"),
                    _ if content_type == 12 => shown("Missed video call"),
                    _ if content_type == 13 => shown("Missed voice call"),
                    _ => Some(ChatBody::Hidden("call")),
                };
            }
            (3, Value::Bytes(_)) => return Some(ChatBody::Hidden("group.members")),
            (4, Value::Bytes(_)) => return Some(ChatBody::Hidden("group.name")),
            (5, Value::Bytes(_)) => return Some(ChatBody::Hidden("deleted")),
            (6, Value::Bytes(_)) => return Some(ChatBody::Hidden("group.created")),
            (7, Value::Bytes(_)) => return shown("Saved to camera roll"),
            _ => {}
        }
    }
    None
}

/// The notices of older versions that are now hidden (see [decode_status_message]): their
/// stored rows are hidden on the next start.
pub(crate) const NOW_HIDDEN: [&str; 5] = ["Updated group members", "Renamed the group", "Deleted a message", "Created the group", "Call"];

/// The save policies texts arrive with, logged once each: Mosaik's own texts leave it unset
/// (`send_ack::text_request`), and the logs say what Snapchat's apps put there instead.
fn note_text_save_policy(policy: u64) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEEN: AtomicU64 = AtomicU64::new(0);
    let bit = 1u64 << policy.min(63);
    if SEEN.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        log::info!("snapchat text: save policy {policy} seen");
    }
}

fn content_iv(parameters: &[u8]) -> WireResult<&[u8; 12]> {
    bytes(parameters, 1)?
        .unwrap_or_default()
        .try_into()
        .map_err(|_| "Invalid Snapchat chat nonce")
}

fn decrypt(iv: &[u8; 12], key: &[u8], ciphertext: &[u8]) -> WireResult<Vec<u8>> {
    let cipher = Aes128Gcm::new_from_slice(key).map_err(|_| "Invalid Snapchat chat key length")?;
    cipher
        .decrypt(iv.into(), ciphertext)
        .map_err(|_| "Snapchat chat authentication failed")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTENTS: &[u8] = b"\x12\x09\x0a\x07bonjour";
    const NONCE: &[u8] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    const KEY: &[u8] = &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
    // Independently generated AES-128-GCM vector for the synthetic Contents above.
    const CIPHERTEXT: &[u8] = &[
        129, 101, 173, 201, 4, 116, 153, 62, 36, 167, 19, 123, 250, 2, 116, 197, 15, 209, 228, 217, 191, 199, 177, 217,
        138, 244, 142,
    ];

    fn bytes(field: u8, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        super::super::wire::put_bytes(&mut out, u32::from(field), data);
        out
    }

    fn envelope(kind: u8, encryption: &[u8], payload: &[u8]) -> Vec<u8> {
        [vec![0x10, kind], bytes(3, encryption), bytes(4, payload)].concat()
    }

    fn encrypted(nonce: &[u8], key: &[u8], ciphertext: &[u8]) -> Vec<u8> {
        let parameters = [bytes(1, nonce), bytes(2, key)].concat();
        envelope(1, &bytes(6, &parameters), ciphertext)
    }

    #[test]
    fn statuses_snapchat_does_not_show_are_hidden() {
        let status = |inner: Vec<u8>| bytes(8, &inner);
        // A screenshot of chat and a missed video call: shown, in Snapchat's words.
        let shot = status(bytes(1, &[0x10, 0, 0x18, 0]));
        assert_eq!(decode_status_message(&shot, 10), Some(ChatBody::Status("Took a screenshot of chat!".into())));
        let missed = status(bytes(2, &[0x08, 4, 0x10, 1]));
        assert_eq!(decode_status_message(&missed, 12), Some(ChatBody::Status("Missed video call".into())));
        // A group's member update, rename, deletion, creation: hidden, never "Updated group members".
        for (field, what) in [(3, "group.members"), (4, "group.name"), (5, "deleted"), (6, "group.created")] {
            assert_eq!(decode_status_message(&status(bytes(field, &[0x08, 1])), 6), Some(ChatBody::Hidden(what)));
        }
        // Someone joining a call: hidden; its "missed" content type still says so.
        let joined = status(bytes(2, &[0x08, 3]));
        assert_eq!(decode_status_message(&joined, 6), Some(ChatBody::Hidden("call")));
        assert_eq!(decode_status_message(&joined, 13), Some(ChatBody::Status("Missed voice call".into())));
        // Nothing in it: no status.
        assert_eq!(decode_status_message(&status(vec![]), 6), None);
    }

    #[test]
    fn reads_both_received_chat_encodings() {
        for input in [envelope(1, &bytes(1, &[]), CONTENTS), encrypted(NONCE, KEY, CIPHERTEXT)] {
            assert_eq!(decode_chat(&input).unwrap(), Some(ChatBody::Text("bonjour".into())));
        }
    }

    #[test]
    fn requires_authenticated_content_and_valid_parameters() {
        let mut corrupt = CIPHERTEXT.to_vec();
        *corrupt.last_mut().unwrap() ^= 1;
        for input in [
            encrypted(NONCE, KEY, &corrupt),
            encrypted(&NONCE[..8], KEY, CIPHERTEXT),
            encrypted(NONCE, &KEY[..8], CIPHERTEXT),
        ] {
            assert!(decode_chat(&input).is_err());
        }
    }

    #[test]
    fn eel_uses_only_a_content_key_supplied_with_this_message() {
        let params = [bytes(1, NONCE), bytes(2, &[8; 16]), bytes(3, &[9; 33])].concat();
        let received = |p: &[u8], c: &[u8]| envelope(1, &bytes(5, p), c);
        assert_eq!(
            decode_chat(&received(&params, CIPHERTEXT)),
            Ok(Some(ChatBody::DeviceEncrypted))
        );
        let with_key = [params.as_slice(), &bytes(16, KEY)].concat();
        assert_eq!(
            decode_chat(&received(&with_key, CIPHERTEXT)),
            Ok(Some(ChatBody::Text("bonjour".into())))
        );
        assert!(decode_chat(&received(&with_key, &[0; 32])).is_err());
        assert!(decode_chat(&received(&[with_key, bytes(16, KEY)].concat(), CIPHERTEXT)).is_err());
        assert!(decode_chat(&received(&params, CONTENTS)).is_err());
        assert!(decode_chat(&received(&params, &[])).is_err());
        assert_ne!(
            decode_chat(&envelope(0, &bytes(5, &params), CIPHERTEXT)),
            Ok(Some(ChatBody::DeviceEncrypted))
        );
    }

    #[test]
    fn skips_other_content_and_unsupported_encryption() {
        let clear = bytes(1, &[]);
        for input in [
            envelope(0, &clear, CONTENTS),
            envelope(2, &clear, CONTENTS),
            envelope(1, &[], CONTENTS),
            envelope(1, &bytes(2, &[]), CONTENTS),
            envelope(1, &bytes(1, &[1]), CONTENTS),
            envelope(1, &[bytes(5, &[]), clear].concat(), CONTENTS),
        ] {
            assert_eq!(decode_chat(&input), Ok(None));
        }
    }

    #[test]
    fn extracts_stored_zip_snap_media_and_sniffs_formats() {
        // Minimal stored ZIP containing overlay~abc.png + media~abc.mp4
        let overlay = b"\x89PNG\r\n\x1a\noverlay";
        let media = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom";
        let mut zip = Vec::new();
        let mut cd = Vec::new();
        for (name, body) in [("overlay~1", overlay.as_slice()), ("media~1", media.as_slice())] {
            let lfh_off = zip.len() as u32;
            let n = name.as_bytes();
            let sz = body.len() as u32;
            zip.extend_from_slice(b"PK\x03\x04");
            zip.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            zip.extend_from_slice(&sz.to_le_bytes());
            zip.extend_from_slice(&sz.to_le_bytes());
            zip.extend_from_slice(&(n.len() as u16).to_le_bytes());
            zip.extend_from_slice(&0u16.to_le_bytes());
            zip.extend_from_slice(n);
            zip.extend_from_slice(body);

            cd.extend_from_slice(b"PK\x01\x02");
            cd.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            cd.extend_from_slice(&sz.to_le_bytes());
            cd.extend_from_slice(&sz.to_le_bytes());
            cd.extend_from_slice(&(n.len() as u16).to_le_bytes());
            cd.extend_from_slice(&[0u8; 12]);
            cd.extend_from_slice(&lfh_off.to_le_bytes());
            cd.extend_from_slice(n);
        }
        let cd_off = zip.len() as u32;
        let cd_len = cd.len() as u32;
        zip.extend_from_slice(&cd);
        zip.extend_from_slice(b"PK\x05\x06");
        zip.extend_from_slice(&[0, 0, 0, 0, 2, 0, 2, 0]);
        zip.extend_from_slice(&cd_len.to_le_bytes());
        zip.extend_from_slice(&cd_off.to_le_bytes());
        zip.extend_from_slice(&[0, 0]);

        let extracted = extract_zip_media(&zip).expect("must extract media~ entry");
        assert_eq!(extracted, media);
        assert_eq!(sniff_mime(&extracted, "image/jpeg", "snap.jpg"), ("video/mp4".into(), "snap.mp4".into()));
        assert_eq!(sniff_mime(b"\xFF\xD8\xFF\xE0xxxx", "application/octet-stream", "x"), ("image/jpeg".into(), "snap.jpg".into()));
        assert_eq!(sniff_mime(&extracted, "audio/mp4", "voice.m4a"), ("audio/mp4".into(), "voice.m4a".into()));
    }
}
