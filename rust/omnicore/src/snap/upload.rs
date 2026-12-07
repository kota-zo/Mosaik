//! Native Rust Bolt media upload + CreateContentMessage builders for Snapchat Snaps (photo/video
//! with timer or unlimited), Chat media (photo/video), and Voice notes — zero WebView.

use super::wire::{Fields, Value, WireResult, bytes, packet, put_bytes, put_id, put_num, unary};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use cbc::cipher::{BlockModeEncrypt, KeyIvInit, block_padding::Pkcs7};

/// Encrypts media bytes for Snapchat Bolt CDN using AES-256-CBC with PKCS7 padding.
/// Returns `(ciphertext, key_32, iv_16)`.
pub(crate) fn encrypt_bolt_media(plain: &[u8]) -> WireResult<(Vec<u8>, [u8; 32], [u8; 16])> {
    if plain.is_empty() {
        return Err("empty Snapchat media");
    }
    let mut key = [0u8; 32];
    let mut iv = [0u8; 16];
    getrandom::getrandom(&mut key).map_err(|_| "random media key failed")?;
    getrandom::getrandom(&mut iv).map_err(|_| "random media IV failed")?;
    let pad = 16 - (plain.len() % 16);
    let mut buf = vec![0u8; plain.len() + pad];
    buf[..plain.len()].copy_from_slice(plain);
    let enc = cbc::Encryptor::<aes::Aes256>::new_from_slices(&key, &iv)
        .map_err(|_| "invalid media cipher")?;
    let ct = enc
        .encrypt_padded::<Pkcs7>(&mut buf, plain.len())
        .map_err(|_| "media encryption failed")?;
    Ok((ct.to_vec(), key, iv))
}

/// Builds `snapchat.content.v2.MediaDeliveryService/getUploadLocations` gRPC-Web request:
/// `{ batchSize: 1, contentReferenceResultOption: CONTENT_OBJECT_ONLY (1), uploadUrlTypes: [DIRECT (0)], useZeroRatingDomainForGcsLocations: true }`.
pub(crate) fn get_upload_locations_request() -> WireResult<Vec<u8>> {
    let mut body = Vec::new();
    put_num(&mut body, 2, 1); // batchSize = 1
    put_num(&mut body, 4, 1); // contentReferenceResultOption = CONTENT_OBJECT_ONLY
    put_bytes(&mut body, 7, &[0]); // uploadUrlTypes = [DIRECT (0)] (packed varint)
    put_num(&mut body, 16, 1); // useZeroRatingDomainForGcsLocations = true
    packet(body)
}

/// Parses `GetUploadLocationsResponse` and returns `(upload_url, content_object_bytes)`.
pub(crate) fn decode_upload_location(response: &[u8]) -> WireResult<(String, Vec<u8>)> {
    let reply = unary(response)?;
    let loc = bytes(reply, 1)?.ok_or("missing Bolt upload location")?;
    let url_bytes = bytes(loc, 1)?.ok_or("missing Bolt upload URL")?;
    let url = std::str::from_utf8(url_bytes)
        .map_err(|_| "invalid Bolt upload URL")?
        .to_owned();
    if !url.starts_with("https://") {
        return Err("invalid Bolt upload URL scheme");
    }
    let content_ref = bytes(loc, 4)?.ok_or("missing Bolt content reference")?;
    // ContentReferenceResult: contentObject is typically field 2 (bytes), fallback to first non-URL bytes field.
    let mut content_obj: Option<Vec<u8>> = None;
    for f in Fields::new(content_ref).flatten() {
        if let (2, Value::Bytes(b)) = f
            && !b.is_empty() {
                content_obj = Some(b.to_vec());
                break;
            }
    }
    if content_obj.is_none() {
        for f in Fields::new(content_ref).flatten() {
            if let (_, Value::Bytes(b)) = f
                && b.len() >= 12 && !b.starts_with(b"https://") {
                    content_obj = Some(b.to_vec());
                    break;
                }
        }
    }
    let content_obj = content_obj.ok_or("missing Bolt contentObject")?;
    Ok((url, content_obj))
}

