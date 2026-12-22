// One story posted to several accounts at once: the accounts that can post one
// (`story_targets`), the story posted to one of them (`post_story`, the app calls it for each
// target in turn, with a pause between them), and what Instagram's story adds: its music
// catalogue and the people one can mention.
//
// Per network, the way Mosaik already talks to it:
// - Instagram: rupload + media/configure_to_story/ (photo or video), with the mention and music
//   stickers and the close friends audience in the configure fields (ig/story.rs).
// - WhatsApp: a status (text on a colour, or a photo or video with a caption) to the audience
//   set on the phone (its status privacy: contacts, all but some, only some, close friends or a
//   list, wa/manage.rs), as the phone's own status does; none while that can't be told.
// - Telegram: stories.sendStory on the user's profile, everyone or close friends.
// - Snapchat, Messenger, Signal, TikTok, Discord: no way to post a story in the engine (see
//   `UNSUPPORTED`); listed so the app can say so.

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::ig::story::{PLAYLIST_FOR_YOU, PLAYLIST_SAVED, PLAYLIST_TRENDING, StoryMention, StoryMusic, story_fields};

type R<T> = Result<T, EngineError>;

/// Why a network's accounts can't post a story from here.
const UNSUPPORTED: &[(&str, &str)] = &[
    ("snapchat", "Snapchat stories can't be posted from Mosaik yet"),
    ("messenger", "Messenger stories can't be posted from Mosaik yet"),
    ("signal", "Signal stories can't be posted from Mosaik yet"),
    ("tiktok", "TikTok stories can't be posted from Mosaik yet"),
    ("discord", "Discord has no stories"),
    ("slack", "Slack has no stories"),
];

/// What a network's story can carry: (photo, video, text only, music, mentions, close friends).
fn abilities(network: &str) -> Option<(bool, bool, bool, bool, bool, bool)> {
    match network {
        "instagram" => Some((true, true, false, true, true, true)),
        "whatsapp" => Some((true, true, true, false, false, false)),
        "telegram" => Some((true, true, false, false, false, true)),
        _ => None,
    }
}

