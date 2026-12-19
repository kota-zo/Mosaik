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
            // A CHAT isn't always a plain text: an answer to a Snap is one too.
            match decode_text_contents(&plain)? {
                Some(text) => Ok(Some(ChatBody::Text(text))),
                None => Ok(contents_body(envelope, &plain)),
            }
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
        // SHARE (3)
        3 => Ok(Some(ChatBody::Status("Shared content".into()))),
        // STICKER (5), CREATIVE_TOOL_ITEM (17, the stickers of Snapchat's chat keyboard) and the
        // kinds with no reader of their own: whatever their contents hold that can be shown.
        5 | 15..=18 | 22..=29 | 33.. => {
            let Ok(Some(plain)) = decrypt_envelope_contents(envelope, destination, sender_uid, recipient_uid, fidelius, false) else {
                return Ok(Some(ChatBody::DeviceEncrypted));
            };
            Ok(Some(contents_body(envelope, &plain).unwrap_or_else(|| {
                // Its shape only, never its contents.
                log::info!("snapchat message of kind {content_type} not read: {}", shape_of(&plain, 0));
                match content_type {
                    5 | 17 => ChatBody::Status("Sticker".into()),
                    16 => ChatBody::Status("Live location".into()),
                    24 | 27 => ChatBody::Hidden("status"),
                    _ => ChatBody::Status(OPEN_ON_SNAPCHAT.into()),
                }
            })))
        }
        // Notices about the chat itself (an invite link, Family Center, a remix, a sticker cut
        // out, a place alert): kept, not shown.
        14 | 19 | 20 | 30..=32 => Ok(Some(ChatBody::Hidden("status"))),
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
    }
}

/// What stands for a message of a kind Mosaik can't show.
pub(crate) const OPEN_ON_SNAPCHAT: &str = "Message to open on Snapchat";

/// The body of a message's `Contents` besides a plain text: a sticker, an answer to a Snap, a
/// reaction to a place on the map. `None` when there is nothing to show from it.
fn contents_body(envelope: &[u8], contents: &[u8]) -> Option<ChatBody> {
    Fields::new(contents).flatten().find_map(|f| match f {
        (4, Value::Bytes(sticker)) => keyboard_sticker(envelope, sticker),
        (5, Value::Bytes(_)) => Some(ChatBody::Status("Shared content".into())),
        (7, Value::Bytes(reply)) => snap_reply(envelope, reply),
        (9, Value::Bytes(_)) => Some(ChatBody::Status("Location".into())),
        (13, Value::Bytes(_)) => Some(ChatBody::Status("Live location".into())),
        (14, Value::Bytes(item)) => creative_item(item),
        // Map reaction: `{1: emoji}`.
        (20, Value::Bytes(reaction)) => utf8(reaction, 1).map(ChatBody::Text),
        _ => None,
    })
}

fn utf8(data: &[u8], tag: u32) -> Option<String> {
    let b = bytes(data, tag).ok()??;
    str::from_utf8(b).ok().filter(|s| !s.is_empty()).map(str::to_owned)
}

/// An answer to a Snap: `{11: text, 12: media, 13: sticker, 14: share, 23: reaction}` beside the
/// Snap answered.
fn snap_reply(envelope: &[u8], reply: &[u8]) -> Option<ChatBody> {
    let sub = |tag| bytes(reply, tag).ok().flatten();
    if let Some(text) = sub(11).and_then(|t| utf8(t, 1)) {
        return Some(ChatBody::Text(text));
    }
    if let Some(media) = sub(12)
        && let (Some((content_id, location_id)), Some(m)) = (extract_bolt_ref(envelope), find_media_meta(media, 0)) {
            return Some(ChatBody::Media {
                content_id,
                location_id,
                is_video: m.media_type == 1 || m.media_type == 2,
                width: m.width,
                height: m.height,
                key: m.key,
                iv: m.iv,
            });
        }
    if let Some(sticker) = sub(13) {
        return Some(keyboard_sticker(envelope, sticker).unwrap_or_else(|| ChatBody::Status("Sticker".into())));
    }
    if sub(14).is_some() {
        return Some(ChatBody::Status("Shared content".into()));
    }
    sub(23).and_then(super::wire::reaction_emoji).map(ChatBody::Text)
}

