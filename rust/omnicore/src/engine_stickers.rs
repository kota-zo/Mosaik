//! Sticker packs for the sticker picker: a Telegram sticker's whole set, a sticker pack sent on
//! WhatsApp, and the user's own pack made in the app. Every sticker is a file of the media
//! store (its `mxc://` address), so the picker shows and sends it as any other sticker.

use std::io::Read;

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::inbox::{Inbox, now_ms};

type R<T> = Result<T, EngineError>;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS sticker_pack (
    pack_id TEXT PRIMARY KEY,
    network TEXT NOT NULL,          -- "telegram", "whatsapp", or "local" for the user's own
    remote  TEXT NOT NULL DEFAULT '',
    title   TEXT NOT NULL,
    ts      INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS sticker_pack_item (
    pack_id TEXT NOT NULL,
    pos     INTEGER NOT NULL,
    uri     TEXT NOT NULL,
    emoji   TEXT NOT NULL DEFAULT '',
    mime    TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (pack_id, uri)
);
"#;

/// The user's own pack, filled by the sticker maker.
const MINE: &str = "local:mine";

pub struct PackSticker {
    pub data: Vec<u8>,
    pub mime: String,
    pub emoji: String,
}

/// A pack read from a network, its stickers downloaded.
pub struct ImportedPack {
    /// The pack's ID on its network (one pack is kept once).
    pub remote: String,
    pub title: String,
    pub stickers: Vec<PackSticker>,
}

fn ready(inbox: &Inbox) {
    let _ = inbox.db().execute_batch(SCHEMA);
}

fn file_name(mime: &str) -> &'static str {
    match mime {
        "application/x-tgsticker" => "sticker.tgs",
        "video/webm" => "sticker.webm",
        "image/png" => "sticker.png",
        _ => "sticker.webp",
    }
}

/// Keeps a pack (replacing the stickers of the same pack kept before); returns its ID.
pub(crate) fn keep_pack(inbox: &Inbox, network: &str, pack: ImportedPack) -> R<String> {
    ready(inbox);
    let id = format!("{network}:{}", pack.remote);
    let old: Vec<String> = {
        let db = inbox.db();
        let mut st = db.prepare("SELECT uri FROM sticker_pack_item WHERE pack_id=?")?;
        st.query_map([&id], |r| r.get(0))?.flatten().collect()
    };
    let mut items = Vec::new();
    for s in pack.stickers {
        let (uri, _) = inbox.save_media("", &s.data, &s.mime, file_name(&s.mime)).map_err(|e| EngineError::msg(e.to_string()))?;
        items.push((uri, s.emoji, s.mime));
    }
    {
        let db = inbox.db();
        db.execute(
            "INSERT INTO sticker_pack (pack_id, network, remote, title, ts) VALUES (?,?,?,?,?)
             ON CONFLICT (pack_id) DO UPDATE SET title=excluded.title, ts=excluded.ts",
            params![id, network, pack.remote, pack.title, now_ms()],
        )?;
        db.execute("DELETE FROM sticker_pack_item WHERE pack_id=?", [&id])?;
        for (pos, (uri, emoji, mime)) in items.iter().enumerate() {
            db.execute("INSERT OR IGNORE INTO sticker_pack_item (pack_id, pos, uri, emoji, mime) VALUES (?,?,?,?,?)", params![id, pos as i64, uri, emoji, mime])?;
        }
    }
    forget_files(inbox, &old);
    Ok(id)
}

/// Removes the files of stickers no longer in any pack.
fn forget_files(inbox: &Inbox, uris: &[String]) {
    for uri in uris {
        let used: bool = inbox.db().query_row("SELECT 1 FROM sticker_pack_item WHERE uri=?", [uri], |_| Ok(true)).optional().ok().flatten().unwrap_or(false);
        if used {
            continue;
        }
        if let Some(path) = inbox.media_file(uri) {
            let _ = std::fs::remove_file(path);
        }
        let _ = inbox.db().execute("DELETE FROM media WHERE uri=?", [uri]);
    }
}

