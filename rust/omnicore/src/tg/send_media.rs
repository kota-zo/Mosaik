//! Media sent the way Telegram's own apps send them: stickers as stickers (a document with
//! the sticker attribute, never a plain file), voice notes with their waveform, and photos
//! Telegram can't take as a photo sent again as a file.

use grammers_client::message::InputMessage;
use grammers_client::tl;

use super::{R, Tg, err, send_err, split_portal};

/// What a sticker file is, from its first bytes.
#[derive(Debug, PartialEq)]
pub(crate) enum StickerForm {
    /// Sent as it is (still, filmed, drawn).
    Webp,
    Webm,
    Tgs,
    /// A picture Telegram doesn't take as a sticker: turned into a WebP first.
    Picture,
    /// An animated GIF: Telegram makes WebM stickers of them only through ffmpeg, which the
    /// app doesn't carry, so it goes as Telegram's GIF (an animation) instead.
    Gif,
    Unknown,
}

pub(crate) fn sticker_form(head: &[u8]) -> StickerForm {
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        StickerForm::Webp
    } else if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        StickerForm::Webm
    } else if head.starts_with(&[0x1F, 0x8B]) {
        // Telegram's animated stickers are gzipped Lottie.
        StickerForm::Tgs
    } else if head.starts_with(b"\x89PNG") || head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        StickerForm::Picture
    } else if head.starts_with(b"GIF8") {
        StickerForm::Gif
    } else {
        StickerForm::Unknown
    }
}

/// A picture as a WebP sticker, no side over 512 (Telegram's sticker size).
pub(crate) fn picture_to_webp(data: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(data).map_err(|e| e.to_string())?;
    let img = if img.width() > 512 || img.height() > 512 { img.resize(512, 512, image::imageops::FilterType::Lanczos3) } else { img };
    let mut out = std::io::Cursor::new(Vec::new());
    img.to_rgba8().write_to(&mut out, image::ImageFormat::WebP).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// The app's waveform (values 0..100) as Telegram keeps it: 5 bits a value, packed from the
/// lowest bit, as its apps draw it under a voice note.
pub(crate) fn pack_waveform(values: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; (values.len() * 5).div_ceil(8)];
    for (i, v) in values.iter().enumerate() {
        let v = (u16::from((*v).min(100)) * 31 / 100) & 31;
        let bit = i * 5;
        let shifted = v << (bit % 8);
        out[bit / 8] |= shifted as u8;
        if let Some(next) = out.get_mut(bit / 8 + 1) {
            *next |= (shifted >> 8) as u8;
        }
    }
    out
}

/// Errors that say Telegram couldn't take a picture as a photo (its size, its format): it
/// goes again as a file, as the bridge does.
pub(crate) fn photo_refused(e: &str) -> bool {
    ["IMAGE_PROCESS_FAILED", "PHOTO_INVALID_DIMENSIONS", "PHOTO_EXT_INVALID", "PHOTO_SAVE_FILE_INVALID"].iter().any(|c| e.contains(c))
}

/// Photos above this go as a file (Telegram's limit for a photo).
pub(crate) const PHOTO_MAX: u64 = 10 * 1024 * 1024;

