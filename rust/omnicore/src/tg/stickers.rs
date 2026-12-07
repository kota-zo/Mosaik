//! A Telegram sticker's whole pack (messages.getStickerSet), for the app's sticker picker.

use std::collections::HashMap;

use grammers_client::media::{Document, Media};
use grammers_client::tl;
use serde_json::Value;

use super::{R, Tg, err};
use crate::engine_stickers::{ImportedPack, PackSticker};
use crate::inbox::now_ms;

/// The most stickers taken from one set (Telegram's own limit is 120).
const MAX: usize = 150;

impl Tg {
    /// The pack of the sticker kept in a message (`source`: the message's media source, as
    /// [`Tg::download`] takes it), every sticker downloaded.
    pub async fn sticker_pack(&self, source: &Value) -> R<ImportedPack> {
        let client = self.client()?;
        let peer = self.peer(source["peer"].as_str().unwrap_or_default()).await?;
        let id = source["msg"].as_i64().unwrap_or(0) as i32;
        let found = client.get_messages_by_id(peer, &[id]).await.map_err(err)?;
        let m = found.into_iter().flatten().next().ok_or_else(|| err("message not found"))?;
        let Some(Media::Sticker(s)) = m.media() else { return Err(err("this message has no sticker")) };
        let set = match &s.raw_attrs.stickerset {
            tl::enums::InputStickerSet::Id(_) | tl::enums::InputStickerSet::ShortName(_) => s.raw_attrs.stickerset.clone(),
            _ => return Err(err("this sticker isn't from a pack")),
        };
        let got = client.invoke(&tl::functions::messages::GetStickerSet { stickerset: set, hash: 0 }).await.map_err(err)?;
        let tl::enums::messages::StickerSet::Set(got) = got else { return Err(err("this pack can't be read")) };
        let tl::enums::StickerSet::Set(info) = &got.set;
        // Each sticker's emoji: the first group listing it.
        let mut emoji: HashMap<i64, String> = HashMap::new();
        for p in &got.packs {
            let tl::enums::StickerPack::Pack(p) = p;
            for d in &p.documents {
                emoji.entry(*d).or_insert_with(|| p.emoticon.clone());
            }
        }
        let mut stickers = Vec::new();
        for doc in got.documents.into_iter().take(MAX) {
            let tl::enums::Document::Document(raw) = &doc else { continue };
            let (doc_id, mime) = (raw.id, raw.mime_type.clone());
            let file = Document::from_raw_media(tl::types::MessageMediaDocument {
                nopremium: false, spoiler: false, video: false, round: false, voice: false,
                document: Some(doc), alt_documents: None, video_cover: None, video_timestamp: None, ttl_seconds: None,
            });
            let tmp = self.dir.join(format!("tg-pack-{doc_id}-{}", now_ms()));
            if client.download_media(&file, &tmp).await.is_err() {
                continue;
            }
            let data = std::fs::read(&tmp).unwrap_or_default();
            let _ = std::fs::remove_file(&tmp);
            if data.is_empty() {
                continue;
            }
            stickers.push(PackSticker { data, mime, emoji: emoji.get(&doc_id).cloned().unwrap_or_default() });
        }
        if stickers.is_empty() {
            return Err(err("this pack has no sticker"));
        }
        Ok(ImportedPack { remote: info.id.to_string(), title: info.title.clone(), stickers })
    }
}