/// A sticker pack sent on WhatsApp, as a message's content: a line of text, and what it takes
/// to keep the pack (`com.omnichat.sticker_pack`).
pub(crate) fn wa_pack_content(p: &whatsapp_rust::prelude::wa::message::StickerPackMessage) -> Value {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as B64;
    let name = p.name.clone().unwrap_or_default();
    let b = |v: &Option<Vec<u8>>| B64.encode(v.clone().unwrap_or_default());
    let stickers: Vec<Value> = p
        .stickers
        .iter()
        .filter(|s| s.is_lottie != Some(true))
        .map(|s| json!({ "file": s.file_name.clone().unwrap_or_default(), "emoji": s.emojis.first().cloned().unwrap_or_default(), "mime": s.mimetype.clone().unwrap_or_else(|| "image/webp".into()) }))
        .collect();
    let mut c = json!({
        "msgtype": "m.text",
        "body": "Sticker pack",
        "com.omnichat.sticker_pack": {
            "network": "whatsapp", "id": p.sticker_pack_id.clone().unwrap_or_default(), "name": name,
            "publisher": p.publisher.clone().unwrap_or_default(), "count": stickers.len(), "stickers": stickers,
            "source": { "type": "sticker-pack", "dp": p.direct_path.clone().unwrap_or_default(), "mk": b(&p.media_key),
                        "sha": b(&p.file_sha256), "esha": b(&p.file_enc_sha256), "len": p.file_length.unwrap_or(0) },
        },
    });
    if !name.is_empty() {
        crate::said::mark(&mut c, "Sticker pack: %1$s", &[name.as_str()]);
    }
    c
}

/// The files of a ZIP archive (stored or deflated), by name.
pub(crate) fn unzip(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let u16_at = |i: usize| data.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize).ok_or("cut short");
    let u32_at = |i: usize| data.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).ok_or("cut short");
    // The end record: the last one, within the 64 KiB a comment may take.
    let floor = data.len().saturating_sub(22 + 65_535);
    let end = (floor..data.len().saturating_sub(21)).rev().find(|&i| data[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]).ok_or("not a ZIP archive")?;
    let count = u16_at(end + 10)?;
    let mut at = u32_at(end + 16)?;
    let mut out = Vec::new();
    // A pack comes from someone else: 64 MiB unpacked in all, 16 MiB a file (entries may all
    // point to one small blob that inflates a thousandfold).
    const ALL: usize = 64 << 20;
    let mut total = 0usize;
    for _ in 0..count {
        if u32_at(at)? != 0x0201_4b50 {
            return Err("damaged archive".into());
        }
        let (method, packed, size) = (u16_at(at + 10)?, u32_at(at + 20)?, u32_at(at + 24)?);
        let (name_len, extra_len, comment_len) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?);
        let local = u32_at(at + 42)?;
        let name = String::from_utf8_lossy(data.get(at + 46..at + 46 + name_len).ok_or("cut short")?).to_string();
        at += 46 + name_len + extra_len + comment_len;
        if u32_at(local)? != 0x0403_4b50 {
            return Err("damaged archive".into());
        }
        let start = local + 30 + u16_at(local + 26)? + u16_at(local + 28)?;
        let raw = data.get(start..start + packed).ok_or("cut short")?;
        let room = (ALL - total).min(16 << 20);
        let file = match method {
            0 => raw.to_vec(),
            8 => {
                let mut v = Vec::with_capacity(size.min(4 << 20).min(room));
                flate2::read::DeflateDecoder::new(raw).take(room as u64 + 1).read_to_end(&mut v).map_err(|e| e.to_string())?;
                v
            }
            _ => continue,
        };
        if file.len() > room {
            return Err("the archive is too large".into());
        }
        total += file.len();
        out.push((name, file));
    }
    Ok(out)
}