impl Tg {
    /// Sends a sticker as a Telegram sticker (in a forum topic, to the topic).
    pub async fn send_sticker(&self, remote: &str, path: &str) -> R<String> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let data = std::fs::read(path).map_err(err)?;
        let (data, mime, name) = match sticker_form(&data) {
            StickerForm::Webp => (data, "image/webp", "sticker.webp"),
            StickerForm::Webm => (data, "video/webm", "sticker.webm"),
            StickerForm::Tgs => (data, "application/x-tgsticker", "sticker.tgs"),
            StickerForm::Picture => (picture_to_webp(&data).map_err(err)?, "image/webp", "sticker.webp"),
            StickerForm::Gif => {
                let msg = InputMessage::new().text("").reply_to(split_portal(remote).1);
                let up = client.upload_stream(&mut std::io::Cursor::new(&data), data.len(), "sticker.gif".into()).await.map_err(err)?;
                let media = tl::types::InputMediaUploadedDocument {
                    nosound_video: false, force_file: false, spoiler: false, file: up.raw, thumb: None, mime_type: "image/gif".into(),
                    attributes: vec![tl::types::DocumentAttributeAnimated {}.into(), tl::types::DocumentAttributeFilename { file_name: "sticker.gif".into() }.into()],
                    stickers: None, video_cover: None, video_timestamp: None, ttl_seconds: None,
                };
                let m = client.send_message(peer, msg.media(media)).await.map_err(send_err)?;
                return Ok(m.id().to_string());
            }
            StickerForm::Unknown => return Err(err("This sticker's format can't be sent on Telegram.")),
        };
        let up = client.upload_stream(&mut std::io::Cursor::new(&data), data.len(), name.into()).await.map_err(err)?;
        let mut attributes: Vec<tl::enums::DocumentAttribute> = vec![
            tl::types::DocumentAttributeFilename { file_name: name.into() }.into(),
            tl::types::DocumentAttributeSticker { mask: false, alt: String::new(), stickerset: tl::enums::InputStickerSet::Empty, mask_coords: None }.into(),
        ];
        if mime == "video/webm" {
            attributes.push(
                tl::types::DocumentAttributeVideo {
                    round_message: false, supports_streaming: false, nosound: true, duration: 3.0, w: 512, h: 512, preload_prefix_size: None, video_start_ts: None, video_codec: None,
                }
                .into(),
            );
        }
        let media = tl::types::InputMediaUploadedDocument {
            nosound_video: false, force_file: false, spoiler: false, file: up.raw, thumb: None, mime_type: mime.into(), attributes,
            stickers: None, video_cover: None, video_timestamp: None, ttl_seconds: None,
        };
        let msg = InputMessage::new().text("").reply_to(split_portal(remote).1).media(media);
        let m = client.send_message(peer, msg).await.map_err(send_err)?;
        Ok(m.id().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticker_files_by_their_first_bytes() {
        assert_eq!(sticker_form(b"RIFF\0\0\0\0WEBPVP8 "), StickerForm::Webp);
        assert_eq!(sticker_form(&[0x1A, 0x45, 0xDF, 0xA3, 1]), StickerForm::Webm);
        assert_eq!(sticker_form(&[0x1F, 0x8B, 8, 0]), StickerForm::Tgs);
        assert_eq!(sticker_form(b"\x89PNG\r\n\x1a\n"), StickerForm::Picture);
        assert_eq!(sticker_form(&[0xFF, 0xD8, 0xFF, 0xE0]), StickerForm::Picture);
        assert_eq!(sticker_form(b"GIF89a"), StickerForm::Gif);
        assert_eq!(sticker_form(b"hello"), StickerForm::Unknown);
    }

    #[test]
    fn pictures_become_small_webp_stickers() {
        let img = image::RgbaImage::from_pixel(1024, 600, image::Rgba([255, 0, 0, 255]));
        let mut png = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let webp = picture_to_webp(png.get_ref()).unwrap();
        assert_eq!(sticker_form(&webp), StickerForm::Webp);
        let back = image::load_from_memory(&webp).unwrap();
        assert_eq!((back.width(), back.height()), (512, 300));
    }

    #[test]
    fn waveform_packs_as_telegram_reads_it() {
        let values: Vec<u8> = (0..64).map(|i| (i * 100 / 63) as u8).collect();
        let packed = pack_waveform(&values);
        assert_eq!(packed.len(), 40);
        // Read back with the reader of received voice notes (values 0..1024).
        let back = super::super::unpack_waveform(&packed);
        assert_eq!(back.len(), 64);
        for (v, b) in values.iter().zip(&back) {
            assert_eq!(*b, (u32::from(*v) * 31 / 100) * 1024 / 31);
        }
    }

    #[test]
    fn photos_telegram_refuses_go_as_files() {
        assert!(photo_refused("rpc error 400: IMAGE_PROCESS_FAILED caused by messages.sendMedia"));
        assert!(photo_refused("rpc error 400: PHOTO_INVALID_DIMENSIONS"));
        assert!(!photo_refused("rpc error 403: CHAT_WRITE_FORBIDDEN"));
    }
}
