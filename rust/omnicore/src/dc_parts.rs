//! A Discord message as Discord shows it, in several parts: its text (or first file), then
//! each other file, sticker and played embed (a GIF from the GIF picker, a video Discord keeps
//! a copy of) on its own. The first part is stored under the message's ID, the others under
//! "<message id>/<key>", so replies, reactions, reads, edits and deletions still reach the
//! message itself (see `message_id`).
//!
//! Also the message's later changes: an edit (or a link preview read later, which is not an
//! edit), files taken out of it, and deletions, one or many at once.
//!
//! Written from Discord's message objects and gateway events as Discord sends them.

use serde_json::{Value, json};

use super::{Dc, NET, is_cdn, parse_time};
use crate::inbox::{NewMessage, now_ms};

/// The Discord message a stored part belongs to: parts after the first are "<id>/<key>".
pub(crate) fn message_id(remote: &str) -> &str {
    remote.split('/').next().unwrap_or(remote)
}

/// Whether a message is only a GIF picker's link: its text is the link of its one embed, a
/// GIF (gifv) or a picture with only a thumbnail. Discord shows the GIF, not the link.
pub(crate) fn plain_gif(m: &Value) -> bool {
    let Some([e]) = m["embeds"].as_array().map(Vec::as_slice) else { return false };
    let kind = e["type"].as_str().unwrap_or_default();
    let gif_video = kind == "gifv" && e["video"].is_object();
    let gif_image = kind == "image" && e["image"].is_null() && e["thumbnail"].is_object() && e["title"].as_str().unwrap_or_default().is_empty();
    let text = m["content"].as_str().unwrap_or_default().trim();
    let only_link = text == e["url"].as_str().unwrap_or_default() || (text.starts_with("https://") || text.starts_with("http://")) && !text.contains(char::is_whitespace);
    (gif_video || gif_image) && !text.is_empty() && only_link
}

/// Whether Discord plays an embed as media rather than drawing it as a card: a GIF, a video
/// Discord keeps a copy of (`video.proxy_url`; a YouTube link has none and stays a preview),
/// a GIF link's picture.
fn is_media_embed(e: &Value, plain: bool) -> bool {
    match e["type"].as_str().unwrap_or_default() {
        "gifv" => e["video"].is_object(),
        "video" => e["video"]["proxy_url"].as_str().is_some_and(|u| !u.is_empty()),
        "image" => plain && e["image"].is_null() && e["thumbnail"].is_object(),
        _ => false,
    }
}

/// The message without the embeds shown as their own parts (what is left is drawn as cards).
pub(crate) fn without_media_embeds(m: &Value) -> Option<Value> {
    let plain = plain_gif(m);
    let list = m["embeds"].as_array()?;
    if !list.iter().any(|e| is_media_embed(e, plain)) {
        return None;
    }
    let mut out = m.clone();
    out["embeds"] = json!(list.iter().filter(|e| !is_media_embed(e, plain)).cloned().collect::<Vec<_>>());
    Some(out)
}

/// A picture's type from its address, for an embed's thumbnail (Discord doesn't say it).
fn image_mime(url: &str) -> &'static str {
    let path = url.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    if path.ends_with(".gif") {
        "image/gif"
    } else if path.ends_with(".png") {
        "image/png"
    } else if path.ends_with(".webp") {
        "image/webp"
    } else {
        "image/jpeg"
    }
}