#[uniffi::export]
impl Engine {
    /// The sticker packs kept here, the user's own first, then the newest:
    /// `[{id, title, network, mine, stickers: [{url, emoji, mime}]}]`.
    pub fn sticker_packs(&self) -> R<String> {
        ready(&self.inbox);
        let db = self.inbox.db();
        let mut st = db.prepare("SELECT pack_id, network, title FROM sticker_pack ORDER BY pack_id = ?1 DESC, ts DESC")?;
        let packs: Vec<(String, String, String)> = st.query_map([MINE], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.flatten().collect();
        let mut items = db.prepare("SELECT uri, emoji, mime FROM sticker_pack_item WHERE pack_id=? ORDER BY pos")?;
        let mut out = Vec::new();
        for (id, network, title) in packs {
            let stickers: Vec<Value> = items
                .query_map([&id], |r| Ok(json!({ "url": r.get::<_, String>(0)?, "emoji": r.get::<_, String>(1)?, "mime": r.get::<_, String>(2)? })))?
                .flatten()
                .collect();
            if stickers.is_empty() && id != MINE {
                continue;
            }
            out.push(json!({ "id": id, "title": title, "network": network, "mine": id == MINE, "stickers": stickers }));
        }
        Ok(Value::Array(out).to_string())
    }

    /// Keeps the whole pack of a message: a Telegram sticker's set, or a sticker pack sent on
    /// WhatsApp. Returns the pack's ID (see [`Engine::sticker_packs`]).
    pub fn import_sticker_pack(&self, room_id: String, event_id: String) -> R<String> {
        let (network, _, _) = self.inbox.portal(&room_id).ok_or_else(|| EngineError::msg("unknown chat"))?;
        let raw: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&event_id], |r| r.get(0)).map_err(|_| EngineError::msg("unknown message"))?;
        let c: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
        match network.as_str() {
            "telegram" => {
                let url = c["url"].as_str().unwrap_or_default();
                let (_, source) = self.inbox.media_source(url).ok_or_else(|| EngineError::msg("this sticker isn't from a pack"))?;
                let tg = self.tg_of(&room_id);
                let pack = self.rt.block_on(async move { tg.sticker_pack(&source).await })?;
                keep_pack(&self.inbox, "telegram", pack)
            }
            "whatsapp" => {
                let p = &c["com.omnichat.sticker_pack"];
                if !p.is_object() {
                    return Err(EngineError::msg("this message has no sticker pack"));
                }
                let wa = self.wa_of(&room_id);
                let source = p["source"].clone();
                let zip = self.rt.block_on(async move { wa.download(&source).await })?;
                let files = unzip(&zip).map_err(EngineError::msg)?;
                let mut stickers = Vec::new();
                for s in p["stickers"].as_array().into_iter().flatten() {
                    let name = s["file"].as_str().unwrap_or_default();
                    if let Some((_, data)) = files.iter().find(|(n, _)| n == name || n.rsplit('/').next() == Some(name)) {
                        stickers.push(PackSticker { data: data.clone(), mime: s["mime"].as_str().unwrap_or("image/webp").to_string(), emoji: s["emoji"].as_str().unwrap_or_default().to_string() });
                    }
                }
                if stickers.is_empty() {
                    return Err(EngineError::msg("this pack has no sticker"));
                }
                let remote = p["id"].as_str().filter(|s| !s.is_empty()).unwrap_or(&event_id).to_string();
                keep_pack(&self.inbox, "whatsapp", ImportedPack { remote, title: p["name"].as_str().unwrap_or("WhatsApp").to_string(), stickers })
            }
            crate::signal::NET => self.sg_import_sticker_pack(&c),
            _ => Err(EngineError::msg("this network's sticker packs can't be kept yet")),
        }
    }

    /// Adds a sticker made in the app (a 512 px WebP or PNG) to the user's own pack; returns
    /// its address.
    pub fn add_my_sticker(&self, path: String, emoji: String) -> R<String> {
        ready(&self.inbox);
        let data = std::fs::read(&path).map_err(|e| EngineError::msg(e.to_string()))?;
        let mime = if data.starts_with(b"\x89PNG") { "image/png" } else { "image/webp" };
        let (uri, _) = self.inbox.save_media("", &data, mime, file_name(mime)).map_err(|e| EngineError::msg(e.to_string()))?;
        let db = self.inbox.db();
        db.execute("INSERT OR IGNORE INTO sticker_pack (pack_id, network, title, ts) VALUES (?, 'local', 'My stickers', ?)", params![MINE, now_ms()])?;
        let pos: i64 = db.query_row("SELECT COALESCE(MAX(pos), -1) + 1 FROM sticker_pack_item WHERE pack_id=?", [MINE], |r| r.get(0))?;
        db.execute("INSERT INTO sticker_pack_item (pack_id, pos, uri, emoji, mime) VALUES (?,?,?,?,?)", params![MINE, pos, uri, emoji, mime])?;
        Ok(uri)
    }

    /// Removes a whole pack, or one of its stickers (`url` not empty).
    pub fn remove_sticker(&self, pack_id: String, url: String) -> R<()> {
        ready(&self.inbox);
        let gone: Vec<String> = {
            let db = self.inbox.db();
            let gone: Vec<String> = {
                let mut st = db.prepare("SELECT uri FROM sticker_pack_item WHERE pack_id=?1 AND (?2 = '' OR uri = ?2)")?;
                st.query_map(params![pack_id, url], |r| r.get(0))?.flatten().collect()
            };
            db.execute("DELETE FROM sticker_pack_item WHERE pack_id=?1 AND (?2 = '' OR uri = ?2)", params![pack_id, url])?;
            if url.is_empty() {
                db.execute("DELETE FROM sticker_pack WHERE pack_id=?", [&pack_id])?;
            }
            gone
        };
        forget_files(&self.inbox, &gone);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ZIP archive of `(name, data, deflated)` entries.
    fn zip_of(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut zip = Vec::new();
        let mut dir = Vec::new();
        for (name, body, deflate) in entries {
            let packed = if *deflate {
                let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                std::io::Write::write_all(&mut z, body).unwrap();
                z.finish().unwrap()
            } else {
                body.to_vec()
            };
            let method = if *deflate { 8u8 } else { 0 };
            let offset = zip.len() as u32;
            zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            zip.extend_from_slice(&[20, 0, 0, 0, method, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            zip.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            zip.extend_from_slice(&(body.len() as u32).to_le_bytes());
            zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
            zip.extend_from_slice(&0u16.to_le_bytes());
            zip.extend_from_slice(name.as_bytes());
            zip.extend_from_slice(&packed);
            dir.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            dir.extend_from_slice(&[20, 0, 20, 0, 0, 0, method, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            dir.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            dir.extend_from_slice(&(body.len() as u32).to_le_bytes());
            dir.extend_from_slice(&(name.len() as u16).to_le_bytes());
            dir.extend_from_slice(&[0; 12]);
            dir.extend_from_slice(&offset.to_le_bytes());
            dir.extend_from_slice(name.as_bytes());
        }
        let at = zip.len() as u32;
        zip.extend_from_slice(&dir);
        zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        let n = entries.len() as u16;
        zip.extend_from_slice(&[0, 0, 0, 0]);
        zip.extend_from_slice(&n.to_le_bytes());
        zip.extend_from_slice(&n.to_le_bytes());
        zip.extend_from_slice(&(dir.len() as u32).to_le_bytes());
        zip.extend_from_slice(&at.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip
    }

    #[test]
    fn reads_stored_and_deflated_files() {
        let zip = zip_of(&[("a.webp", b"RIFF-first", false), ("pack/b.webp", b"hello hello hello hello", true)]);
        let files = unzip(&zip).unwrap();
        assert_eq!(files, vec![("a.webp".to_string(), b"RIFF-first".to_vec()), ("pack/b.webp".to_string(), b"hello hello hello hello".to_vec())]);
        assert!(unzip(b"not a zip").is_err());
        assert!(unzip(&zip[..zip.len() - 30]).is_err(), "cut short");
    }

    #[test]
    fn a_zip_bomb_is_refused() {
        // Five files of 15 MiB of zeros (each a few KiB packed): over the 64 MiB in all.
        let big = vec![0u8; 15 << 20];
        let names: Vec<String> = (0..5).map(|i| format!("{i}.webp")).collect();
        let entries: Vec<(&str, &[u8], bool)> = names.iter().map(|n| (n.as_str(), big.as_slice(), true)).collect();
        let zip = zip_of(&entries);
        assert!(zip.len() < 1 << 20);
        assert_eq!(unzip(&zip).unwrap_err(), "the archive is too large");
        assert_eq!(unzip(&zip_of(&entries[..4])).unwrap().len(), 4);
    }

    #[test]
    fn packs_are_kept_once_and_removed_with_their_files() {
        struct Sink;
        impl crate::inbox::ChangeListener for Sink {
            fn on_change(&self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("omnicore-stickers-{}", now_ms()));
        let e = Engine::open(dir.to_string_lossy().into(), std::sync::Arc::new(Sink)).unwrap();
        let pack = |n: usize| ImportedPack {
            remote: "42".into(),
            title: "Cats".into(),
            stickers: (0..n).map(|i| PackSticker { data: vec![i as u8; 10], mime: "image/webp".into(), emoji: "🐱".into() }).collect(),
        };
        let id = keep_pack(&e.inbox, "telegram", pack(3)).unwrap();
        assert_eq!(keep_pack(&e.inbox, "telegram", pack(2)).unwrap(), id, "the same pack again replaces it");
        let packs: Value = serde_json::from_str(&e.sticker_packs().unwrap()).unwrap();
        assert_eq!(packs.as_array().unwrap().len(), 1);
        assert_eq!(packs[0]["stickers"].as_array().unwrap().len(), 2);
        let first = packs[0]["stickers"][0]["url"].as_str().unwrap().to_string();
        let file = e.inbox.media_file(&first).unwrap();

        let png = dir.join("made.png");
        std::fs::write(&png, b"\x89PNG....").unwrap();
        e.add_my_sticker(png.to_string_lossy().into(), "".into()).unwrap();
        let packs: Value = serde_json::from_str(&e.sticker_packs().unwrap()).unwrap();
        assert_eq!(packs[0]["mine"], true, "the user's own pack comes first");
        assert_eq!(packs[0]["stickers"][0]["mime"], "image/png");

        e.remove_sticker(id.clone(), first.clone()).unwrap();
        assert!(!std::path::Path::new(&file).exists());
        e.remove_sticker(id, String::new()).unwrap();
        let packs: Value = serde_json::from_str(&e.sticker_packs().unwrap()).unwrap();
        assert_eq!(packs.as_array().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
