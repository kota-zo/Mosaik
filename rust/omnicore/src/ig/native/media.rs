//! Photos, videos and voice messages sent in a DM as the app sends them now: the file is
//! uploaded to `rupload.facebook.com` (`messenger_image` / `messenger_video` /
//! `messenger_audio`), which answers a `media_id`, then that id is broadcast to the thread
//! (`photo_attachment`, `raven_attachment/?video=1`, `voice_attachment`). The older
//! `rupload_igphoto` + `configure_photo`/`configure_video`/`share_voice` calls are retired for
//! DMs (instagrapi and aiograpi moved off them from captures of the app, 2026-05).
//!
//! Written from instagrapi/aiograpi (MIT) read as a specification, in this crate's own form.

use std::time::Duration;

use serde_json::{Value, json};

use super::direct::{NAV_CHAIN, id_str, mutation_token, numeric_id};
use super::{APP_ID, Device, HardwareProfile, Native, R, Session, err};

/// Where the app uploads DM attachments (not i.instagram.com: its full header set is refused
/// there with a bare 404, so an upload carries only [rupload_headers]).
const RUPLOAD: &str = "https://rupload.facebook.com";

/// What a DM attachment is sent as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Photo,
    Video,
    Voice,
}

/// What a file goes out as with this login, from its media type and the voice flag.
/// Instagram takes JPEG photos (PNG and WebP are turned into one), H.264 MP4 videos and AAC
/// voice messages in MP4 (it refuses Ogg); anything else isn't sendable from here yet.
pub fn kind_of(mime: &str, voice: bool) -> R<MediaKind> {
    let base = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if voice {
        return match base.as_str() {
            "audio/mp4" | "audio/m4a" | "audio/x-m4a" => Ok(MediaKind::Voice),
            _ => Err(err("Instagram takes voice messages as AAC (.m4a) only")),
        };
    }
    match base.as_str() {
        "image/jpeg" | "image/png" | "image/webp" => Ok(MediaKind::Photo),
        "video/mp4" => Ok(MediaKind::Video),
        _ => Err(err(crate::ig::native_sync::NATIVE_ONLY)),
    }
}

impl Native {
    /// Uploads `data` and sends it to a thread as `kind`. Returns the new item's id (what a
    /// text send returns, so the pending message is matched the same way).
    pub async fn send_media(&self, thread_id: &str, kind: MediaKind, data: Vec<u8>, mime: &str) -> R<String> {
        // Checked before the upload: a bad id would only fail after it.
        let tid = numeric_id(thread_id)?;
        let s = self.saved_session().ok_or_else(|| err("Instagram: no native session, log in again"))?;
        let now = crate::inbox::now_ms();
        let token = mutation_token();
        let (path, rb) = match kind {
            MediaKind::Photo => {
                let jpeg = photo_jpeg(data, mime)?;
                let up = Upload::photo(now);
                let media_id = self.rupload(&s, &up, &jpeg).await?;
                let form = photo_form(&self.device, tid, &media_id, &token);
                let path = "direct_v2/threads/broadcast/photo_attachment/";
                (path, self.http.post(format!("{}{path}", super::API)).header("X-IG-Nav-Chain", NAV_CHAIN).form(&form))
            }
            MediaKind::Voice => {
                let up = Upload::voice(now, random_i32());
                let media_id = self.rupload(&s, &up, &data).await?;
                let form = voice_form(&self.device, tid, &media_id, &up.upload_id, &waveform(70), &token);
                let path = "direct_v2/threads/broadcast/voice_attachment/";
                (path, self.http.post(format!("{}{path}", super::API)).header("X-IG-Nav-Chain", NAV_CHAIN).form(&form))
            }
            MediaKind::Video => {
                let (w, h, secs) = mp4_info(&data).ok_or_else(|| err("This video can't be read"))?;
                let up = Upload::video(now, data.len(), &random_hex(16), &random_digits(12));
                let media_id = self.rupload(&s, &up, &data).await?;
                let body = video_body(&self.device, &self.hardware, &s.user_id, tid, &media_id, &up.upload_id, (w, h, secs), &token, now / 1000);
                // The video's transcode may not be done when it is sent: the API answers 202
                // "Transcode not finished yet." and the same send is tried again a little later.
                let path = "direct_v2/threads/broadcast/raven_attachment/?video=1";
                let mut tries = 0;
                loop {
                    let rb = self.http.post(format!("{}{path}", super::API)).form(&[("signed_body", body.clone())]);
                    match self.authed_send(path, rb).await {
                        Err(e) if tries < 6 && e.to_string().to_ascii_lowercase().contains("transcode") => {
                            tries += 1;
                            tokio::time::sleep(Duration::from_secs(4)).await;
                        }
                        other => return item_id(other?),
                    }
                }
            }
        };
        item_id(self.authed_send(path, rb).await?)
    }

