//! Native Rust Bolt media upload + CreateContentMessage builders for Snapchat Snaps (photo/video
//! with timer or unlimited), Chat media (photo/video), and Voice notes — zero WebView.

use super::fidelius::{Seal, Sealed};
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

/// Snapchat's media types in a `MediaReference` (its `MediaType`). They are not the ones of the
/// media's own metadata (0 a picture, 1 a video, 2 a GIF).
const REF_IMAGE: u64 = 2;
const REF_VIDEO: u64 = 3;
const REF_AUDIO: u64 = 5;
const REF_VIDEO_NO_AUDIO: u64 = 9;

/// The media's key and IV as base64 text, `{1, 2}`.
fn base64_key(key: &[u8; 32], iv: &[u8; 16]) -> Vec<u8> {
    let mut enc = Vec::new();
    put_bytes(&mut enc, 1, B64.encode(key).as_bytes());
    put_bytes(&mut enc, 2, B64.encode(iv).as_bytes());
    enc
}

/// A picture or a video as Snapchat Web's `SnapDoc` holds it: Snaps and the chat's photos and
/// videos differ only by their timer.
struct Doc {
    is_video: bool,
    has_sound: bool,
    width: u32,
    height: u32,
    duration_ms: u64,
    /// `None` = played once, `Some(0)` = no time limit, `Some(n)` = n seconds.
    timer_secs: Option<u32>,
}

/// Encodes a `SnapDoc` with one media layer, with the fields Snapchat Web gives it (14.33.0).
/// The media's file is not in it: its `mediaId` (18) is the place of its reference in the
/// envelope's media lists, 0 for the only one, which isn't written.
fn encode_snapdoc(doc: &Doc, key: &[u8; 32], iv: &[u8; 16], now_ms: i64) -> Vec<u8> {
    let mut media = Vec::new();
    if doc.is_video {
        put_num(&mut media, 2, 1); // type: VIDEO, with or without sound (2 is a GIF)
    }
    put_bytes(&mut media, 4, &base64_key(key, iv));
    if doc.width > 0 && doc.height > 0 {
        let mut dim = Vec::new();
        put_num(&mut dim, 1, u64::from(doc.width));
        put_num(&mut dim, 2, u64::from(doc.height));
        put_bytes(&mut media, 5, &dim);
    }
    if doc.has_sound {
        put_num(&mut media, 12, 1);
    }
    if doc.duration_ms > 0 {
        put_num(&mut media, 15, doc.duration_ms);
    }
    put_bytes(&mut media, 18, &[]); // mediaId
    let mut raw_key = Vec::new();
    put_bytes(&mut raw_key, 1, key);
    put_bytes(&mut raw_key, 2, iv);
    put_bytes(&mut media, 19, &raw_key);
    put_num(&mut media, 20, 3); // assetType = RAW_MEDIA
    put_num(&mut media, 22, 1); // displayOrientation = UP
    let mut layer = Vec::new();
    put_bytes(&mut layer, 1, &media); // PlaybackLayer.media

    let mut characteristics = Vec::new();
    if doc.has_sound {
        put_num(&mut characteristics, 5, 1);
    }
    match doc.timer_secs {
        Some(0) => put_bytes(&mut characteristics, 6, &[]),
        None => put_bytes(&mut characteristics, 7, &[]),
        Some(n) => put_num(&mut characteristics, 8, u64::from(n.clamp(1, 10))),
    }

    let mut playback = Vec::new();
    put_bytes(&mut playback, 1, &layer); // playbackLayers
    put_bytes(&mut playback, 2, &characteristics); // playbackCharacteristics

    let mut snapdoc = Vec::new();
    let ref_type = if doc.is_video { REF_VIDEO } else { REF_IMAGE };
    let mut own_ref = Vec::new();
    put_num(&mut own_ref, 6, 1);
    put_num(&mut own_ref, 8, ref_type);
    put_bytes(&mut snapdoc, 4, &own_ref); // mediaReferences
    put_bytes(&mut snapdoc, 5, &playback);
    put_num(&mut snapdoc, 8, 2); // mediaListIdCounter
    put_bytes(&mut snapdoc, 13, &[]); // attachments: none
    if let Ok(now) = u64::try_from(now_ms)
        && now > 0
    {
        let mut timing = Vec::new();
        put_num(&mut timing, 4, now); // sendStartTimestampMs
        put_bytes(&mut snapdoc, 17, &timing);
    }
    let mut provenance = Vec::new();
    put_num(&mut provenance, 1, 7); // sourceSystem = SNAPCHAT_WEB_APP
    put_bytes(&mut snapdoc, 22, &provenance);
    snapdoc
}