/// The story targets of the `networks()` list: each account logged in, with what its story can
/// carry, the default account of each network marked; accounts that can't post one carry the
/// reason. Accounts that live on the paired phone are left out (posting goes from the phone).
pub(crate) fn targets_of(networks: &Value) -> Vec<Value> {
    let mut out = vec![];
    for n in networks.as_array().into_iter().flatten() {
        let id = n["id"].as_str().unwrap_or("");
        let logins: Vec<&Value> = n["logins"].as_array().into_iter().flatten().filter(|l| l["via_phone"] != json!(true)).collect();
        if logins.is_empty() || id == "sms" {
            continue;
        }
        for l in logins {
            let mut t = json!({
                "network": id, "network_name": n["name"], "login_id": l["id"], "name": l["name"],
                "default": l["default"] == json!(true),
            });
            match abilities(id) {
                Some((photo, video, text, music, mentions, close)) => {
                    t["supported"] = json!(true);
                    t["photo"] = json!(photo);
                    t["video"] = json!(video);
                    t["text"] = json!(text);
                    t["music"] = json!(music);
                    t["mentions"] = json!(mentions);
                    t["close_friends"] = json!(close);
                }
                None => {
                    t["supported"] = json!(false);
                    let why = UNSUPPORTED.iter().find(|(k, _)| *k == id).map(|(_, w)| *w).unwrap_or("Stories can't be posted on this network");
                    t["reason"] = json!(why);
                }
            }
            out.push(t);
        }
    }
    // A network's default account first, then the others in their order.
    out.sort_by_key(|t| (t["network"].as_str().unwrap_or("").to_string(), t["default"] != json!(true)));
    out
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn num(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

#[uniffi::export]
impl Engine {
    /// Every account that is logged in, as a target of a story: `[{network, network_name,
    /// login_id, name, default, supported, photo, video, text, music, mentions, close_friends,
    /// reason, audience}]`. `text`: a story of text alone (the others take a picture of the
    /// text). `audience`: who sees it, `{known, mode, count, reason}`: on WhatsApp the status
    /// audience set on the phone (`known` false: it can't be told, and nothing is posted
    /// there); elsewhere mode "everyone" (Telegram) or "network" (the account's own setting), or close
    /// friends when chosen.
    pub fn story_targets(&self) -> R<String> {
        let nets: Value = serde_json::from_str(&self.networks()?).unwrap_or(Value::Null);
        let mut out = targets_of(&nets);
        for t in out.iter_mut().filter(|t| t["supported"] == json!(true)) {
            t["audience"] = if t["network"] == "whatsapp" {
                let wa = self.wa.of(t["login_id"].as_str().unwrap_or(""));
                self.rt.block_on(async move { wa.status_audience_info().await })
            } else if t["network"] == "telegram" {
                // tg/story.rs: everyone, unless close friends only is asked.
                json!({ "known": true, "mode": "everyone" })
            } else {
                json!({ "known": true, "mode": "network" })
            };
        }
        Ok(Value::Array(out).to_string())
    }

    /// Posts one story with one account. [story_json]: `{path, video, cover, w, h,
    /// duration_ms, text, bg_argb, close_friends, mentions: [{user_id, x, y, width, height}],
    /// music: {id, cluster_id, title, artist, start_ms, clip_ms, session}}`. `path` is a photo
    /// (or an MP4 with `video`, its first picture in `cover`), empty for a WhatsApp text status
    /// (`text` on `bg_argb`); `text` is the caption elsewhere. Returns the story's ID.
    pub fn post_story(&self, network: String, login_id: String, story_json: String) -> R<String> {
        let st: Value = serde_json::from_str(&story_json).map_err(|_| EngineError::msg("bad story"))?;
        let path = s(&st, "path");
        let video = st["video"].as_bool().unwrap_or(false);
        let text = s(&st, "text");
        let close = st["close_friends"].as_bool().unwrap_or(false);
        let (w, h, ms) = (num(&st, "w") as u32, num(&st, "h") as u32, num(&st, "duration_ms"));
        if path.is_empty() && network != "whatsapp" {
            return Err(EngineError::msg("a story needs a photo or a video here"));
        }
        if video && (w == 0 || h == 0 || ms == 0) {
            return Err(EngineError::msg("the video's size and length are needed"));
        }
        match network.as_str() {
            "instagram" => {
                let mentions = StoryMention::list(&st["mentions"]);
                let music = StoryMusic::from_json(&st["music"]);
                let ig = self.ig.of(&login_id);
                if video {
                    // Music goes on photo stories only (a video keeps its own sound).
                    let fields = story_fields(&mentions, None, close);
                    let mp4 = std::fs::read(&path).map_err(|_| EngineError::msg("the video can't be read"))?;
                    let cover = std::fs::read(s(&st, "cover")).map_err(|_| EngineError::msg("the video's picture can't be read"))?;
                    self.rt.block_on(async move { ig.post_video_story_with(mp4, cover, w, h, ms, fields).await })
                } else {
                    let fields = story_fields(&mentions, music.as_ref(), close);
                    let img = image::open(&path).map_err(|_| EngineError::msg("a story must be a photo (JPEG, PNG or WebP)"))?;
                    let (w, h) = (img.width(), img.height());
                    let mut jpeg = std::io::Cursor::new(Vec::new());
                    img.to_rgb8().write_to(&mut jpeg, image::ImageFormat::Jpeg).map_err(|e| EngineError::msg(e.to_string()))?;
                    self.rt.block_on(async move { ig.post_story_with(jpeg.into_inner(), w, h, fields).await }).map(|(pk, _)| pk)
                }
            }
            "whatsapp" => {
                let media = if path.is_empty() {
                    if text.trim().is_empty() {
                        return Err(EngineError::msg("nothing to post"));
                    }
                    None
                } else {
                    let data = std::fs::read(&path).map_err(|e| EngineError::msg(e.to_string()))?;
                    let mime = if video { "video/mp4".to_string() } else { crate::engine_send::mime_of(&crate::engine_send::file_name(&path)) };
                    Some((data, mime, (ms / 1000) as u32))
                };
                let bg = st["bg_argb"].as_i64().unwrap_or(0xFF2E6EA0u32 as i64) as u32;
                let wa = self.wa.of(&login_id);
                self.rt.block_on(async move { wa.post_status(&text, bg, media).await })
            }
            "telegram" => {
                let tg = self.tg.of(&login_id);
                self.rt.block_on(async move { tg.post_story(&path, video, ms, w, h, &text, close).await })
            }
            other => Err(EngineError::msg(
                UNSUPPORTED.iter().find(|(k, _)| *k == other).map(|(_, w)| *w).unwrap_or("Stories can't be posted on this network"),
            )),
        }
    }

    /// Songs of Instagram's catalogue for a story: `[{id, cluster_id, title, artist,
    /// duration_ms, cover, preview, highlights, explicit, uses, session}]` (`preview`: 30 s of
    /// the song to listen to; `highlights`: where Instagram suggests the clip starts, in ms).
    pub fn instagram_music_search(&self, login_id: String, query: String) -> R<String> {
        let q = query.trim().to_string();
        if q.is_empty() {
            return Ok("[]".into());
        }
        let ig = self.ig.of(&login_id);
        let list = self.rt.block_on(async move { ig.music_search(&q).await })?;
        Ok(Value::Array(list).to_string())
    }

    /// Instagram's lists of songs, as its music picker shows them: [list] "for_you" (its
    /// suggestions for the account), "trending" or "saved". Same items as the search.
    pub fn instagram_music_suggestions(&self, login_id: String, list: String) -> R<String> {
        let id = match list.as_str() {
            "trending" => PLAYLIST_TRENDING,
            "saved" => PLAYLIST_SAVED,
            _ => PLAYLIST_FOR_YOU,
        };
        let ig = self.ig.of(&login_id);
        let list = self.rt.block_on(async move { ig.music_playlist(id).await })?;
        Ok(Value::Array(list).to_string())
    }

    /// Accounts to mention on a story, as Instagram's search finds them: `[{user_id, username,
    /// name, pic, verified}]`.
    pub fn instagram_mention_search(&self, login_id: String, query: String) -> R<String> {
        let q = query.trim().trim_start_matches('@').to_string();
        if q.is_empty() {
            return Ok("[]".into());
        }
        let ig = self.ig.of(&login_id);
        let users = self.rt.block_on(async move { ig.search(&q).await })?;
        let out: Vec<Value> = users
            .iter()
            .filter(|u| !s(u, "username").is_empty())
            .map(|u| {
                let pk = u.get("pk").or_else(|| u.get("id")).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default();
                json!({ "user_id": pk, "username": s(u, "username"), "name": s(u, "full_name"), "pic": s(u, "profile_pic_url"),
                        "verified": u["is_verified"].as_bool().unwrap_or(false) })
            })
            .filter(|u| u["user_id"] != "" && u["user_id"] != "null")
            .take(20)
            .collect();
        Ok(Value::Array(out).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_of_the_accounts() {
        let nets = json!([
            { "id": "whatsapp", "name": "WhatsApp", "logins": [{ "id": "336", "name": "Me" }] },
            { "id": "instagram", "name": "Instagram", "logins": [{ "id": "1", "name": "A" }, { "id": "2", "name": "B", "default": true }] },
            { "id": "snapchat", "name": "Snapchat", "logins": [{ "id": "s", "name": "S" }] },
            { "id": "telegram", "name": "Telegram", "logins": [{ "id": "t", "name": "T", "via_phone": true }] },
            { "id": "sms", "name": "SMS", "logins": [{ "id": "sms", "name": "This phone" }] },
            { "id": "discord", "name": "Discord", "logins": [] },
        ]);
        let t = targets_of(&nets);
        let ids: Vec<(&str, &str)> = t.iter().map(|x| (x["network"].as_str().unwrap(), x["login_id"].as_str().unwrap())).collect();
        // The default Instagram account first; phone-hosted, SMS and empty networks left out.
        assert_eq!(ids, vec![("instagram", "2"), ("instagram", "1"), ("snapchat", "s"), ("whatsapp", "336")]);
        assert_eq!(t[0]["default"], true);
        assert_eq!(t[0]["music"], true);
        assert_eq!(t[0]["close_friends"], true);
        assert_eq!(t[2]["supported"], false);
        assert!(t[2]["reason"].as_str().unwrap().contains("Snapchat"));
        assert_eq!(t[3]["text"], true);
        assert_eq!(t[3]["music"], false);
    }
}