    /// Uploads one attachment and returns its `media_id`. Video and audio ask the resumable
    /// offset first (the app resumes a cut upload from it); a photo goes in one POST.
    async fn rupload(&self, s: &Session, up: &Upload, data: &[u8]) -> R<String> {
        let rur = self.inbox.setting(&self.skey("native.rur")).filter(|r| !r.is_empty());
        let mut headers = rupload_headers(&self.hardware.user_agent(&self.locale), s, rur.as_deref(), &self.device.usdid_header());
        headers.extend(up.extra.iter().cloned());
        let url = format!("{RUPLOAD}/{}/{}", up.consumer, up.entity);
        let with = |mut rb: wreq::RequestBuilder, hs: &[(&'static str, String)]| {
            for (k, v) in hs {
                rb = rb.header(*k, v);
            }
            rb
        };
        let mut offset = 0usize;
        if up.resumable {
            let resp = with(self.http.get(&url), &headers).send().await.map_err(err)?;
            let status = resp.status();
            let text = resp.text().await.map_err(err)?;
            if !status.is_success() {
                return Err(err(format!("Instagram upload: offset answered HTTP {}", status.as_u16())));
            }
            // An unreadable or out-of-range offset starts the file over.
            offset = serde_json::from_str::<Value>(&text).ok().and_then(|v| v.get("offset").and_then(Value::as_u64)).map(|o| o as usize).filter(|o| *o <= data.len()).unwrap_or(0);
        }
        headers.extend(entity_headers(&up.entity, up.entity_type, data.len(), offset));
        let resp = with(self.http.post(&url), &headers).body(data[offset..].to_vec()).timeout(Duration::from_secs(300)).send().await.map_err(err)?;
        let status = resp.status();
        let text = resp.text().await.map_err(err)?;
        match media_id_of(&text) {
            Some(id) if status.is_success() => Ok(id),
            _ => Err(err(format!("Instagram upload: HTTP {}, no media id", status.as_u16()))),
        }
    }
}

/// One rupload: where it goes, its name, and the headers its kind adds.
#[derive(Debug)]
struct Upload {
    consumer: &'static str,
    entity: String,
    entity_type: &'static str,
    /// The id the broadcast names again (voice) or the signed body carries (video).
    upload_id: String,
    resumable: bool,
    extra: Vec<(&'static str, String)>,
}

impl Upload {
    /// `fb_uploader_{ms}`, as the app names a DM photo.
    fn photo(now_ms: i64) -> Self {
        Upload {
            consumer: "messenger_image",
            entity: format!("fb_uploader_{now_ms}"),
            entity_type: "image/jpeg",
            upload_id: String::new(),
            resumable: false,
            extra: vec![("image_type", "FILE_ATTACHMENT".into())],
        }
    }

    /// `{upload_id}_0_{random i32}`, the upload id being the time in ms.
    fn voice(now_ms: i64, key: i32) -> Self {
        Upload {
            consumer: "messenger_audio",
            entity: format!("{now_ms}_0_{key}"),
            entity_type: "audio/mp4",
            upload_id: now_ms.to_string(),
            resumable: true,
            extra: vec![("audio_type", "FILE_ATTACHMENT".into())],
        }
    }