/// The message's file in the envelope, `{3: Bolt object, 8: type}`. A second one would say its
/// place (6: 1).
fn media_reference(content_object: &[u8], media_type: u64) -> Vec<u8> {
    let mut media_ref = Vec::new();
    put_bytes(&mut media_ref, 3, content_object);
    put_num(&mut media_ref, 8, media_type);
    media_ref
}

/// `Note.audio.note`: an older metadata message than the SnapDoc's, with other numbers (the
/// length is field 13 here, 15 there).
fn encode_voice_note(key: &[u8; 32], iv: &[u8; 16], duration_ms: u64) -> Vec<u8> {
    let mut meta = Vec::new();
    put_num(&mut meta, 2, 4); // type: AUDIO
    put_bytes(&mut meta, 4, &base64_key(key, iv));
    put_num(&mut meta, 8, 1); // hasSound
    let mut display = Vec::new();
    put_num(&mut display, 3, duration_ms / 1000); // durationSeconds
    put_bytes(&mut meta, 12, &display);
    put_num(&mut meta, 13, duration_ms);
    let mut audio = Vec::new();
    put_bytes(&mut audio, 1, &meta);
    let mut note = Vec::new();
    put_bytes(&mut note, 1, &audio);
    note
}

/// Builds `CreateContentMessageRequest` for sending a Snap, Chat Media, or Voice Note. Only a Snap
/// is encrypted for `recipients`: Snapchat Web sends a chat's photo in clear, and doesn't send
/// voice notes nor stickers, so how those would be encrypted wasn't seen.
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
    recipients: Option<&dyn Seal>,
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
    // Snapchat Web says nothing of encryption for a chat's photo, which it sends in clear.
    let plain = matches!(kind, MediaKind::ChatMedia { .. });

    let now_ms = crate::inbox::now_ms();
    // `reference`: the picture's, video's or sound's own entry in the envelope's media list.
    let (content_type, save_policy, snap_sound, reference, contents, feed_display_info) = match kind {
        MediaKind::Snap { is_video, has_audio, duration_secs, duration_ms, width, height } => {
            let has_audio = is_video && has_audio;
            let timer = if is_video && duration_secs > 0 { None } else { Some(duration_secs) };
            let doc = Doc { is_video, has_sound: has_audio, width, height, duration_ms, timer_secs: timer };
            let snapdoc = encode_snapdoc(&doc, key, iv, now_ms);
            let ref_type = match (is_video, has_audio) {
                (false, _) => REF_IMAGE,
                (true, true) => REF_VIDEO,
                (true, false) => REF_VIDEO_NO_AUDIO,
            };
            let mut contents = Vec::new();
            put_bytes(&mut contents, 11, &snapdoc); // Contents.snapDoc
            let mut snap_disp = Vec::new();
            if has_audio {
                put_num(&mut snap_disp, 1, 1);
            }
            let mut fdi = Vec::new();
            put_bytes(&mut fdi, 1, &snap_disp); // FeedDisplayInfo.snapDisplayInfo
            (0u64, 3u64, has_audio, Some(media_reference(content_object, ref_type)), contents, Some(fdi))
        }
        MediaKind::ChatMedia { is_video, width, height, duration_ms } => {
            let doc = Doc { is_video, has_sound: is_video, width, height, duration_ms, timer_secs: None };
            let snapdoc = encode_snapdoc(&doc, key, iv, now_ms);
            let ref_type = if is_video { REF_VIDEO } else { REF_IMAGE };
            let mut ext_media = Vec::new();
            put_bytes(&mut ext_media, 3, &snapdoc); // ExternalMedia.snapdoc (repeated)
            let mut contents = Vec::new();
            put_bytes(&mut contents, 3, &ext_media); // Contents.externalMedia
            (2u64, 2u64, false, Some(media_reference(content_object, ref_type)), contents, None)
        }
        MediaKind::VoiceNote { duration_ms } => {
            let mut contents = Vec::new();
            put_bytes(&mut contents, 6, &encode_voice_note(key, iv, duration_ms)); // Contents.note
            (4u64, 2u64, false, Some(media_reference(content_object, REF_AUDIO)), contents, None)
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
            // A sticker's picture is only referenced inside it.
            (5u64, 2u64, false, None, contents, None)
        }
    };

    let Sealed { encryption, keys, contents } = match recipients.filter(|_| matches!(kind, MediaKind::Snap { .. })) {
        Some(r) => r.seal(&contents)?,
        None => Sealed::clear(contents),
    };
    let mut destination = Vec::new();
    put_bytes(&mut destination, 1, &room);
    if !plain {
        put_bytes(&mut destination, 99, &keys);
    }
    let mut envelope = Vec::new();
    if content_type > 0 {
        put_num(&mut envelope, 2, content_type);
    }
    if !plain {
        put_bytes(&mut envelope, 3, &encryption);
    }
    put_bytes(&mut envelope, 4, &contents);
    if let Some(reference) = reference {
        let mut ref_list = Vec::new();
        put_bytes(&mut ref_list, 1, &reference);
        put_bytes(&mut envelope, 5, &ref_list); // mediaReferenceLists
    }
    // Empty but for a Snap with sound.
    let mut display = Vec::new();
    if snap_sound {
        put_num(&mut display, 1, 1);
    }
    put_bytes(&mut envelope, 6, &display);
    put_num(&mut envelope, 7, save_policy);
    if let Some(fdi) = feed_display_info {
        put_bytes(&mut envelope, 9, &fdi);
    }
    if matches!(kind, MediaKind::VoiceNote { .. }) {
        let mut transcription = Vec::new();
        put_num(&mut transcription, 1, 1);
        put_bytes(&mut envelope, 11, &transcription); // may be written down by Snapchat, as every voice note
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

    const ME: &str = "aabbccdd-0000-4000-8000-000000000001";
    const ROOM: &str = "11557799-abcd-43ff-a4ab-010203040506";
    const KEY: [u8; 32] = [7; 32];
    const IV: [u8; 16] = [9; 16];

    /// The envelope of a request, with its contents.
    fn sent(kind: MediaKind) -> (Vec<u8>, Vec<u8>) {
        let mut object = Vec::new();
        put_bytes(&mut object, 2, b"abcdefghijklmnopqrstu");
        let mut wrapped = Vec::new();
        put_bytes(&mut wrapped, 2, &object);
        let raw = media_message_request(ME, ROOM, 4, &wrapped, &KEY, &IV, kind, 11, [1; 16], None).unwrap();
        let (_, body) = super::super::wire::frame(&mut raw.as_slice()).unwrap();
        let envelope = bytes(body, 4).unwrap().unwrap().to_vec();
        let contents = bytes(&envelope, 4).unwrap().unwrap().to_vec();
        (envelope, contents)
    }

    fn at<'a>(mut data: &'a [u8], path: &[u32]) -> Option<&'a [u8]> {
        for tag in path {
            data = bytes(data, *tag).unwrap()?;
        }
        Some(data)
    }

    fn num(data: &[u8], path: &[u32], tag: u32) -> Option<u64> {
        match super::super::wire::only(at(data, path)?, tag).unwrap() {
            Some(Value::Varint(n)) => Some(n),
            _ => None,
        }
    }

    fn read(envelope: &[u8]) -> super::super::wire::ChatBody {
        super::super::chat_text::decode_envelope(envelope).unwrap().unwrap()
    }

    /// The timer Mosaik sends (∞, seconds, a video played once) is where Snapchat reads it, and
    /// reads back from the Snap.
    #[test]
    fn a_snaps_timer_is_written_as_snapchat_web_does() {
        let snap = |is_video, has_audio, duration_secs| MediaKind::Snap { is_video, has_audio, duration_secs, duration_ms: 0, width: 720, height: 1280 };
        let traits: &[u32] = &[11, 5, 2];
        for (kind, field, timer) in [
            (snap(false, false, 0), 6, Some(0)),
            (snap(false, false, 5), 8, Some(5)),
            (snap(false, false, 30), 8, Some(10)),
            (snap(true, true, 0), 6, Some(0)),
            (snap(true, true, 5), 7, None),
        ] {
            let (_, contents) = sent(kind);
            for tag in [1, 2, 3, 4, 6, 7, 8] {
                let there = super::super::wire::only(at(&contents, traits).unwrap(), tag).unwrap().is_some();
                assert_eq!(there, tag == field, "field {tag}, {timer:?}");
            }
            assert_eq!(super::super::chat_text::snap_timer(&contents), timer);
        }
        assert_eq!(super::super::chat_text::snap_timer(b""), None);
    }

    /// The types and marks of the Snaps Snapchat gives back: a video is of type 1 with or without
    /// sound, its reference 3 or 9, a picture's 2.
    #[test]
    fn a_snaps_media_types_are_snapchats() {
        for (is_video, has_audio, meta, own, listed) in [(false, false, None, 2, 2), (true, true, Some(1), 3, 3), (true, false, Some(1), 3, 9)] {
            let (envelope, contents) = sent(MediaKind::Snap { is_video, has_audio, duration_secs: 0, duration_ms: 0, width: 1, height: 1 });
            assert_eq!(num(&contents, &[11, 5, 1, 1], 2), meta);
            assert_eq!(num(&contents, &[11, 4], 8), Some(own));
            assert_eq!(num(&envelope, &[5, 1], 8), Some(listed));
            let sound = has_audio.then_some(1);
            assert_eq!((num(&envelope, &[6], 1), num(&envelope, &[9, 1], 1), num(&contents, &[11, 5, 2], 5)), (sound, sound, sound));
            assert_eq!(num(&envelope, &[], 7), Some(3));
            assert_eq!((num(&contents, &[11, 22], 1), num(&contents, &[11], 8)), (Some(7), Some(2)));
            let super::super::wire::ChatBody::Snap { is_video: v, has_audio: a, viewable: true, .. } = read(&envelope) else { panic!() };
            assert_eq!((v, a), (is_video, has_audio));
        }
    }

    /// A chat's photo or video is in `ExternalMedia` field 3 (it was sent in 1, which nothing reads).
    #[test]
    fn a_chat_photo_is_where_snapchat_reads_it() {
        for (is_video, listed) in [(false, 2), (true, 3)] {
            let (envelope, contents) = sent(MediaKind::ChatMedia { is_video, width: 720, height: 1280, duration_ms: 0 });
            assert!(at(&contents, &[3, 1]).is_none());
            assert_eq!(at(&contents, &[3, 3, 5, 1, 1, 19, 1]), Some(&KEY[..]));
            // Paired by place, as captured: `18: {}` in the media, no place in its reference, and
            // the file only in the envelope. Nothing said of encryption.
            assert_eq!(at(&contents, &[3, 3, 5, 1, 1, 18]), Some(&[][..]));
            assert_eq!((at(&contents, &[3, 3, 4, 3]), num(&contents, &[3, 3, 4], 6), at(&contents, &[3, 3, 13])), (None, Some(1), Some(&[][..])));
            assert_eq!((num(&envelope, &[5, 1], 6), at(&envelope, &[5, 1, 3]).is_some(), at(&envelope, &[3])), (None, true, None));
            assert_eq!(at(&contents, &[3, 3, 5, 2, 7]), Some(&[][..]));
            assert_eq!(num(&envelope, &[5, 1], 8), Some(listed));
            assert_eq!((num(&envelope, &[], 2), num(&envelope, &[], 7), at(&envelope, &[6])), (Some(2), Some(2), Some(&[][..])));
            let super::super::wire::ChatBody::Media { is_video: v, width: 720, height: 1280, .. } = read(&envelope) else { panic!() };
            assert_eq!(v, is_video);
        }
    }

    /// A voice note's metadata has its own numbers: sound 8, length 12 (seconds) and 13 (ms).
    #[test]
    fn a_voice_note_carries_its_length_where_snapchat_reads_it() {
        let (envelope, contents) = sent(MediaKind::VoiceNote { duration_ms: 3458 });
        let note: &[u32] = &[6, 1, 1];
        assert_eq!((num(&contents, note, 2), num(&contents, note, 8), num(&contents, note, 13)), (Some(4), Some(1), Some(3458)));
        assert_eq!(num(&contents, &[6, 1, 1, 12], 3), Some(3));
        assert_eq!(num(&contents, note, 15), None);
        assert_eq!((num(&envelope, &[5, 1], 8), num(&envelope, &[5, 1], 6)), (Some(5), None));
        assert_eq!((num(&envelope, &[], 7), at(&envelope, &[6]), num(&envelope, &[11], 1)), (Some(2), Some(&[][..]), Some(1)));
        let super::super::wire::ChatBody::VoiceNote { duration_ms, key, .. } = read(&envelope) else { panic!() };
        assert_eq!((duration_ms, key), (3458, KEY.to_vec()));
    }

    #[test]
    fn bolt_media_encrypt_decrypt_roundtrip() {
        let data = b"hello snapchat media bytes 1234567890";
        let (ct, key, iv) = encrypt_bolt_media(data).unwrap();
        let plain = super::super::chat_text::decrypt_bolt_media(&ct, &key, &iv).unwrap();
        assert_eq!(plain, data);
    }
}