/// A sticker picture at a plain address: no key.
fn sticker_at(url: String) -> ChatBody {
    ChatBody::Sticker { content_id: url, location_id: 0, key: Vec::new(), iv: Vec::new(), width: 0, height: 0 }
}

/// The picture of a Bitmoji sticker, where Snapchat's web client takes it.
fn bitmoji_url(comic: &str, avatar: &str, friend: Option<&str>) -> Option<String> {
    let friend = friend.filter(|f| !f.is_empty());
    let parts: Vec<&str> = [comic, avatar].into_iter().chain(friend).collect();
    // They go into an address: nothing but an identifier.
    let ok = |p: &&str| !p.is_empty() && p.len() <= 80 && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    parts.iter().all(|p| ok(p)).then(|| format!("https://cf-st.sc-cdn.net/3d/render/{}-v1.webp?scale=1&ua=2", parts.join("-")))
}

/// `Contents.sticker`: `{1: one of a pack, 2: made by someone, 3: an emoji}`, the pack's being
/// `{2: ID, 4: GIPHY address, 5: type (1 Bitmoji), 6: address in high resolution}`.
fn keyboard_sticker(envelope: &[u8], sticker: &[u8]) -> Option<ChatBody> {
    if let Some(emoji) = utf8(sticker, 3) {
        return Some(ChatBody::Text(emoji));
    }
    // Made by someone: its key here, its picture among the message's media.
    if let Some(made) = bytes(sticker, 2).ok().flatten() {
        let (content_id, location_id) = extract_bolt_ref(envelope)?;
        let m = find_media_meta(made, 0)?;
        return Some(ChatBody::Sticker { content_id, location_id, key: m.key, iv: m.iv, width: m.width, height: m.height });
    }
    let pack = bytes(sticker, 1).ok()??;
    let id = utf8(pack, 2).unwrap_or_default();
    // A Bitmoji's ID: `comic:…:avatar[:friend's avatar]`.
    let p: Vec<&str> = id.split(':').collect();
    if matches!(p.len(), 3 | 4)
        && let Some(url) = bitmoji_url(p[0], p[2], p.get(3).copied()) {
            return Some(sticker_at(url));
        }
    [6, 4].into_iter().filter_map(|tag| utf8(pack, tag)).find(|u| super::transport::is_media_host(u)).map(sticker_at)
}

/// `Contents.creative_tool_item`: `{2: item {2: entity}, 3: metadata}`. The entity is one of:
/// 1 Snapchat's sticker, 2 Bitmoji, 3 made by someone, 4 emoji, 5 GIPHY, 6 and 14 Cameo,
/// 13 Gfycat, 15 a set of reactions.
fn creative_item(item: &[u8]) -> Option<ChatBody> {
    let entity = bytes(bytes(item, 2).ok()??, 2).ok()??;
    let metadata = bytes(item, 3).ok().flatten().unwrap_or_default();
    sticker_entity(entity, metadata)
}