#[derive(Clone, Copy)]
pub(crate) enum MediaKind {
    /// Ephemeral Snap photo or video (`duration_secs`: `0` = unlimited / play once for video, `1..=10` = finite timer).
    Snap { is_video: bool, has_audio: bool, duration_secs: u32, duration_ms: u64, width: u32, height: u32 },
    /// Chat photo or video saved/inline in chat (`EXTERNAL_MEDIA`).
    ChatMedia { is_video: bool, width: u32, height: u32, duration_ms: u64 },
    /// Chat voice note (`NOTE`, audio/mp4).
    VoiceNote { duration_ms: u64 },
    /// A sticker (a picture with a transparent background, shown without a bubble).
    Sticker { width: u32, height: u32 },
}

/// Encodes `MediaMetadata` protobuf for SnapDoc / ExternalMedia / VoiceNote.
fn encode_media_metadata(
    media_type: u64, // 0=IMAGE, 1=VIDEO, 2=VIDEO_NO_SOUND, 4=AUDIO
    key: &[u8; 32],
    iv: &[u8; 16],
    width: u32,
    height: u32,
    duration_ms: u64,
    has_sound: bool,
    media_list_id: u64,
) -> Vec<u8> {
    let mut enc_v1 = Vec::new();
    put_bytes(&mut enc_v1, 1, B64.encode(key).as_bytes());
    put_bytes(&mut enc_v1, 2, B64.encode(iv).as_bytes());

    let mut enc_v2 = Vec::new();
    put_bytes(&mut enc_v2, 1, key);
    put_bytes(&mut enc_v2, 2, iv);

    let mut m = Vec::new();
    if media_type > 0 {
        put_num(&mut m, 2, media_type);
    }
    put_bytes(&mut m, 4, &enc_v1);
    if width > 0 && height > 0 {
        let mut dim = Vec::new();
        put_num(&mut dim, 1, u64::from(width));
        put_num(&mut dim, 2, u64::from(height));
        put_bytes(&mut m, 5, &dim);
    }
    if has_sound {
        put_num(&mut m, 12, 1);
    }
    if duration_ms > 0 {
        put_num(&mut m, 15, duration_ms);
    }
    if media_list_id > 0 {
        let mut mid = Vec::new();
        put_num(&mut mid, 1, media_list_id);
        put_bytes(&mut m, 18, &mid);
    }
    put_bytes(&mut m, 19, &enc_v2);
    put_num(&mut m, 20, 3); // assetType = RAW_MEDIA (3)
    m
}

/// Encodes a `SnapDoc` protobuf containing a single media playback layer.
fn encode_snapdoc(
    media_type: u64,
    ref_media_type: u64, // MediaReference.MediaType: 1=IMAGE, 2=VIDEO, 3=AUDIO
    content_object: &[u8],
    key: &[u8; 32],
    iv: &[u8; 16],
    width: u32,
    height: u32,
    duration_ms: u64,
    has_sound: bool,
    timer_secs: Option<u32>, // None = playOnce (chat media), Some(0) = infinite, Some(n) = n seconds
) -> Vec<u8> {
    let media_meta = encode_media_metadata(media_type, key, iv, width, height, duration_ms, has_sound, 1);
    let mut layer = Vec::new();
    put_bytes(&mut layer, 1, &media_meta); // PlaybackLayer.media

    let mut characteristics = Vec::new();
    match timer_secs {
        Some(0) => put_bytes(&mut characteristics, 1, &[]), // infinite
        Some(n) => put_num(&mut characteristics, 3, u64::from(n.clamp(1, 10))), // durationSeconds
        None => put_bytes(&mut characteristics, 2, &[]), // playOnce
    }
    if has_sound {
        put_num(&mut characteristics, 4, 1);
    }

    let mut playback = Vec::new();
    put_bytes(&mut playback, 1, &layer); // playbackLayers
    put_bytes(&mut playback, 2, &characteristics); // playbackCharacteristics

    let mut media_ref = Vec::new();
    put_bytes(&mut media_ref, 3, content_object);
    put_num(&mut media_ref, 6, 1); // mediaListId = 1
    put_num(&mut media_ref, 8, ref_media_type);

    let mut snapdoc = Vec::new();
    put_bytes(&mut snapdoc, 4, &media_ref); // mediaReferences (tag 34)
    put_bytes(&mut snapdoc, 5, &playback); // playback (tag 42)
    put_num(&mut snapdoc, 8, 2); // mediaListIdCounter = 2 (tag 64)
    snapdoc
}

