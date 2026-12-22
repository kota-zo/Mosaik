//! Posting a story with more than a picture: Instagram's music (its catalogue searched, its
//! suggestions and trends, a clip of a song attached as the music sticker), people mentioned
//! (mention stickers) and close friends only.
//!
//! The catalogue is read the way instagram.com reads it for a note's song (captured 6 Dec 2026
//! on the lab account): `PolarisNotesMusicSearchQuery` for a search, and
//! `PolarisNotesMusicPlaylistQuery` for the "For you" and "Popular" lists. The story itself goes
//! through `media/configure_to_story/` (as [Ig::post_story_with] does), with the sticker fields
//! the app sends next to the picture.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Ig, R, err};
use crate::inbox::now_ms;
use crate::instagram::uuid4;

pub const DOC_MUSIC_SEARCH: (&str, &str) = ("PolarisNotesMusicSearchQuery", "29278606831779411");
pub const DOC_MUSIC_PLAYLIST: (&str, &str) = ("PolarisNotesMusicPlaylistQuery", "29414456834861618");

/// The playlists of the music picker: "For you" (Instagram's suggestions for the account),
/// "Popular" (the trends) and the songs the account saved.
pub const PLAYLIST_FOR_YOU: &str = "2282005535164995";
pub const PLAYLIST_TRENDING: &str = "top_trends";
pub const PLAYLIST_SAVED: &str = "bookmarked";

/// How long a clip of a song plays on a photo story (the app's default).
pub const CLIP_MS: i64 = 15_000;

/// The picker's browse session: one ID for the searches and lists of a while, as the website
/// keeps one for as long as its picker is open.
static BROWSE: Mutex<Option<(String, Instant)>> = Mutex::new(None);

fn browse_session() -> String {
    let mut b = BROWSE.lock().unwrap_or_else(|e| e.into_inner());
    match &*b {
        Some((id, at)) if at.elapsed() < Duration::from_secs(1800) => id.clone(),
        _ => {
            let id = uuid4();
            *b = Some((id.clone(), Instant::now()));
            id
        }
    }
}

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// A song of the catalogue as the app shows it, from one item of a search or a playlist
/// (`{metadata, track}`, or the node of a playlist's edge). None for what can't be used.
pub(crate) fn track_of(item: &Value, session: &str) -> Option<Value> {
    let item = item.get("node").unwrap_or(item);
    let t = item.get("track")?;
    let asset = s(t, "audio_asset_id");
    let asset = if asset.is_empty() { s(t, "id") } else { asset };
    if asset.is_empty() {
        return None;
    }
    let meta = item.get("metadata").cloned().unwrap_or(Value::Null);
    if meta.get("allow_media_creation_with_music").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let highlights: Vec<i64> = t.get("highlight_start_times_in_ms").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_i64).collect();
    Some(json!({
        "id": asset, "cluster_id": s(t, "audio_cluster_id"), "title": s(t, "title"), "artist": s(t, "display_artist"),
        "duration_ms": t.get("duration_in_ms").and_then(Value::as_i64).unwrap_or(0), "cover": s(t, "cover_artwork_uri"),
        "preview": s(t, "web_30s_preview_download_url"), "highlights": highlights,
        "explicit": t.get("is_explicit").and_then(Value::as_bool).unwrap_or(false),
        "uses": s(&meta, "formatted_clips_media_count"), "session": session,
    }))
}

/// The songs of a search's or a playlist's answer.
pub(crate) fn tracks_of(data: &Value) -> Vec<Value> {
    let (session, items) = if let Some(sr) = data.get("xfb_ig_audio_search") {
        (s(sr, "alacorn_session_id"), sr.get("items").and_then(Value::as_array).cloned().unwrap_or_default())
    } else if let Some(pl) = data.get("xfb_ig_audio_playlist_connection") {
        (s(pl, "alacorn_session_id"), pl.pointer("/items/edges").and_then(Value::as_array).cloned().unwrap_or_default())
    } else {
        (String::new(), vec![])
    };
    items.iter().filter_map(|i| track_of(i, &session)).collect()
}