fn sticker_entity(entity: &[u8], metadata: &[u8]) -> Option<ChatBody> {
    Fields::new(entity).flatten().find_map(|f| match f {
        (1, Value::Bytes(s)) => media_content(bytes(s, 4).ok()??, None, 0, 0),
        (2, Value::Bytes(s)) => {
            // Its picture as the sender's app drew it, else drawn from the avatars.
            let who = bytes(metadata, 1).ok().flatten().unwrap_or_default();
            if let Some(url) = bytes(who, 4).ok().flatten().and_then(|m| utf8(m, 2)).filter(|u| super::transport::is_media_host(u)) {
                return Some(sticker_at(url));
            }
            bitmoji_url(&utf8(s, 1)?, &utf8(who, 1)?, utf8(who, 2).as_deref()).map(sticker_at)
        }
        // `{1: key, 2: iv (base64), 4: media, 6: width, 7: height}`
        (3, Value::Bytes(s)) => {
            // Snapchat for Android ends them with a line break.
            let part = |tag, len| utf8(s, tag).and_then(|b| B64.decode(b.trim()).ok()).filter(|b: &Vec<u8>| b.len() == len);
            media_content(bytes(s, 4).ok()??, Some((part(1, 32)?, part(2, 16)?)), dimension(s, 6), dimension(s, 7))
        }
        (4, Value::Bytes(s)) => emoji_of(s).map(ChatBody::Text),
        (5, Value::Bytes(s)) => media_content(bytes(s, 2).ok()??, None, dimension(s, 3), dimension(s, 4)),
        (6 | 14, Value::Bytes(s)) => media_content(bytes(s, 3).ok()??, None, 0, 0),
        (13 | 28, Value::Bytes(s)) => bolt_object_within(s, 0).map(|(content_id, location_id)| ChatBody::Sticker {
            content_id,
            location_id,
            key: Vec::new(),
            iv: Vec::new(),
            width: 0,
            height: 0,
        }),
        _ => None,
    })
}

fn dimension(data: &[u8], tag: u32) -> u32 {
    match only(data, tag) {
        Ok(Some(Value::Varint(v))) => u32::try_from(v).unwrap_or(0),
        _ => 0,
    }
}

/// `{1: thumbnail address, 2: address, 3: thumbnail Bolt object, 4: Bolt object}`
fn media_content(media: &[u8], key: Option<(Vec<u8>, Vec<u8>)>, width: u32, height: u32) -> Option<ChatBody> {
    let (content_id, location_id) = bytes(media, 4)
        .ok()
        .flatten()
        .and_then(|b| bolt_object_within(b, 0))
        .or_else(|| utf8(media, 2).filter(|u| super::transport::is_media_host(u)).map(|u| (u, 0)))?;
    let (key, iv) = key.unwrap_or_default();
    Some(ChatBody::Sticker { content_id, location_id, key, iv, width, height })
}