    /// `{32 hex}-0-{size}-{ms}-{ms}`; the waterfall id ties the upload's logs together
    /// (`{upload_id}_{first 12 hex, upper}_Mixed_0`). Sent as a permanent (not view-once)
    /// video: `ephemeral_media_view_mode` 2 keeps it in the chat.
    fn video(now_ms: i64, size: usize, hex32: &str, upload_id: &str) -> Self {
        let waterfall = format!("{upload_id}_{}_Mixed_0", hex32.get(..12).unwrap_or(hex32).to_ascii_uppercase());
        Upload {
            consumer: "messenger_video",
            entity: format!("{hex32}-0-{size}-{now_ms}-{now_ms}"),
            entity_type: "video/mp4",
            upload_id: upload_id.to_string(),
            resumable: true,
            extra: vec![
                ("video_type", "FILE_ATTACHMENT".into()),
                ("segment-start-offset", "0".into()),
                ("segment-type", "3".into()),
                ("ephemeral_media_view_mode", "2".into()),
                ("ig_raven_metadata", "{}".into()),
                ("x_fb_video_waterfall_id", waterfall),
            ],
        }
    }
}

/// The headers of an upload: the session, the app's identity and Facebook's upload tags, and
/// nothing of the i.instagram.com set (X-IG-*, X-Bloks-*, X-Pigeon-*), which the upload edge
/// refuses. The signed USDID goes too, as the app sends it (the references go without).
fn rupload_headers(user_agent: &str, s: &Session, rur: Option<&str>, usdid: &str) -> Vec<(&'static str, String)> {
    let mut h: Vec<(&'static str, String)> = vec![
        ("authorization", s.authorization.clone()),
        ("ig-intended-user-id", s.user_id.clone()),
        ("ig-u-ds-user-id", s.user_id.clone()),
        ("accept-language", "en-US".into()),
        ("priority", "u=6, i".into()),
        ("user-agent", user_agent.into()),
        ("x-fb-client-ip", "True".into()),
        ("x-fb-friendly-name", "undefined:media-upload".into()),
        ("x-fb-http-engine", "Tigon/MNS/TCP".into()),
        (
            "x-fb-request-analytics-tags",
            json!({"network_tags": {"product": APP_ID, "surface": "undefined", "request_category": "media_upload", "purpose": "none", "retry_attempt": "0"}}).to_string(),
        ),
        ("x-fb-rmd", "state=URL_ELIGIBLE".into()),
        ("x-fb-server-cluster", "True".into()),
        ("x-tigon-is-retry", "False".into()),
        ("x-ig-salt-ids", "51052545".into()),
    ];
    if let Some(rur) = rur {
        h.push(("ig-u-rur", rur.into()));
    }
    if !s.mid.is_empty() {
        h.push(("x-mid", s.mid.clone()));
    }
    if !usdid.is_empty() {
        h.push(("x-meta-usdid", usdid.into()));
    }
    h
}

/// The headers that describe the bytes of the POST (from `offset`, of `len` in all).
pub(super) fn entity_headers(entity: &str, entity_type: &str, len: usize, offset: usize) -> Vec<(&'static str, String)> {
    vec![
        ("content-type", "application/octet-stream".into()),
        ("offset", offset.to_string()),
        ("x-entity-length", len.to_string()),
        ("x-entity-name", entity.into()),
        ("x-entity-type", entity_type.into()),
    ]
}

/// The fields every attachment broadcast starts with. `thread_ids` holds the id as bare digits
/// (past i64, sent as written), like the text send's.
fn send_item_base(device: &Device, thread_id: &str, media_id: &str, token: &str) -> Vec<(&'static str, String)> {
    vec![
        ("action", "send_item".into()),
        ("thread_ids", format!("[{thread_id}]")),
        ("send_attribution", "inbox".into()),
        ("client_context", token.into()),
        ("attachment_fbid", media_id.into()),
        ("device_id", device.android_id.clone()),
        ("mutation_token", token.into()),
        ("_uuid", device.device_id.clone()),
        ("offline_threading_id", token.into()),
    ]
}

/// `photo_attachment/`, unsigned. `allow_full_aspect_ratio` keeps the photo uncropped.
fn photo_form(device: &Device, thread_id: &str, media_id: &str, token: &str) -> Vec<(&'static str, String)> {
    let mut f = send_item_base(device, thread_id, media_id, token);
    f.extend([
        ("is_x_transport_forward", "false".into()),
        ("is_shh_mode", "0".into()),
        ("allow_full_aspect_ratio", "true".into()),
        ("btt_dual_send", "false".into()),
        ("is_ae_dual_send", "false".into()),
    ]);
    f
}

/// `voice_attachment/`, unsigned: the bubble's bars (`waveform`, 0..1 at 10 a second) and the
/// upload's id.
fn voice_form(device: &Device, thread_id: &str, media_id: &str, upload_id: &str, wave: &[f64], token: &str) -> Vec<(&'static str, String)> {
    let mut f = send_item_base(device, thread_id, media_id, token);
    f.extend([
        ("waveform", Value::from(wave.to_vec()).to_string()),
        ("waveform_sampling_frequency_hz", "10".into()),
        ("upload_id", upload_id.into()),
    ]);
    f
}

/// The signed body of `raven_attachment/?video=1` (`SIGNATURE.` + JSON, the app's form with
/// no real signature): the camera fields the app sends for a gallery video, its size and
/// length, the device. `thread_ids` is a list of strings here; `view_mode` "permanent" keeps
/// it in the chat.
#[allow(clippy::too_many_arguments)]
fn video_body(
    device: &Device,
    hw: &HardwareProfile,
    user_id: &str,
    thread_id: &str,
    media_id: &str,
    upload_id: &str,
    (w, h, secs): (u32, u32, f64),
    token: &str,
    now_s: i64,
) -> String {
    let mut v = json!({
        "recipient_users": "[]",
        "view_mode": "permanent",
        "has_camera_metadata": "1",
        "camera_entry_point": "3",
        "thread_ids": Value::from(vec![thread_id]).to_string(),
        "reshare_mode": "allow_reshare",
        "original_media_type": "2",
        "send_attribution": "direct_composer",
        "client_context": token,
        "camera_session_id": super::new_uuid(),
        "attachment_fbid": media_id,
        "include_e2ee_mentioned_user_list": "1",
        "hide_from_profile_grid": "false",
        "timezone_offset": "0",
        "client_shared_at": now_s.to_string(),
        "configure_mode": "2",
        "source_type": "3",
        "camera_position": "back",
        "video_result": media_id,
    });
    // Two halves: one `json!` this long passes the macro's recursion limit.
    let rest = json!({
        "_uid": user_id,
        "device_id": device.android_id,
        "composition_id": super::new_uuid(),
        "mutation_token": token,
        "_uuid": device.device_id,
        "creation_surface": "camera",
        "has_ig_camera_edits": "false",
        "capture_type": "normal",
        "audience": "default",
        "upload_id": upload_id,
        "client_timestamp": now_s.to_string(),
        "media_transformation_info": json!({
            "width": w.to_string(), "height": h.to_string(), "x_transform": "0", "y_transform": "0",
            "zoom": "1.0", "rotation": "0.0", "background_coverage": "0.0",
        }).to_string(),
        "clips": [{ "length": secs, "source_type": "3", "camera_position": "back" }],
        "poster_frame_index": 0,
        "length": secs,
        "audio_muted": false,
        "edits": { "filter_type": 0, "filter_strength": 1.0 },
        "extra": { "source_width": w, "source_height": h },
        "device": { "manufacturer": hw.manufacturer, "model": hw.model, "android_version": hw.android_sdk, "android_release": hw.android_release },
    });
    if let (Some(o), Value::Object(r)) = (v.as_object_mut(), rest) {
        o.extend(r);
    }
    format!("SIGNATURE.{v}")
}

/// The new item's id out of a broadcast's answer (`payload.item_id`, as a text send's).
fn item_id(v: Value) -> R<String> {
    v.pointer("/payload/item_id")
        .and_then(id_str)
        .ok_or_else(|| err(format!("Instagram send: no item id in the answer ({})", v.get("action").and_then(Value::as_str).unwrap_or("?"))))
}

/// The `media_id` of an upload's answer, as digits. Read from the text when JSON can't hold it
/// as a whole number (an id past u64 would come back as a float).
fn media_id_of(text: &str) -> Option<String> {
    let v: Value = serde_json::from_str(text).ok()?;
    let id = v.get("media_id")?;
    if let Some(s) = id.as_str().filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())) {
        return Some(s.to_string());
    }
    if let Some(n) = id.as_u64() {
        return Some(n.to_string()).filter(|n| n != "0");
    }
    let at = text.find("\"media_id\"")? + "\"media_id\"".len();
    let digits: String = text[at..].trim_start_matches([':', ' ']).chars().take_while(char::is_ascii_digit).collect();
    Some(digits).filter(|d| !d.is_empty() && d != "0")
}