impl Dc {
    /// A file of a message: picture, video, audio (a voice message with its waveform) or any
    /// file, with its size and spoiler mark.
    pub(super) fn attachment_content(&self, room: &str, a: &Value) -> Value {
        use base64::Engine as _;
        let mime = a["content_type"].as_str().unwrap_or("application/octet-stream").to_string();
        let name = a["filename"].as_str().unwrap_or("file").to_string();
        let url = self.inbox.media_later(room, &json!({ "type": "dc", "url": a["url"], "proxy": a["proxy_url"] }));
        let mut info = json!({ "mimetype": mime, "size": a["size"] });
        if let (Some(w), Some(h)) = (a["width"].as_i64(), a["height"].as_i64()) {
            info["w"] = json!(w);
            info["h"] = json!(h);
        }
        let flags = a["flags"].as_i64().unwrap_or(0);
        let mut c = if mime.starts_with("image/") {
            json!({ "msgtype": "m.image", "body": name, "url": url, "info": info })
        } else if mime.starts_with("video/") {
            json!({ "msgtype": "m.video", "body": name, "url": url, "info": info })
        } else if mime.starts_with("audio/") {
            let ms = (a["duration_secs"].as_f64().unwrap_or(0.0) * 1000.0) as i64;
            info["duration"] = json!(ms);
            let mut c = json!({ "msgtype": "m.audio", "body": name, "url": url, "info": info });
            if flags & 8192 != 0 || a.get("waveform").is_some() {
                c["body"] = json!("Voice message");
                c["org.matrix.msc3245.voice"] = json!({});
                let wave: Vec<i64> = a["waveform"].as_str().and_then(|w| super::B64.decode(w).ok()).map(|b| b.iter().map(|x| *x as i64 * 4).collect()).unwrap_or_default();
                c["org.matrix.msc1767.audio"] = json!({ "duration": ms, "waveform": wave });
            }
            c
        } else {
            json!({ "msgtype": "m.file", "body": name, "filename": name, "url": url, "info": info })
        };
        if crate::dc_rich::is_spoiler(a) {
            // Hidden until tapped (MSC4193's key).
            c["page.codeberg.everypizza.msc4193.spoiler"] = json!(true);
        }
        c
    }

    /// A sticker. PNG and APNG (Android doesn't animate those) are asked as WebP, GIF as it
    /// is; Discord's own stickers are Lottie drawings.
    pub(super) fn sticker_content(&self, room: &str, s: &Value) -> Value {
        let id = s["id"].as_str().unwrap_or_default();
        let (address, mime) = match s["format_type"].as_i64().unwrap_or(1) {
            3 => (format!("https://cdn.discordapp.com/stickers/{id}.json"), "application/json"),
            4 => (format!("https://media.discordapp.net/stickers/{id}.gif?size=320"), "image/gif"),
            _ => (format!("https://media.discordapp.net/stickers/{id}.webp?size=320&animated=true"), "image/webp"),
        };
        let url = self.inbox.media_later(room, &json!({ "type": "dc", "url": address }));
        json!({ "msgtype": "m.image", "type": "m.sticker", "body": s["name"], "url": url, "info": { "mimetype": mime } })
    }

    /// An embed Discord plays (see `is_media_embed`) as a video or picture message, from
    /// Discord's own copy (Mosaik fetches only from Discord's hosts: None otherwise, and the
    /// embed stays a card). A GIF says so, for the app to play it on a loop without sound.
    pub(super) fn embed_media(&self, room: &str, e: &Value) -> Option<Value> {
        let kind = e["type"].as_str().unwrap_or_default();
        let video = &e["video"];
        let (src, size, is_video) = if kind == "image" {
            (e["thumbnail"]["proxy_url"].as_str().or(e["thumbnail"]["url"].as_str()), &e["thumbnail"], false)
        } else {
            (video["proxy_url"].as_str().filter(|u| !u.is_empty()).or(video["url"].as_str()), video, true)
        };
        let src = src.filter(|u| is_cdn(u))?;
        let url = self.inbox.media_later(room, &json!({ "type": "dc", "url": src }));
        let mut info = json!({ "mimetype": if is_video { "video/mp4" } else { image_mime(src) } });
        if let (Some(w), Some(h)) = (size["width"].as_i64(), size["height"].as_i64()) {
            info["w"] = json!(w);
            info["h"] = json!(h);
        }
        let gif = kind == "gifv" || (kind == "image" && info["mimetype"] == "image/gif");
        if gif && is_video {
            for k in ["fi.mau.gif", "fi.mau.loop", "fi.mau.autoplay", "fi.mau.hide_controls", "fi.mau.no_audio"] {
                info[k] = json!(true);
            }
        }
        let body = if gif { "GIF".to_string() } else { e["url"].as_str().unwrap_or("Video").to_string() };
        Some(json!({ "msgtype": if is_video { "m.video" } else { "m.image" }, "body": body, "url": url, "info": info }))
    }