/// An emoji sent as a sticker: `{1: itself, 2: its code points in hexadecimal}`.
fn emoji_of(s: &[u8]) -> Option<String> {
    utf8(s, 1).filter(|e| !e.is_ascii()).or_else(|| {
        utf8(s, 2)?
            .split(['-', '_', ' '])
            .map(|h| u32::from_str_radix(h.trim_start_matches("U+").trim_start_matches("0x"), 16).ok().and_then(char::from_u32))
            .collect()
    })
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

    fn msg(tag: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        for mut n in [u32::from(tag) << 3 | 2, body.len() as u32] {
            while n > 0x7f {
                out.push((n & 0x7f) as u8 | 0x80);
                n >>= 7;
            }
            out.push(n as u8);
        }
        out.extend_from_slice(body);
        out
    }

    /// A message of `kind` whose contents are in clear.
    fn read(kind: u8, contents: &[u8]) -> Option<ChatBody> {
        let envelope = [vec![0x10, kind], msg(3, &msg(1, &[])), msg(4, contents)].concat();
        decode_envelope_with_fidelius(&envelope, &[], &[], &[], None).unwrap()
    }

    fn sticker(url: &str) -> Option<ChatBody> {
        Some(sticker_at(url.into()))
    }

    /// The stickers of Snapchat's chat keyboard (kind 17) were dropped without a trace.
    #[test]
    fn stickers_of_the_chat_keyboard_are_read() {
        let item = |entity: Vec<u8>, metadata: Vec<u8>| msg(14, &[msg(2, &msg(2, &entity)), msg(3, &metadata)].concat());
        let bolt = msg(4, &msg(4, &msg(2, b"abcdefghijklmnop")));
        let Some(ChatBody::Sticker { content_id, key, .. }) = read(17, &item(msg(1, &bolt), vec![])) else { panic!() };
        assert_eq!((content_id.as_str(), key.len()), ("abcdefghijklmnop", 0));
        // Bitmoji: drawn from the avatars, one or two.
        let who = msg(1, &[msg(1, b"av-1"), msg(2, b"fr_2")].concat());
        assert_eq!(read(17, &item(msg(2, &msg(1, b"100")), who)), sticker("https://cf-st.sc-cdn.net/3d/render/100-av-1-fr_2-v1.webp?scale=1&ua=2"));
        // GIPHY, with its size; another host is refused.
        let gif = |url: &[u8]| item(msg(5, &[msg(2, &msg(2, url)), vec![0x18, 20, 0x20, 10]].concat()), vec![]);
        let Some(ChatBody::Sticker { width: 20, height: 10, .. }) = read(17, &gif(b"https://media.giphy.com/a.gif")) else { panic!() };
        assert_eq!(read(17, &gif(b"https://example.com/a.gif")), Some(ChatBody::Status("Sticker".into())));
        assert_eq!(read(17, &item(msg(4, &msg(2, b"1f984")), vec![])), Some(ChatBody::Text("🦄".into())));
    }

    /// Cut out of a photo: its key is in base64, with a line break at the end from Android.
    #[test]
    fn a_made_sticker_is_read_with_its_key() {
        let made = |end: &str| {
            let (key, iv) = (B64.encode([7u8; 32]) + end, B64.encode([9u8; 16]) + end);
            let media = msg(4, &msg(4, &msg(2, b"abcdefghijklmnop")));
            let s = [msg(1, key.as_bytes()), msg(2, iv.as_bytes()), media, vec![0x30, 100, 0x38, 120]].concat();
            read(5, &msg(14, &msg(2, &msg(2, &msg(3, &s)))))
        };
        for end in ["", "\n"] {
            let Some(ChatBody::Sticker { content_id, key, iv, width: 100, height: 120, .. }) = made(end) else { panic!("{end:?}") };
            assert_eq!((content_id.as_str(), key, iv), ("abcdefghijklmnop", vec![7; 32], vec![9; 16]));
        }
    }

    #[test]
    fn stickers_of_a_pack_are_read() {
        let pack = |fields: Vec<u8>| msg(4, &msg(1, &fields));
        assert_eq!(read(5, &pack(msg(2, b"100:x:av"))), sticker("https://cf-st.sc-cdn.net/3d/render/100-av-v1.webp?scale=1&ua=2"));
        assert_eq!(read(5, &pack(msg(2, b"100:x:../av"))), Some(ChatBody::Status("Sticker".into())));
        assert_eq!(read(5, &pack(msg(4, b"https://media2.giphy.com/b.gif"))), sticker("https://media2.giphy.com/b.gif"));
        assert_eq!(read(5, &msg(4, &msg(3, "🦄".as_bytes()))), Some(ChatBody::Text("🦄".into())));
    }

    /// An answer to a Snap is a CHAT without a plain text: it left a hole in the chat.
    #[test]
    fn answers_to_a_snap_and_unknown_kinds_leave_no_hole() {
        assert_eq!(read(1, &msg(7, &msg(11, &msg(1, b"trop bien")))), Some(ChatBody::Text("trop bien".into())));
        assert_eq!(read(1, &msg(7, &msg(23, &[0x08, 2]))), Some(ChatBody::Text("😂".into())));
        assert_eq!(read(26, &msg(19, &[])), Some(ChatBody::Status(OPEN_ON_SNAPCHAT.into())));
        assert_eq!(read(60, &[]), Some(ChatBody::Status(OPEN_ON_SNAPCHAT.into())));
        assert_eq!(read(31, &[]), Some(ChatBody::Hidden("status")));
    }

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