/// The photo as the JPEG the upload takes: a JPEG goes as it is, a PNG or WebP is turned into
/// one (transparency on white, as a chat shows it).
fn photo_jpeg(data: Vec<u8>, mime: &str) -> R<Vec<u8>> {
    if mime.to_ascii_lowercase().starts_with("image/jpeg") && data.starts_with(&[0xFF, 0xD8]) {
        return Ok(data);
    }
    let img = image::load_from_memory(&data).map_err(|_| err("This picture can't be read"))?;
    let rgba = img.to_rgba8();
    let mut rgb = image::RgbImage::new(rgba.width(), rgba.height());
    for (d, s) in rgb.pixels_mut().zip(rgba.pixels()) {
        let a = s[3] as u32;
        let blend = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
        *d = image::Rgb([blend(s[0]), blend(s[1]), blend(s[2])]);
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90).encode_image(&rgb).map_err(err)?;
    Ok(out)
}

/// Width, height and length (seconds) of an MP4, from its `moov`: the first track with a size,
/// its sides swapped when its matrix turns it a quarter (a phone's portrait video).
fn mp4_info(b: &[u8]) -> Option<(u32, u32, f64)> {
    let moov = children(b).into_iter().find(|(k, _)| k == b"moov")?.1;
    let boxes = children(moov);
    let mvhd = boxes.iter().find(|(k, _)| k == b"mvhd")?.1;
    let (scale, dur) = if mvhd.first() == Some(&1) { (be(mvhd, 20, 4)?, be(mvhd, 24, 8)?) } else { (be(mvhd, 12, 4)?, be(mvhd, 16, 4)?) };
    let secs = if scale > 0 { dur as f64 / scale as f64 } else { 0.0 };
    let (w, h) = boxes.iter().filter(|(k, _)| k == b"trak").find_map(|(_, t)| {
        let tkhd = children(t).into_iter().find(|(k, _)| k == b"tkhd")?.1;
        let base = if tkhd.first() == Some(&1) { 36 } else { 24 };
        let (a, c) = (be(tkhd, base + 16, 4)?, be(tkhd, base + 20, 4)?);
        let (w, h) = ((be(tkhd, base + 52, 4)? >> 16) as u32, (be(tkhd, base + 56, 4)? >> 16) as u32);
        (w > 0 && h > 0).then_some(if a == 0 && c != 0 { (h, w) } else { (w, h) })
    })?;
    Some((w, h, if secs > 0.0 { secs } else { 1.0 }))
}