/// A song chosen for a story: what the app sends of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct StoryMusic {
    pub asset_id: String,
    pub cluster_id: String,
    pub title: String,
    pub artist: String,
    pub start_ms: i64,
    pub clip_ms: i64,
    pub session: String,
    /// Instagram marks the song explicit: its sticker says so as the app's does.
    pub explicit: bool,
}

impl StoryMusic {
    pub fn from_json(v: &Value) -> Option<Self> {
        let asset_id = s(v, "id");
        if asset_id.is_empty() {
            return None;
        }
        let num = |k: &str| v.get(k).and_then(Value::as_i64);
        Some(Self {
            asset_id,
            cluster_id: s(v, "cluster_id"),
            title: s(v, "title"),
            artist: s(v, "artist"),
            start_ms: num("start_ms").unwrap_or(0).max(0),
            clip_ms: num("clip_ms").filter(|n| *n > 0).unwrap_or(CLIP_MS).clamp(5_000, 60_000),
            session: s(v, "session"),
            explicit: v.get("explicit").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

/// A person mentioned on a story, where the picture shows their name (fractions of it).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StoryMention {
    pub user_id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl StoryMention {
    pub fn list(v: &Value) -> Vec<Self> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter(|m| !s(m, "user_id").is_empty())
            .map(|m| {
                let f = |k: &str, d: f64| m.get(k).and_then(Value::as_f64).unwrap_or(d).clamp(0.0, 1.0);
                Self { user_id: s(m, "user_id"), x: f("x", 0.5), y: f("y", 0.5), width: f("width", 0.5), height: f("height", 0.08) }
            })
            .collect()
    }
}

/// The configure fields of a story's stickers and audience, as the app sends them next to the
/// picture: `reel_mentions` and `tap_models` for people, `story_music_stickers` and
/// `music_params` for a song, `audience` "besties" for close friends.
pub(crate) fn story_fields(mentions: &[StoryMention], music: Option<&StoryMusic>, close_friends: bool) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut taps: Vec<Value> = mentions
        .iter()
        .map(|m| {
            json!({ "x": m.x, "y": m.y, "z": 0, "width": m.width, "height": m.height, "rotation": 0.0,
                    "type": "mention", "user_id": m.user_id, "is_sticker": false, "display_type": "mention_username" })
        })
        .collect();
    if !taps.is_empty() {
        out.push(("reel_mentions".into(), Value::Array(taps.clone()).to_string()));
    }
    if let Some(m) = music {
        let sticker = json!({
            "x": 0.5, "y": 0.5, "z": 0, "width": 0.0, "height": 0.0, "rotation": 0.0, "is_sticker": true,
            "type": "music", "display_type": "hidden", "tap_state": 0, "tap_state_str_id": "music_overlay_sticker_hidden",
            "audio_asset_id": m.asset_id, "audio_cluster_id": m.cluster_id, "song_name": m.title, "artist_name": m.artist,
            "audio_asset_start_time_in_ms": m.start_ms, "derived_content_start_time_in_ms": 0, "overlap_duration_in_ms": m.clip_ms,
            "product": "story_camera_music_overlay_post_capture", "alacorn_session_id": m.session, "browse_session_id": browse_session(),
            "hide_lyrics": true, "is_explicit": m.explicit,
        });
        out.push(("story_music_stickers".into(), json!([sticker.clone()]).to_string()));
        out.push((
            "music_params".into(),
            json!({
                "audio_asset_id": m.asset_id, "audio_cluster_id": m.cluster_id, "audio_asset_start_time_in_ms": m.start_ms,
                "derived_content_start_time_in_ms": 0, "overlap_duration_in_ms": m.clip_ms, "product": "story_camera_music_overlay_post_capture",
                "song_name": m.title, "artist_name": m.artist, "alacorn_session_id": m.session, "browse_session_id": browse_session(),
            })
            .to_string(),
        ));
        taps.push(sticker);
    }
    if !taps.is_empty() {
        out.push(("tap_models".into(), Value::Array(taps).to_string()));
    }
    if close_friends {
        out.push(("audience".into(), "besties".into()));
    }
    out
}

impl Ig {
    /// Songs of Instagram's catalogue matching [query] (an empty query gives none).
    pub async fn music_search(&self, query: &str) -> R<Vec<Value>> {
        // Logged in as the app: its own catalogue calls (ig/native/stories.rs).
        if let Some(n) = self.native_api() {
            return n.music_search(query, &browse_session()).await;
        }
        let v = self
            .graphql(DOC_MUSIC_SEARCH, json!({ "params": { "browse_session_id": browse_session(), "product": "music_notes", "q": query } }))
            .await?;
        Ok(tracks_of(&v))
    }

    /// The songs of one of the picker's lists ([PLAYLIST_FOR_YOU], [PLAYLIST_TRENDING]…).
    pub async fn music_playlist(&self, playlist: &str) -> R<Vec<Value>> {
        if let Some(n) = self.native_api() {
            return n.music_list(playlist, &browse_session()).await;
        }
        let v = self
            .graphql(DOC_MUSIC_PLAYLIST, json!({ "params": { "browse_session_id": browse_session(), "playlist_id": playlist, "product": "IG_MUSIC_NOTES" } }))
            .await?;
        if v.get("xfb_ig_audio_playlist_connection").is_none() {
            return Err(err("Instagram didn't send the songs"));
        }
        Ok(tracks_of(&v))
    }

    /// Publishes a video as a story with more of the app's fields (mentions, close friends);
    /// returns its ID. Instagram answers 202 while it still processes the video.
    pub async fn post_video_story_with(&self, mp4: Vec<u8>, cover: Vec<u8>, w: u32, h: u32, duration_ms: u64, extra: Vec<(String, String)>) -> R<String> {
        if let Some(n) = self.native_api() {
            return n.post_story_video(mp4, cover, (w, h, duration_ms), &extra).await;
        }
        let upload_id = now_ms().to_string();
        self.rupload_video(&upload_id, mp4, cover, w, h, duration_ms, false).await?;
        let secs = format!("{:.3}", duration_ms as f64 / 1000.0);
        let mut form: Vec<(&str, String)> = vec![
            ("caption", String::new()), ("configure_mode", "1".into()), ("source_type", "4".into()), ("upload_id", upload_id),
            ("length", secs.clone()), ("clips", json!([{ "length": secs, "source_type": "4" }]).to_string()),
            ("poster_frame_index", "0".into()), ("audio_muted", "false".into()), ("filter_type", "0".into()), ("video_result", String::new()),
        ];
        form.extend(extra.iter().map(|(k, v)| (k.as_str(), v.clone())));
        for i in 0..30 {
            let out = Self::unwrap_payload(self.api_post("media/configure_to_story/?video=1", &form).await?);
            let pk = Self::media_pk(&out);
            if !pk.is_empty() {
                return Ok(pk);
            }
            let processing = out.get("statusCode").and_then(Value::as_i64) == Some(202)
                || out.get("message").and_then(Value::as_str).is_some_and(|m| m.contains("ranscode") || m.contains("processing"));
            if !processing && i > 0 {
                return Err(err(format!("Instagram did not publish the story: {}", out.get("message").and_then(Value::as_str).unwrap_or(""))));
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        Err(err("Instagram is still processing the video; it may appear later"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songs_of_a_search_and_a_playlist() {
        // Shaped like PolarisNotesMusicSearchQuery's answer (6 Dec 2026).
        let search = json!({ "xfb_ig_audio_search": { "alacorn_session_id": "S1", "items": [
            { "metadata": { "formatted_clips_media_count": null, "allow_media_creation_with_music": true },
              "track": { "id": "544640338148314", "title": "Veridis Quo", "display_artist": "Daft Punk", "duration_in_ms": 345186,
                         "web_30s_preview_download_url": "https://cdn/p.mp4", "audio_cluster_id": "2006633852970439",
                         "audio_asset_id": "544640338148314", "highlight_start_times_in_ms": [54050, 71500], "is_explicit": false } },
            { "metadata": { "allow_media_creation_with_music": false }, "track": { "id": "1", "audio_asset_id": "1" } },
        ] } });
        let t = tracks_of(&search);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0]["id"], "544640338148314");
        assert_eq!(t[0]["cluster_id"], "2006633852970439");
        assert_eq!(t[0]["artist"], "Daft Punk");
        assert_eq!(t[0]["highlights"], json!([54050, 71500]));
        assert_eq!(t[0]["session"], "S1");
        // PolarisNotesMusicPlaylistQuery: edges of nodes.
        let list = json!({ "xfb_ig_audio_playlist_connection": { "alacorn_session_id": "S2", "items": { "edges": [
            { "node": { "metadata": { "formatted_clips_media_count": "19 reels", "allow_media_creation_with_music": true },
                        "track": { "id": "241403545271076", "title": "101", "display_artist": "D", "audio_asset_id": "241403545271076", "audio_cluster_id": "8" } } },
        ], "page_info": { "end_cursor": "148", "has_next_page": true } } } });
        let t = tracks_of(&list);
        assert_eq!(t[0]["uses"], "19 reels");
        assert_eq!(t[0]["session"], "S2");
        assert!(tracks_of(&json!({})).is_empty());
    }

    #[test]
    fn fields_of_a_story() {
        assert!(story_fields(&[], None, false).is_empty());
        let m = StoryMention::list(&json!([{ "user_id": "55336130850", "x": 0.5, "y": 0.8 }, { "user_id": "" }]));
        assert_eq!(m.len(), 1);
        let music = StoryMusic::from_json(&json!({ "id": "544640338148314", "cluster_id": "2006633852970439", "title": "Veridis Quo",
                                                   "artist": "Daft Punk", "start_ms": 54050, "session": "S1" })).unwrap();
        assert_eq!(music.clip_ms, CLIP_MS);
        let f = story_fields(&m, Some(&music), true);
        let get = |k: &str| f.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let mentions: Value = serde_json::from_str(&get("reel_mentions")).unwrap();
        assert_eq!(mentions[0]["user_id"], "55336130850");
        assert_eq!(mentions[0]["y"], 0.8);
        let sticker: Value = serde_json::from_str(&get("story_music_stickers")).unwrap();
        assert_eq!(sticker[0]["audio_asset_id"], "544640338148314");
        assert_eq!(sticker[0]["audio_asset_start_time_in_ms"], 54050);
        assert_eq!(sticker[0]["overlap_duration_in_ms"], CLIP_MS);
        let params: Value = serde_json::from_str(&get("music_params")).unwrap();
        assert_eq!(params["audio_cluster_id"], "2006633852970439");
        let taps: Value = serde_json::from_str(&get("tap_models")).unwrap();
        assert_eq!(taps.as_array().unwrap().len(), 2);
        assert_eq!(get("audience"), "besties");
        assert!(StoryMusic::from_json(&json!({ "title": "x" })).is_none());
        assert_eq!(sticker[0]["is_explicit"], false);
        // A song Instagram marks explicit keeps its mark on the sticker.
        let explicit = StoryMusic::from_json(&json!({ "id": "1", "explicit": true })).unwrap();
        let f = story_fields(&[], Some(&explicit), false);
        let sticker: Value = serde_json::from_str(&f.iter().find(|(k, _)| k == "story_music_stickers").unwrap().1).unwrap();
        assert_eq!(sticker[0]["is_explicit"], true);
    }
}