/// Builds `CreateContentMessageRequest` for sending a Snap, Chat Media, or Voice Note.
#[allow(clippy::too_many_arguments)]
pub(crate) fn media_message_request(
    sender: &str,
    conversation: &str,
    version: i64,
    content_object: &[u8],
    key: &[u8; 32],
    iv: &[u8; 16],
    kind: MediaKind,
    resolution: u64,
    attempt: [u8; 16],
) -> WireResult<Vec<u8>> {
    if resolution == 0 {
        return Err("empty Snapchat send request ID");
    }
    let mut room = Vec::new();
    put_id(&mut room, 1, conversation)?;
    if let Ok(v) = u64::try_from(version)
        && v > 0
    {
        put_num(&mut room, 2, v);
    }
    let mut fidelius = Vec::new();
    put_bytes(&mut fidelius, 3, &[]);
    let mut destination = Vec::new();
    put_bytes(&mut destination, 1, &room);
    put_bytes(&mut destination, 99, &fidelius);

    let (content_type, save_policy, has_audio, ref_media_type, contents, feed_display_info) = match kind {
        MediaKind::Snap { is_video, has_audio, duration_secs, duration_ms, width, height } => {
            let mt = if is_video { if has_audio { 1 } else { 2 } } else { 0 };
            let rmt = if is_video { 2 } else { 1 };
            let timer = if is_video {
                if duration_secs == 0 { Some(0) } else { None }
            } else {
                Some(duration_secs)
            };
            let snapdoc = encode_snapdoc(mt, rmt, content_object, key, iv, width, height, duration_ms, has_audio, timer);
            let mut contents = Vec::new();
            put_bytes(&mut contents, 11, &snapdoc); // Contents.snapDoc
            let mut snap_disp = Vec::new();
            if has_audio {
                put_num(&mut snap_disp, 1, 1);
            }
            let mut fdi = Vec::new();
            put_bytes(&mut fdi, 1, &snap_disp); // FeedDisplayInfo.snapDisplayInfo
            (0u64, 3u64, has_audio, rmt, contents, Some(fdi))
        }
        MediaKind::ChatMedia { is_video, width, height, duration_ms } => {
            let mt = if is_video { 1 } else { 0 };
            let rmt = if is_video { 2 } else { 1 };
            let snapdoc = encode_snapdoc(mt, rmt, content_object, key, iv, width, height, duration_ms, is_video, None);
            let mut ext_media = Vec::new();
            put_bytes(&mut ext_media, 1, &snapdoc); // ExternalMedia.snapdoc (repeated)
            let mut contents = Vec::new();
            put_bytes(&mut contents, 3, &ext_media); // Contents.externalMedia
            (2u64, 2u64, is_video, rmt, contents, None)
        }
        MediaKind::VoiceNote { duration_ms } => {
            let meta = encode_media_metadata(4, key, iv, 0, 0, duration_ms, true, 1);
            let mut audio_note = Vec::new();
            put_bytes(&mut audio_note, 1, &meta); // AudioNote.note
            let mut note = Vec::new();
            put_bytes(&mut note, 1, &audio_note); // Note.audio
            let mut contents = Vec::new();
            put_bytes(&mut contents, 6, &note); // Contents.note
            (4u64, 2u64, true, 3u64, contents, None)
        }
        MediaKind::Sticker { width, height } => {
            let mut random = [0u8; 28];
            getrandom::getrandom(&mut random).map_err(|_| "No randomness for the Snapchat request.")?;
            let mut object = Vec::new();
            put_bytes(&mut object, 4, content_object);
            let mut id = Vec::new();
            for (tag, half) in [(1u8, &random[..8]), (2, &random[8..16])] {
                id.push(tag << 3 | 1); // fixed64
                id.extend_from_slice(half);
            }
            let mut media = Vec::new();
            put_bytes(&mut media, 1, B64.encode(key).as_bytes());
            put_bytes(&mut media, 2, B64.encode(iv).as_bytes());
            put_bytes(&mut media, 4, &object);
            put_bytes(&mut media, 5, &id);
            put_num(&mut media, 6, u64::from(width.max(1)));
            put_num(&mut media, 7, u64::from(height.max(1)));
            put_num(&mut media, 8, 2);
            let mut made = Vec::new();
            put_bytes(&mut made, 3, &media);
            let mut mark = vec![3u8];
            mark.extend_from_slice(&random[16..]);
            let mut inner = Vec::new();
            put_bytes(&mut inner, 2, &made);
            put_bytes(&mut inner, 6, &mark);
            let mut sticker = Vec::new();
            put_bytes(&mut sticker, 2, &inner);
            let mut contents = Vec::new();
            put_bytes(&mut contents, 14, &sticker);
            (5u64, 2u64, false, 1u64, contents, None)
        }
    };

    // ContentEnvelope.mediaReferenceLists (field 5)
    let mut media_ref = Vec::new();
    put_bytes(&mut media_ref, 3, content_object);
    put_num(&mut media_ref, 6, 1); // mediaListId = 1
    put_num(&mut media_ref, 8, ref_media_type);
    let mut ref_list = Vec::new();
    put_bytes(&mut ref_list, 1, &media_ref);

    let mut none = Vec::new();
    put_bytes(&mut none, 1, &[]);

    let mut envelope = Vec::new();
    if content_type > 0 {
        put_num(&mut envelope, 2, content_type);
    }
    put_bytes(&mut envelope, 3, &none);
    put_bytes(&mut envelope, 4, &contents);
    // A sticker's picture is only referenced inside it.
    let sticker = matches!(kind, MediaKind::Sticker { .. });
    if !sticker {
        put_bytes(&mut envelope, 5, &ref_list);
    }
    if sticker {
        put_bytes(&mut envelope, 6, &[]);
    }
    if has_audio {
        let mut display = Vec::new();
        put_num(&mut display, 1, 1);
        put_bytes(&mut envelope, 6, &display);
    }
    put_num(&mut envelope, 7, save_policy);
    if let Some(fdi) = feed_display_info {
        put_bytes(&mut envelope, 9, &fdi);
    }

    let mut attempt_id = Vec::new();
    put_bytes(&mut attempt_id, 1, &attempt);
    let mut blizzard = Vec::new();
    put_bytes(&mut blizzard, 1, &attempt_id);

    let mut body = Vec::new();
    put_id(&mut body, 1, sender)?;
    put_num(&mut body, 2, resolution);
    put_bytes(&mut body, 3, &destination);
    put_bytes(&mut body, 4, &envelope);
    put_bytes(&mut body, 8, &blizzard);
    packet(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The timer Mosaik sends (∞, seconds, a video played once) reads back from the Snap.
    #[test]
    fn snap_timer_reads_back() {
        let (key, iv) = ([7u8; 32], [9u8; 16]);
        for (timer, read) in [(Some(0), Some(0)), (Some(5), Some(5)), (Some(30), Some(10)), (None, None)] {
            let doc = encode_snapdoc(0, 1, b"content-object", &key, &iv, 0, 0, 0, false, timer);
            let mut contents = Vec::new();
            put_bytes(&mut contents, 11, &doc);
            assert_eq!(super::super::chat_text::snap_timer(&contents), read, "{timer:?}");
        }
        assert_eq!(super::super::chat_text::snap_timer(b""), None);
    }

    #[test]
    fn bolt_media_encrypt_decrypt_roundtrip() {
        let data = b"hello snapchat media bytes 1234567890";
        let (ct, key, iv) = encrypt_bolt_media(data).unwrap();
        let plain = super::super::chat_text::decrypt_bolt_media(&ct, &key, &iv).unwrap();
        assert_eq!(plain, data);
    }
}