/// The boxes directly inside `b`: (type, payload). Stops at the first malformed one.
fn children(b: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 8 <= b.len() {
        let size = be(b, i, 4).unwrap_or(0) as usize;
        let (head, size) = match size {
            1 => match be(b, i + 8, 8) {
                Some(s) => (16, usize::try_from(s).unwrap_or(usize::MAX)),
                None => break,
            },
            0 => (8, b.len() - i),
            s => (8, s),
        };
        if size < head || size > b.len() - i {
            break;
        }
        out.push((&b[i + 4..i + 8], &b[i + head..i + size]));
        i += size;
    }
    out
}

/// A big-endian unsigned number of `n` bytes at `at`.
fn be(b: &[u8], at: usize, n: usize) -> Option<u64> {
    b.get(at..at.checked_add(n)?).map(|s| s.iter().fold(0u64, |acc, x| (acc << 8) | *x as u64))
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    // On a failed RNG the clock still makes the name unique enough for one upload.
    if getrandom::getrandom(&mut b).is_err() {
        for (i, x) in (crate::inbox::now_ms() as u64).to_le_bytes().iter().cycle().take(N).enumerate() {
            b[i] = x.wrapping_add(i as u8);
        }
    }
    b
}

fn random_i32() -> i32 {
    i32::from_le_bytes(random_bytes::<4>())
}

/// `n` random bytes as lowercase hex.
fn random_hex(n: usize) -> String {
    random_bytes::<32>().iter().take(n).map(|b| format!("{b:02x}")).collect()
}

/// A random number of `n` digits (no leading zero).
pub(super) fn random_digits(n: usize) -> String {
    random_bytes::<32>().iter().take(n).enumerate().map(|(i, b)| char::from(if i == 0 { b'1' + b % 9 } else { b'0' + b % 10 })).collect()
}