    /// Every part of a message, the first under the key "" (None of them: nothing shown).
    pub(super) fn parts(&self, room: &str, m: &Value) -> Vec<(String, Value)> {
        let mut out: Vec<(String, Value)> = vec![];
        if let Some(c) = self.content(room, m) {
            out.push((String::new(), c));
        }
        // A forwarded message's files are in its snapshot.
        let src = m["message_snapshots"].as_array().and_then(|a| a.first()).map(|s| &s["message"]).filter(|x| x.is_object()).unwrap_or(m);
        let atts = src["attachments"].as_array().cloned().unwrap_or_default();
        let stickers = src["sticker_items"].as_array().cloned().unwrap_or_default();
        // The first file (else the first sticker) is the main part's own (see `content`).
        for (i, a) in atts.iter().enumerate().skip(1) {
            let key = a["id"].as_str().map(String::from).unwrap_or_else(|| format!("a{i}"));
            out.push((key, self.attachment_content(room, a)));
        }
        for (i, s) in stickers.iter().enumerate().skip(usize::from(atts.is_empty())) {
            let key = s["id"].as_str().map(String::from).unwrap_or_else(|| format!("s{i}"));
            out.push((key, self.sticker_content(room, s)));
        }
        let plain = plain_gif(src);
        let main_is_gif = plain && atts.is_empty() && stickers.is_empty();
        for (i, e) in src["embeds"].as_array().into_iter().flatten().enumerate() {
            if !is_media_embed(e, plain) || (main_is_gif && i == 0) {
                continue;
            }
            // Discord gives one embed per address.
            let key = format!("v{i}");
            if let Some(c) = self.embed_media(room, e) {
                out.push((key, c));
            }
        }
        // Nothing but parts (a bot's video alone): the first one is the message.
        if out.first().is_some_and(|(k, _)| !k.is_empty()) {
            out[0].0.clear();
        }
        out
    }