/// A voice bubble's bars: `n` values in 0.2..0.95. The upload carries no levels the server
/// reads, and the bubble only draws these (zeros would draw flat dots).
fn waveform(n: usize) -> Vec<f64> {
    let mut b = vec![0u8; n];
    let _ = getrandom::getrandom(&mut b);
    b.iter().map(|x| ((0.2 + 0.75 * *x as f64 / 255.0) * 1000.0).round() / 1000.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get<'a>(f: &'a [(&'static str, String)], k: &str) -> Option<&'a str> {
        f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str())
    }

    fn session() -> Session {
        Session { authorization: "Bearer IGT:2:e30=".into(), user_id: "1111".into(), mid: "MID1".into(), ..Default::default() }
    }

    #[test]
    fn kinds_by_type_and_voice_flag() {
        assert_eq!(kind_of("image/jpeg", false).unwrap(), MediaKind::Photo);
        assert_eq!(kind_of("image/png", false).unwrap(), MediaKind::Photo);
        assert_eq!(kind_of("image/webp", false).unwrap(), MediaKind::Photo);
        assert_eq!(kind_of("video/mp4", false).unwrap(), MediaKind::Video);
        assert_eq!(kind_of("audio/mp4", true).unwrap(), MediaKind::Voice);
        assert_eq!(kind_of("audio/x-m4a", true).unwrap(), MediaKind::Voice);
        assert!(kind_of("audio/ogg; codecs=opus", true).unwrap_err().to_string().contains("AAC"));
        for other in ["application/pdf", "image/gif", "image/heic", "video/webm", "audio/mp4", "audio/mpeg"] {
            assert_eq!(kind_of(other, false).unwrap_err().to_string(), crate::ig::native_sync::NATIVE_ONLY, "{other}");
        }
    }

    #[test]
    fn upload_names_and_headers() {
        let p = Upload::photo(1_700_000_000_123);
        assert_eq!((p.consumer, p.entity.as_str(), p.entity_type, p.resumable), ("messenger_image", "fb_uploader_1700000000123", "image/jpeg", false));
        assert_eq!(get(&p.extra, "image_type"), Some("FILE_ATTACHMENT"));

        let v = Upload::voice(1_700_000_000_123, -42);
        assert_eq!((v.consumer, v.entity.as_str(), v.entity_type, v.upload_id.as_str()), ("messenger_audio", "1700000000123_0_-42", "audio/mp4", "1700000000123"));
        assert!(v.resumable);
        assert_eq!(get(&v.extra, "audio_type"), Some("FILE_ATTACHMENT"));

        let hex = "0123456789abcdef0123456789abcdef";
        let m = Upload::video(1_700_000_000_123, 5000, hex, "123456789012");
        assert_eq!((m.consumer, m.entity.as_str(), m.entity_type), ("messenger_video", "0123456789abcdef0123456789abcdef-0-5000-1700000000123-1700000000123", "video/mp4"));
        assert_eq!(get(&m.extra, "x_fb_video_waterfall_id"), Some("123456789012_0123456789AB_Mixed_0"));
        assert_eq!(get(&m.extra, "ephemeral_media_view_mode"), Some("2"));
        assert_eq!(get(&m.extra, "segment-type"), Some("3"));
        assert_eq!(get(&m.extra, "ig_raven_metadata"), Some("{}"));

        let h = rupload_headers("UA", &session(), Some("RUR1"), "USDID");
        assert_eq!(get(&h, "authorization"), Some("Bearer IGT:2:e30="));
        assert_eq!(get(&h, "ig-intended-user-id"), Some("1111"));
        assert_eq!(get(&h, "ig-u-ds-user-id"), Some("1111"));
        assert_eq!(get(&h, "user-agent"), Some("UA"));
        assert_eq!((get(&h, "ig-u-rur"), get(&h, "x-mid"), get(&h, "x-meta-usdid")), (Some("RUR1"), Some("MID1"), Some("USDID")));
        let tags: Value = serde_json::from_str(get(&h, "x-fb-request-analytics-tags").unwrap()).unwrap();
        assert_eq!(tags["network_tags"]["product"], APP_ID);
        assert_eq!(tags["network_tags"]["request_category"], "media_upload");
        // None of the i.instagram.com set: the upload edge refuses it.
        assert!(h.iter().all(|(k, _)| !k.starts_with("x-ig-app") && !k.starts_with("x-bloks") && !k.starts_with("x-pigeon")));
        let bare = rupload_headers("UA", &Session { mid: String::new(), ..session() }, None, "");
        assert_eq!((get(&bare, "ig-u-rur"), get(&bare, "x-mid"), get(&bare, "x-meta-usdid")), (None, None, None));

        let e = entity_headers("fb_uploader_1", "image/jpeg", 1234, 200);
        assert_eq!(get(&e, "offset"), Some("200"));
        assert_eq!(get(&e, "x-entity-length"), Some("1234"));
        assert_eq!(get(&e, "x-entity-name"), Some("fb_uploader_1"));
        assert_eq!(get(&e, "x-entity-type"), Some("image/jpeg"));
        assert_eq!(get(&e, "content-type"), Some("application/octet-stream"));
    }

    const TID: &str = "340282366841710300949128100000000001";

    #[test]
    fn photo_and_voice_forms() {
        let d = Device::generate();
        let tok = "6800012345678901234";
        let f = photo_form(&d, TID, "17900000000000001", tok);
        assert_eq!(get(&f, "thread_ids"), Some(format!("[{TID}]").as_str()));
        assert_eq!(get(&f, "attachment_fbid"), Some("17900000000000001"));
        assert_eq!(get(&f, "allow_full_aspect_ratio"), Some("true"));
        assert_eq!(get(&f, "action"), Some("send_item"));
        assert_eq!(get(&f, "send_attribution"), Some("inbox"));
        for k in ["client_context", "mutation_token", "offline_threading_id"] {
            assert_eq!(get(&f, k), Some(tok));
        }
        assert_eq!((get(&f, "_uuid"), get(&f, "device_id")), (Some(d.device_id.as_str()), Some(d.android_id.as_str())));

        let wave = waveform(70);
        assert_eq!(wave.len(), 70);
        assert!(wave.iter().all(|x| (0.2..=0.95).contains(x)));
        let f = voice_form(&d, TID, "17900000000000002", "1700000000123", &wave, tok);
        assert_eq!(get(&f, "attachment_fbid"), Some("17900000000000002"));
        assert_eq!(get(&f, "upload_id"), Some("1700000000123"));
        assert_eq!(get(&f, "waveform_sampling_frequency_hz"), Some("10"));
        let w: Vec<f64> = serde_json::from_str(get(&f, "waveform").unwrap()).unwrap();
        assert_eq!(w, wave);
        assert_eq!(get(&f, "allow_full_aspect_ratio"), None);
    }

    #[test]
    fn video_signed_body() {
        let d = Device::generate();
        let body = video_body(&d, &super::super::DEFAULT_HARDWARE, "1111", TID, "17900000000000003", "123456789012", (720, 1280, 2.5), "6800012345678901234", 1_700_000_000);
        let v: Value = serde_json::from_str(body.strip_prefix("SIGNATURE.").unwrap()).unwrap();
        assert_eq!(v["thread_ids"], format!("[\"{TID}\"]"));
        assert_eq!((&v["attachment_fbid"], &v["video_result"]), (&json!("17900000000000003"), &json!("17900000000000003")));
        assert_eq!(v["upload_id"], "123456789012");
        assert_eq!(v["view_mode"], "permanent");
        assert_eq!(v["_uid"], "1111");
        assert_eq!((&v["_uuid"], &v["device_id"]), (&json!(d.device_id), &json!(d.android_id)));
        assert_eq!(v["length"], 2.5);
        assert_eq!(v["clips"][0]["length"], 2.5);
        assert_eq!(v["extra"], json!({"source_width": 720, "source_height": 1280}));
        let t: Value = serde_json::from_str(v["media_transformation_info"].as_str().unwrap()).unwrap();
        assert_eq!((&t["width"], &t["height"]), (&json!("720"), &json!("1280")));
        assert_eq!(v["device"]["model"], super::super::DEFAULT_HARDWARE.model);
        assert_eq!(v["client_shared_at"], "1700000000");
    }

    #[test]
    fn answers_read() {
        assert_eq!(media_id_of(r#"{"media_id": 17900000000000001, "id": 0}"#).as_deref(), Some("17900000000000001"));
        assert_eq!(media_id_of(r#"{"media_id":"17900000000000001"}"#).as_deref(), Some("17900000000000001"));
        assert_eq!(media_id_of(r#"{"media_id":340282366841710300949}"#).as_deref(), Some("340282366841710300949"));
        assert_eq!(media_id_of(r#"{"media_id":0}"#), None);
        assert_eq!(media_id_of(r#"{"debug_info":{}}"#), None);
        assert_eq!(media_id_of("<html>"), None);
        assert_eq!(item_id(json!({"action": "item_ack", "payload": {"item_id": "3190000000000000001"}})).unwrap(), "3190000000000000001");
        assert!(item_id(json!({"action": "item_ack"})).is_err());
    }

    #[test]
    fn photos_become_jpeg() {
        let img = image::RgbaImage::from_pixel(8, 4, image::Rgba([40, 120, 200, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let jpeg = photo_jpeg(png, "image/png").unwrap();
        assert!(jpeg.starts_with(&[0xFF, 0xD8]));
        assert_eq!(crate::engine_send::jpeg_size(&jpeg), Some((8, 4)));
        let again = photo_jpeg(jpeg.clone(), "image/jpeg").unwrap();
        assert_eq!(again, jpeg, "a JPEG goes as it is");
        assert!(photo_jpeg(vec![1, 2, 3], "image/png").is_err());
    }

    fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut b = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend_from_slice(kind);
        b.extend_from_slice(payload);
        b
    }

    /// A version-0 `tkhd` of `w`x`h`, turned a quarter when `turned`.
    fn tkhd(w: u32, h: u32, turned: bool) -> Vec<u8> {
        let mut p = vec![0u8; 24 + 16];
        let m: [i32; 9] = if turned { [0, 65536, 0, -65536, 0, 0, 0, 0, 1 << 30] } else { [65536, 0, 0, 0, 65536, 0, 0, 0, 1 << 30] };
        for x in m {
            p.extend_from_slice(&x.to_be_bytes());
        }
        p.extend_from_slice(&(w << 16).to_be_bytes());
        p.extend_from_slice(&(h << 16).to_be_bytes());
        mp4_box(b"tkhd", &p)
    }

    #[test]
    fn mp4_size_and_length() {
        let mut mvhd = vec![0u8; 12];
        mvhd.extend_from_slice(&1000u32.to_be_bytes());
        mvhd.extend_from_slice(&2500u32.to_be_bytes());
        mvhd.extend_from_slice(&[0u8; 80]);
        let audio = mp4_box(b"trak", &tkhd(0, 0, false));
        let video = |turned| mp4_box(b"trak", &tkhd(1280, 720, turned));
        let file = |turned| {
            let mut moov = mp4_box(b"mvhd", &mvhd);
            moov.extend(audio.clone());
            moov.extend(video(turned));
            let mut f = mp4_box(b"ftyp", b"isom\0\0\0\0");
            f.extend(mp4_box(b"mdat", &[7u8; 16]));
            f.extend(mp4_box(b"moov", &moov));
            f
        };
        assert_eq!(mp4_info(&file(false)), Some((1280, 720, 2.5)));
        assert_eq!(mp4_info(&file(true)), Some((720, 1280, 2.5)), "a portrait phone video");
        assert_eq!(mp4_info(b"not an mp4"), None);
        assert_eq!(mp4_info(&file(false)[..40]), None, "cut before its moov");
    }

    #[test]
    fn random_names() {
        assert_eq!(random_hex(16).len(), 32);
        let d = random_digits(12);
        assert!(d.len() == 12 && d.bytes().all(|b| b.is_ascii_digit()) && !d.starts_with('0'));
    }

    #[test]
    fn a_bad_thread_is_refused_before_the_upload() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("omni-ig-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(&dir, std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let e = rt.block_on(n.send_media("12x", MediaKind::Photo, vec![0xFF, 0xD8], "image/jpeg")).unwrap_err();
        assert!(e.to_string().contains("not a valid id"), "{e}");
        let e = rt.block_on(n.send_media(TID, MediaKind::Photo, vec![0xFF, 0xD8], "image/jpeg")).unwrap_err();
        assert!(e.to_string().contains("no native session"), "{e}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