    /// The stored IDs of a message's parts after the first.
    pub(super) fn part_ids(&self, room: &str, id: &str) -> Vec<String> {
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare("SELECT remote_id FROM rs_message WHERE room_id=?1 AND remote_id LIKE ?2 || '/%'") else { return vec![] };
        st.query_map(rusqlite::params![room, id], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// Stores the parts after the first, quietly (the first one tells about the message).
    pub(super) fn store_parts(&self, room: &str, id: &str, parts: &[(String, Value)], author: &str, mine: bool, ts: i64) {
        for (key, content) in parts.iter().filter(|(k, _)| !k.is_empty()) {
            self.inbox.add_message(NET, NewMessage {
                room,
                remote_id: &format!("{id}/{key}"),
                remote_sender: if mine { "" } else { author },
                mine,
                ts,
                content: content.clone(),
                status: "sent",
                live: false,
            });
        }
    }

    /// MESSAGE_UPDATE of a whole message. Discord also sends one when it has read a link
    /// (its preview, a GIF picker's GIF): without `edited_timestamp` that isn't an edit and
    /// the message doesn't say "edited". Files taken out go; a GIF read later comes in.
    pub(super) fn update_message(&self, room: &str, d: &Value) {
        let id = d["id"].as_str().unwrap_or_default();
        if id.is_empty() || self.inbox.event_of(room, id).is_none() {
            return;
        }
        let parts = self.parts(room, d);
        let edited = d["edited_timestamp"].as_str().and_then(parse_time);
        if let Some((_, c)) = parts.first().filter(|(k, _)| k.is_empty()) {
            match edited {
                Some(ts) => self.inbox.edit(room, id, c.clone(), ts),
                None => {
                    let new = c.clone();
                    self.inbox.update_content(room, id, |old| {
                        let mut new = new;
                        // The reply stays (the update doesn't repeat it).
                        if let Some(rel) = old.get("m.relates_to") {
                            new["m.relates_to"] = rel.clone();
                        }
                        // Taken out of `old` in either case, for the comparison.
                        let same = {
                            let mut a = old.clone();
                            let mut b = new.clone();
                            for v in [&mut a, &mut b] {
                                if let Some(o) = v.as_object_mut() {
                                    // A new download address is made each time: not a change.
                                    o.remove("url");
                                }
                            }
                            a == b
                        };
                        if same {
                            return false;
                        }
                        *old = new;
                        true
                    });
                }
            }
        }
        let keys: Vec<String> = parts.iter().filter(|(k, _)| !k.is_empty()).map(|(k, _)| format!("{id}/{k}")).collect();
        for gone in self.part_ids(room, id).into_iter().filter(|r| !keys.contains(r)) {
            self.inbox.redact(room, &gone);
        }
        let (mine, author) = match self.inbox.author_of(room, id) {
            Some(None) => (true, String::new()),
            Some(Some(a)) => (false, a),
            None => return,
        };
        let ts = d["timestamp"].as_str().and_then(parse_time).unwrap_or_else(now_ms);
        self.store_parts(room, id, &parts, &author, mine, ts);
    }

    /// A message deleted on Discord: all its parts go.
    pub(super) fn delete_message(&self, room: &str, id: &str) {
        for part in self.part_ids(room, id) {
            self.inbox.redact(room, &part);
        }
        self.inbox.redact(room, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use crate::inbox::Inbox;

    struct Sink(Mutex<Vec<String>>);
    impl crate::inbox::ChangeListener for Sink {
        fn on_change(&self, change_json: String) {
            self.0.lock().unwrap().push(change_json);
        }
    }

    fn setup(tag: &str) -> (std::path::PathBuf, Arc<Inbox>, Dc, String) {
        let dir = std::env::temp_dir().join(format!("omni-dc-{tag}-{}", super::super::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Sink(Mutex::new(vec![])))).unwrap());
        inbox.set_setting("dc.me", "100000000000000001");
        let dc = Dc::new(inbox.clone(), 0);
        let (room, _) = inbox.room_for(NET, "100000000000000001", "200000000000000001", true, "Pseudo");
        (dir, inbox, dc, room)
    }

    /// "Mark unread" elsewhere: a text and its files are one unread message.
    #[test]
    fn a_message_with_files_counts_once() {
        let (dir, inbox, dc, room) = setup("unread");
        for id in ["300000000000000001", "300000000000000002", "300000000000000002/a1", "300000000000000002/a2"] {
            inbox.add_message(NET, NewMessage { room: &room, remote_id: id, remote_sender: "7", mine: false, ts: 1, content: json!({ "msgtype": "m.text", "body": id }), status: "sent", live: false });
        }
        dc.on_ack(crate::dc::read::Ack { channel: "200000000000000001".into(), message: 300_000_000_000_000_001, manual: true, mentions: None });
        let unread: i64 = inbox.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(unread, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn content_of(inbox: &Inbox, room: &str, remote: &str) -> Value {
        let ev = inbox.event_of(room, remote).expect("stored");
        let (c, redacted): (String, bool) = inbox.db().query_row("SELECT content, redacted FROM event WHERE event_id=?", [&ev], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        if redacted {
            return Value::Null;
        }
        serde_json::from_str(&c).unwrap()
    }

    fn author() -> Value {
        json!({ "id": "100000000000000002", "username": "pseudo", "global_name": "Pseudo", "avatar": null })
    }

    fn att(id: &str, name: &str, mime: &str) -> Value {
        json!({ "id": id, "filename": name, "content_type": mime, "size": 10, "url": format!("https://cdn.discordapp.com/attachments/1/{id}/{name}"), "proxy_url": "" })
    }

    /// Three photos and a caption: the caption on the first, each photo shown; deleting the
    /// message removes all three; actions on a later photo reach the message itself.
    #[test]
    fn every_file_of_a_message_is_shown() {
        let (dir, inbox, dc, room) = setup("parts");
        let m = json!({ "id": "300000000000000001", "channel_id": "200000000000000001", "type": 0, "content": "les vacances",
            "author": author(), "timestamp": "2026-12-01T10:00:00.000000+00:00", "embeds": [],
            "attachments": [att("11", "a.jpg", "image/jpeg"), att("12", "b.jpg", "image/jpeg"), att("13", "c.pdf", "application/pdf")] });
        dc.store(&room, &m, true).expect("stored");
        let first = content_of(&inbox, &room, "300000000000000001");
        assert_eq!((first["msgtype"].as_str(), first["caption"].as_str()), (Some("m.image"), Some("les vacances")));
        assert_eq!(content_of(&inbox, &room, "300000000000000001/12")["msgtype"], "m.image");
        assert_eq!(content_of(&inbox, &room, "300000000000000001/13")["msgtype"], "m.file");
        assert_eq!(message_id("300000000000000001/13"), "300000000000000001");
        assert_eq!(message_id("300000000000000001"), "300000000000000001");
        // Stored again (history): nothing doubled.
        dc.store(&room, &m, false);
        assert_eq!(dc.part_ids(&room, "300000000000000001").len(), 2);
        // An edit that takes the PDF out: the caption changes, the PDF goes, the photo stays.
        let mut e = m.clone();
        e["content"] = json!("les vacances !");
        e["edited_timestamp"] = json!("2026-12-01T10:05:00.000000+00:00");
        e["attachments"] = json!([att("11", "a.jpg", "image/jpeg"), att("12", "b.jpg", "image/jpeg")]);
        dc.update_message(&room, &e);
        assert_eq!(content_of(&inbox, &room, "300000000000000001")["caption"], "les vacances !");
        assert!(content_of(&inbox, &room, "300000000000000001/13").is_null());
        assert_eq!(content_of(&inbox, &room, "300000000000000001/12")["msgtype"], "m.image");
        dc.delete_message(&room, "300000000000000001");
        for r in ["300000000000000001", "300000000000000001/12"] {
            assert!(content_of(&inbox, &room, r).is_null(), "{r} deleted");
        }
        // Two stickers: both shown.
        let s = json!({ "id": "300000000000000002", "type": 0, "content": "", "author": author(), "attachments": [], "embeds": [],
            "sticker_items": [{ "id": "51", "name": "Wave", "format_type": 1 }, { "id": "52", "name": "Cat", "format_type": 4 }] });
        dc.store(&room, &s, false);
        assert_eq!(content_of(&inbox, &room, "300000000000000002")["body"], "Wave");
        assert_eq!(content_of(&inbox, &room, "300000000000000002/52")["info"]["mimetype"], "image/gif");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The GIF picker sends a Tenor link; Discord reads it a moment later (an update without
    /// `edited_timestamp`): the link becomes the GIF itself, not marked edited.
    #[test]
    fn gif_picker_links_become_the_gif() {
        let (dir, inbox, dc, room) = setup("gif");
        let link = "https://tenor.com/view/cat-dance-gif-123";
        let m = json!({ "id": "300000000000000003", "type": 0, "content": link, "author": author(), "attachments": [], "embeds": [],
            "timestamp": "2026-12-01T10:00:00.000000+00:00", "edited_timestamp": null });
        dc.store(&room, &m, true).expect("stored");
        assert_eq!(content_of(&inbox, &room, "300000000000000003")["msgtype"], "m.text");
        let mut u = m.clone();
        u["embeds"] = json!([{ "type": "gifv", "url": link, "provider": { "name": "Tenor" },
            "thumbnail": { "url": "https://media.tenor.com/x.png", "proxy_url": "https://images-ext-1.discordapp.net/external/a/https/media.tenor.com/x.png", "width": 498, "height": 280 },
            "video": { "url": "https://media.tenor.com/x.mp4", "proxy_url": "https://images-ext-1.discordapp.net/external/b/https/media.tenor.com/x.mp4", "width": 498, "height": 280 } }]);
        assert!(plain_gif(&u));
        dc.update_message(&room, &u);
        let c = content_of(&inbox, &room, "300000000000000003");
        assert_eq!((c["msgtype"].as_str(), c["body"].as_str(), c["info"]["w"].as_i64()), (Some("m.video"), Some("GIF"), Some(498)));
        assert_eq!(c["info"]["fi.mau.loop"], true);
        assert!(c.get("com.omnichat.discord").is_none(), "no card besides the GIF");
        let ev = inbox.event_of(&room, "300000000000000003").unwrap();
        let edited: Option<i64> = inbox.db().query_row("SELECT edited_ts FROM event WHERE event_id=?", [&ev], |r| r.get(0)).unwrap();
        assert!(edited.unwrap_or(0) == 0, "a link read later isn't an edit");
        let (_, source) = inbox.media_source(c["url"].as_str().unwrap()).unwrap();
        assert!(source["url"].as_str().unwrap().ends_with("x.mp4"));
        // Text with a GIF: the text, and the GIF on its own.
        let mut t = u.clone();
        t["id"] = json!("300000000000000004");
        t["content"] = json!(format!("trop bien {link}"));
        assert!(!plain_gif(&t));
        dc.store(&room, &t, false);
        let c = content_of(&inbox, &room, "300000000000000004");
        assert_eq!(c["msgtype"], "m.text");
        assert!(c["com.omnichat.discord"]["embeds"].as_array().is_none_or(Vec::is_empty), "the GIF isn't drawn twice");
        assert_eq!(content_of(&inbox, &room, "300000000000000004/v0")["msgtype"], "m.video");
        // A YouTube video (no copy at Discord) stays a link preview.
        let yt = json!({ "type": "video", "url": "https://youtu.be/x", "title": "Clip", "video": { "url": "https://www.youtube.com/embed/x" } });
        assert!(!is_media_embed(&yt, false));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
