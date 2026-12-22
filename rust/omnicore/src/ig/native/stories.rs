//! Stories, notes and publishing on the app's API, for an account logged in as the app (the
//! website's calls are refused to it): the story tray and the stories of accounts, telling an
//! account its story was seen, liking a story, the notes tray and the user's own note, the
//! music catalogue a story's song comes from, and publishing (photo and video stories, reels,
//! photo posts and carousels) and deleting. The answers are the private API's v1 objects,
//! which the website's converters already read (engine_ig.rs); where a shape differs it is
//! reshaped here, so the UI's JSON stays the same.
//!
//! Sources and confidence:
//! - Story tray: `POST feed/reels_tray/`, signed (aiograpi `get_reels_tray_feed`, MIT), answering
//!   `tray: [reel]` as the website's. High.
//! - Stories of accounts or of a highlight: `POST feed/reels_media/`, signed, `reel_ids` (the
//!   website sends `reel_ids`), answering `reels: {id: reel}` (aiograpi `highlight_info`, MIT). High.
//! - Seen: `POST /api/v2/media/seen/?reel=1&live_vod=0`, signed, `reels: {"{pk}_{owner}_{reel}":
//!   ["{taken_at}_{now}"]}` (aiograpi `media_seen`, MIT; APK 458 has `media/seen/?reel=%s&live_vod=0`).
//!   High.
//! - Story like: `POST story_interactions/send_story_like` / `unsend_story_like`, signed action
//!   data (aiograpi `story_like`, MIT; both names are in APK 458). High. The app's like does not
//!   mark the story seen by itself (aiograpi marks it first, which is not done here: ghost mode).
//! - Notes tray: the app's GraphQL `InboxTrayRequest` on `i.instagram.com/graphql/query`
//!   (aiograpi `get_notes`, MIT, with its client doc id; the name and `xdt_get_inbox_tray_items`
//!   are in APK 458, `notes/get_notes/` no longer is). Medium: a client doc id can move with app
//!   versions.
//! - Note create: GraphQL `CreateInboxTrayItemRequest` (aiograpi `create_note`, MIT). Medium.
//! - Note delete: `POST notes/delete_note/`, signed `{id, _uuid}` (aiograpi `delete_note`, MIT).
//!   Low: APK 458 deletes with GraphQL `DeleteInboxTrayItemRequest`, whose doc id no reference
//!   has; the REST call is the one the references still send.
//! - Music: search `POST music/search_v2/` (aiograpi `music_search_v2`, MIT; in APK 458); "For you"
//!   `music/notes_audio_browser/`, trends `music/trending/`, saved `music/playlist/bookmarked/`
//!   (aiograpi, MIT). Medium: no reference shows the answers' items, so songs are taken wherever
//!   a `track` sits in them ([app_tracks]).
//! - Upload: `i.instagram.com/rupload_igphoto|rupload_igvideo/{upload_id}_0_{10 digits}` with
//!   `X-Instagram-Rupload-Params` and the app's header set (aiograpi `photo_rupload` /
//!   `video_rupload`, MIT). High. The bytes' headers are media.rs's ([entity_headers]).
//! - Configure: `media/configure_to_story/` (`?video=1` for a video), `media/configure_to_clips/?video=1`,
//!   `media/configure/`, `media/configure_sidecar/`, signed (aiograpi, MIT; all in APK 458). High.
//! - Delete: `POST media/{pk}_{owner}/delete/`, signed (aiograpi `media_delete`, MIT). High.

use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::direct::id_str;
use super::media::{entity_headers, random_digits};
use super::{Device, HardwareProfile, Native, R, err, new_uuid};
use crate::inbox::now_ms;

/// The private API's second version, where the app sends its seen receipts.
const API_V2: &str = "https://i.instagram.com/api/v2/";
/// Where the app uploads a post's or a story's photo and video.
const UPLOAD_HOST: &str = "https://i.instagram.com";
/// The app's own GraphQL (not the website's /api/graphql).
const GRAPHQL: &str = "https://i.instagram.com/graphql/query";

/// What a camera of the app says it supports, sent with the story calls (aiograpi's
/// `SUPPORTED_CAPABILITIES`, MIT).
fn capabilities() -> Value {
    json!([
        { "value": "119.0,120.0,121.0,122.0,123.0,124.0,125.0,126.0,127.0,128.0,129.0,130.0,131.0,132.0,133.0,134.0,135.0,136.0,137.0,138.0,139.0,140.0,141.0,142.0", "name": "SUPPORTED_SDK_VERSIONS" },
        { "value": "14", "name": "FACE_TRACKER_VERSION" },
        { "value": "ETC2_COMPRESSION", "name": "COMPRESSION" },
        { "value": "gyroscope_enabled", "name": "gyroscope" },
    ])
}

/// One of the app's GraphQL operations: its name, the root field it answers in, its client
/// doc id.
#[derive(Debug, Clone, Copy)]
struct AppQuery {
    name: &'static str,
    root: &'static str,
    doc_id: &'static str,
}

/// The notes tray (aiograpi `get_notes`, MIT).
const NOTES_TRAY: AppQuery = AppQuery { name: "InboxTrayRequest", root: "xdt_get_inbox_tray_items", doc_id: "26838444193647008103482058049" };
/// A new note (aiograpi `create_note`, MIT).
const NOTE_CREATE: AppQuery = AppQuery { name: "CreateInboxTrayItemRequest", root: "xdt_create_inbox_tray_item", doc_id: "3510400299951610199199089856" };

/// What an uploaded photo is for (its `media_type` and whether it is one of a carousel's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PhotoUse {
    /// A story's or a post's picture.
    Single,
    /// One photo of a carousel.
    Sidecar,
    /// A video's cover, under the video's upload id.
    Cover,
}

/// What an uploaded video is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VideoUse {
    Story,
    Reel,
}

impl Native {
    /// The account's own pk.
    fn own_id(&self) -> String {
        self.saved_session().map(|s| s.user_id).unwrap_or_default()
    }

    // ---- Stories ----

    /// The story tray: `tray: [reel]`, as the website's `feed/reels_tray/`.
    pub(crate) async fn reels_tray(&self) -> R<Value> {
        self.authed_post_signed("feed/reels_tray/", &tray_body(&self.device, &new_uuid(), &new_uuid())).await
    }

    /// The stories of accounts (their pk) or of highlights (`highlight:{id}`): `reels: {id: reel}`.
    /// Reading them does not tell their owners.
    pub(crate) async fn reels_media(&self, ids: &[String]) -> R<Value> {
        for id in ids {
            reel_id_ok(id)?;
        }
        self.authed_post_signed("feed/reels_media/", &reels_media_body(&self.device, &self.own_id(), ids)).await
    }

    /// Tells `owner` its story `pk` (of the reel `reel_id`, taken at `taken_at`, in seconds) was
    /// seen.
    pub(crate) async fn story_seen(&self, reel_id: &str, pk: &str, owner: &str, taken_at: i64) -> R<()> {
        let body = seen_body(&self.device, reel_id, pk, owner, taken_at, now_ms() / 1000)?;
        let rb = self
            .http
            .post(format!("{API_V2}media/seen/"))
            .query(&[("reel", "1"), ("live_vod", "0")])
            .form(&[("signed_body", format!("SIGNATURE.{body}"))]);
        self.authed_send("media/seen/", rb).await.map(|_| ())
    }

    /// Likes a story (`like`), or takes the like back. `media_id`: `{pk}_{owner}`, or the pk
    /// alone (its owner is then asked for).
    pub(crate) async fn story_like(&self, media_id: &str, like: bool) -> R<()> {
        let id = self.story_full_id(media_id).await?;
        let path = if like { "story_interactions/send_story_like" } else { "story_interactions/unsend_story_like" };
        self.authed_post_signed(path, &story_like_body(&self.device, &self.own_id(), &id, &new_uuid(), &new_uuid())).await.map(|_| ())
    }

    /// `{pk}_{owner}` of a media given as that or as its pk alone (`media/{pk}/info/`).
    async fn story_full_id(&self, media_id: &str) -> R<String> {
        let (pk, owner) = split_media_id(media_id)?;
        if let Some(owner) = owner {
            return Ok(format!("{pk}_{owner}"));
        }
        let v = self.authed_get(&format!("media/{pk}/info/"), &[]).await?;
        v.pointer("/items/0/id")
            .and_then(id_str)
            .filter(|id| split_media_id(id).is_ok_and(|(p, o)| p == pk && o.is_some()))
            .ok_or_else(|| err("Instagram: this story is gone"))
    }

    // ---- Notes ----

    /// One of the app's GraphQL operations; returns its root field's object.
    async fn app_graphql(&self, q: AppQuery, variables: &Value, locale: &str, pando: bool) -> R<Value> {
        let mut rb = self
            .http
            .post(GRAPHQL)
            .header("X-FB-Friendly-Name", q.name)
            .header("X-Root-Field-Name", q.root)
            .header("X-Client-Doc-Id", q.doc_id)
            .header("Priority", "u=3, i")
            .form(&graphql_form(q, variables, locale));
        if pando {
            rb = rb.header("X-GraphQL-Client-Library", "pando");
        }
        let v = self.authed_send(q.name, rb).await?;
        graphql_root(&v, q)
    }

    /// The notes tray in the website's shape (`{response: {inbox_tray_items}}`), so the engine
    /// reads it as before.
    pub(crate) async fn notes_tray(&self) -> R<Value> {
        let vars = json!({
            "should_fetch_friend_map_user": true,
            "should_fetch_friend_map_entrypoint": false,
            "should_fetch_comment_info": false,
            "request": { "include_quicksnap_pog": false, "include_friend_map_pog": false, "inbox_tray_item_ids_on_client": [] },
            "is_saved_media_on_map_enabled": false,
            "is_location_likes_v2_enabled": true,
        });
        let root = self.app_graphql(NOTES_TRAY, &vars, "user", false).await?;
        notes_tray_of(&root).ok_or_else(|| err("Instagram didn't send the notes"))
    }

    /// Posts the user's note (to the people they follow back who follow them).
    pub(crate) async fn create_note(&self, text: &str) -> R<()> {
        let vars = json!({
            "should_fetch_content_note_stack_video_info": false,
            "request": {
                "inbox_tray_item_type": "note",
                "audience": 0,
                "additional_params": { "note_create_params": { "text": text, "note_style": 0 } },
            },
        });
        let root = self.app_graphql(NOTE_CREATE, &vars, &self.locale, true).await?;
        if note_created(&root) { Ok(()) } else { Err(err("Instagram did not post the note")) }
    }

    /// Deletes the user's note.
    pub(crate) async fn delete_note(&self, note_id: &str) -> R<()> {
        let id = super::direct::numeric_id(note_id)?;
        self.authed_post_signed("notes/delete_note/", &json!({ "id": id, "_uuid": self.device.device_id })).await.map(|_| ())
    }

    // ---- Music ----

    /// Songs of the catalogue matching `query`, in the story picker's form (ig/story.rs
    /// `track_of`). `browse`: the picker's browse session.
    pub(crate) async fn music_search(&self, query: &str, browse: &str) -> R<Vec<Value>> {
        let form = [
            ("from_typeahead", "false".to_string()),
            ("search_session_id", new_uuid()),
            ("product", "music_in_feed".to_string()),
            ("q", query.to_string()),
            ("_uuid", self.device.device_id.clone()),
            ("browse_session_id", browse.to_string()),
        ];
        Ok(app_tracks(&self.authed_post_form("music/search_v2/", &form).await?))
    }

    /// The songs of one of the picker's lists (ig/story.rs `PLAYLIST_*`). A list the app's API
    /// has no call known for is refused.
    pub(crate) async fn music_list(&self, playlist: &str, browse: &str) -> R<Vec<Value>> {
        let (path, form) = music_list_request(playlist, &self.device.device_id, browse).ok_or_else(|| err("This list of songs isn't available with this login yet"))?;
        Ok(app_tracks(&self.authed_post_form(path, &form).await?))
    }

    // ---- Publishing ----

    /// Uploads a JPEG under `upload_id`.
    pub(crate) async fn upload_photo(&self, upload_id: &str, jpeg: Vec<u8>, use_: PhotoUse) -> R<()> {
        let name = upload_name(upload_id);
        self.rupload_ig("rupload_igphoto", &name, "image/jpeg", photo_params(upload_id, use_), "X_FB_PHOTO_WATERFALL_ID", jpeg).await
    }

    /// Uploads an MP4 under `upload_id` (its cover goes after it, [PhotoUse::Cover]).
    pub(crate) async fn upload_video(&self, upload_id: &str, mp4: Vec<u8>, (w, h, duration_ms): (u32, u32, u64), use_: VideoUse) -> R<()> {
        let name = upload_name(upload_id);
        let params = video_params(upload_id, w, h, duration_ms, use_, &self.own_id());
        self.rupload_ig("rupload_igvideo", &name, "video/mp4", params, "X_FB_VIDEO_WATERFALL_ID", mp4).await
    }

    /// One upload to `i.instagram.com/{kind}/{name}`, with the app's headers.
    async fn rupload_ig(&self, kind: &str, name: &str, entity_type: &str, params: Value, waterfall: &'static str, data: Vec<u8>) -> R<()> {
        let mut rb = self
            .http
            .post(format!("{UPLOAD_HOST}/{kind}/{name}"))
            .header("X-Instagram-Rupload-Params", params.to_string())
            .header(waterfall, new_uuid());
        for (k, v) in entity_headers(name, entity_type, data.len(), 0) {
            rb = rb.header(k, v);
        }
        self.authed_send(kind, rb.body(data).timeout(Duration::from_secs(300))).await.map(|_| ())
    }

    /// Publishes a photo (JPEG) as a story, with more of the app's fields (mentions, music,
    /// close friends: ig/story.rs `story_fields`); returns its pk and media.
    pub(crate) async fn post_story_photo(&self, jpeg: Vec<u8>, w: u32, h: u32, extra: &[(String, String)]) -> R<(String, Value)> {
        let upload_id = now_ms().to_string();
        self.upload_photo(&upload_id, jpeg, PhotoUse::Single).await?;
        let body = with_extra(story_photo_body(&self.device, &self.hardware, &self.own_id(), &upload_id, (w, h), now_ms() / 1000), extra);
        let out = self.authed_post_signed("media/configure_to_story/", &body).await?;
        let pk = configured_pk(&out).ok_or_else(|| err(format!("Instagram did not publish the story: {}", answer_message(&out))))?;
        Ok((pk, out.get("media").cloned().unwrap_or(Value::Null)))
    }

    /// Publishes a video (MP4, its cover a JPEG) as a story; returns its pk.
    pub(crate) async fn post_story_video(&self, mp4: Vec<u8>, cover: Vec<u8>, (w, h, duration_ms): (u32, u32, u64), extra: &[(String, String)]) -> R<String> {
        let upload_id = now_ms().to_string();
        self.upload_video(&upload_id, mp4, (w, h, duration_ms), VideoUse::Story).await?;
        self.upload_photo(&upload_id, cover, PhotoUse::Cover).await?;
        let body = with_extra(story_video_body(&self.device, &self.hardware, &self.own_id(), &upload_id, (w, h, duration_ms), now_ms() / 1000), extra);
        self.configure_video("media/configure_to_story/?video=1", &body).await
    }

    /// Publishes a video as a reel (shown in the feed too); returns its pk.
    pub(crate) async fn post_reel(&self, mp4: Vec<u8>, cover: Vec<u8>, (w, h, duration_ms): (u32, u32, u64), caption: &str) -> R<String> {
        let upload_id = now_ms().to_string();
        self.upload_video(&upload_id, mp4, (w, h, duration_ms), VideoUse::Reel).await?;
        self.upload_photo(&upload_id, cover, PhotoUse::Cover).await?;
        let body = reel_body(&self.device, &self.hardware, &upload_id, (w, h, duration_ms), caption);
        self.configure_video("media/configure_to_clips/?video=1", &body).await
    }

    /// A video's configure: asked again while Instagram still processes the video (it answers
    /// 202 "Transcode not finished yet."), until the media exists.
    async fn configure_video(&self, path: &str, body: &Value) -> R<String> {
        for _ in 0..30 {
            match self.authed_post_signed(path, body).await {
                Ok(out) => {
                    if let Some(pk) = configured_pk(&out) {
                        return Ok(pk);
                    }
                    if !still_processing(&answer_message(&out)) {
                        return Err(err(format!("Instagram did not publish the video: {}", answer_message(&out))));
                    }
                }
                Err(e) if still_processing(&e.to_string()) => {}
                Err(e) => return Err(e),
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        Err(err("Instagram is still processing the video; it may appear later"))
    }

    /// Publishes a photo (JPEG) as a post with its caption; returns its pk.
    pub(crate) async fn post_photo(&self, jpeg: Vec<u8>, w: u32, h: u32, caption: &str) -> R<String> {
        let upload_id = now_ms().to_string();
        self.upload_photo(&upload_id, jpeg, PhotoUse::Single).await?;
        let out = self.authed_post_signed("media/configure/", &photo_body(&self.device, &self.hardware, &upload_id, (w, h), caption)).await?;
        configured_pk(&out).ok_or_else(|| err(format!("Instagram did not publish the post: {}", answer_message(&out))))
    }

    /// Publishes photos (JPEG, each with its size) as one carousel post, in this order; returns
    /// its pk.
    pub(crate) async fn post_carousel(&self, photos: Vec<(Vec<u8>, u32, u32)>, caption: &str) -> R<String> {
        let base = now_ms();
        let mut children = vec![];
        for (i, (jpeg, w, h)) in photos.into_iter().enumerate() {
            let upload_id = (base + i as i64).to_string();
            self.upload_photo(&upload_id, jpeg, PhotoUse::Sidecar).await?;
            children.push((upload_id, w, h));
        }
        let sidecar_id = now_ms().to_string();
        let out = self.authed_post_signed("media/configure_sidecar/", &sidecar_body(&self.device, &self.hardware, &sidecar_id, &children, caption)).await?;
        configured_pk(&out).ok_or_else(|| err(format!("Instagram did not publish the carousel: {}", answer_message(&out))))
    }

}

// ---- Request bodies ----

/// The fields the app's actions start with (aiograpi `with_action_data`).
fn device_fields(device: &Device) -> Map<String, Value> {
    let mut m = Map::new();
    m.insert("_uuid".into(), json!(device.device_id));
    m.insert("device_id".into(), json!(device.android_id));
    m
}

/// The phone the app says it runs on, as its configure calls carry it.
fn device_json(hw: &HardwareProfile) -> Value {
    json!({ "manufacturer": hw.manufacturer, "model": hw.model, "android_version": hw.android_sdk, "android_release": hw.android_release })
}

/// `feed/reels_tray/`'s signed body, as the app reads its tray on opening.
fn tray_body(device: &Device, tray_session: &str, request_id: &str) -> Value {
    json!({
        "supported_capabilities_new": capabilities(),
        "reason": "cold_start",
        "timezone_offset": "0",
        "tray_session_id": tray_session,
        "request_id": request_id,
        "page_size": 50,
        "_uuid": device.device_id,
        "reel_tray_impressions": {},
    })
}

/// `feed/reels_media/`'s signed body: the reels asked for are `reel_ids`.
fn reels_media_body(device: &Device, me: &str, ids: &[String]) -> Value {
    json!({
        // `reel_ids`, as the app names them (seen in mautrix-meta, AGPL, facts only): with
        // `user_ids` Instagram answers an empty `reels` for a followed account's stories.
        "exclude_media_ids": "[]",
        "supported_capabilities_new": capabilities().to_string(),
        "reason": "on_tap",
        "source": "reel_direct",
        "_uid": me,
        "_uuid": device.device_id,
        "reel_ids": ids,
    })
}

/// The seen receipt's signed body for one story: when it was taken and when it was watched (now).
fn seen_body(device: &Device, reel_id: &str, pk: &str, owner: &str, taken_at: i64, now_s: i64) -> R<Value> {
    reel_id_ok(reel_id)?;
    let (pk, owner) = (super::direct::numeric_id(pk)?, super::direct::numeric_id(owner)?);
    let seen = format!("{}_{}", taken_at.max(0), now_s.max(taken_at));
    let mut reels = Map::new();
    reels.insert(format!("{pk}_{owner}_{reel_id}"), json!([seen]));
    let mut m = device_fields(device);
    m.extend(
        json!({
            "container_module": "feed_timeline",
            "live_vods_skipped": {}, "nuxes_skipped": {}, "nuxes": {}, "live_vods": {}, "reel_media_skipped": {},
            "reels": reels,
        })
        .as_object()
        .cloned()
        .unwrap_or_default(),
    );
    Ok(Value::Object(m))
}

/// A story like's signed body.
fn story_like_body(device: &Device, me: &str, media_id: &str, tray_session: &str, viewer_session: &str) -> Value {
    let mut m = device_fields(device);
    m.insert("radio_type".into(), json!("wifi-none"));
    m.extend(
        json!({
            "media_id": media_id, "_uid": me, "source_of_like": "button",
            "tray_session_id": tray_session, "viewer_session_id": viewer_session, "container_module": "reel_feed_timeline",
        })
        .as_object()
        .cloned()
        .unwrap_or_default(),
    );
    Value::Object(m)
}

/// The form of one of the app's GraphQL operations.
fn graphql_form(q: AppQuery, variables: &Value, locale: &str) -> Vec<(&'static str, String)> {
    vec![
        ("method", "post".into()),
        ("pretty", "false".into()),
        ("format", "json".into()),
        ("server_timestamps", "true".into()),
        ("locale", locale.into()),
        ("fb_api_req_friendly_name", q.name.into()),
        ("client_doc_id", q.doc_id.into()),
        ("enable_canonical_naming", "true".into()),
        ("enable_canonical_variable_overrides", "true".into()),
        ("enable_canonical_naming_ambiguous_type_prefixing", "true".into()),
        ("variables", variables.to_string()),
    ]
}

/// Where the picker's lists are on the app's API: (path, form). None for a list it has no call
/// known for.
fn music_list_request(playlist: &str, uuid: &str, browse: &str) -> Option<(&'static str, Vec<(&'static str, String)>)> {
    use crate::ig::story::{PLAYLIST_FOR_YOU, PLAYLIST_SAVED, PLAYLIST_TRENDING};
    let uuid = ("_uuid", uuid.to_string());
    Some(match playlist {
        PLAYLIST_FOR_YOU => ("music/notes_audio_browser/", vec![("product", "music_notes".into()), uuid, ("browse_session_id", browse.into())]),
        PLAYLIST_TRENDING => ("music/trending/", vec![("product", "feed_post".into()), uuid]),
        PLAYLIST_SAVED => ("music/playlist/bookmarked/", vec![uuid]),
        _ => return None,
    })
}

/// `{upload_id}_0_{10 digits}`, as the app names an upload.
fn upload_name(upload_id: &str) -> String {
    format!("{upload_id}_0_{}", random_digits(10))
}

const RETRY_CONTEXT: &str = r#"{"num_step_auto_retry":0,"num_reupload":0,"num_step_manual_retry":0}"#;

/// A photo upload's `X-Instagram-Rupload-Params`.
fn photo_params(upload_id: &str, use_: PhotoUse) -> Value {
    let mut p = json!({
        "retry_context": RETRY_CONTEXT,
        "media_type": if use_ == PhotoUse::Cover { "2" } else { "1" },
        "xsharing_user_ids": "[]",
        "upload_id": upload_id,
        "image_compression": json!({ "lib_name": "moz", "lib_version": "3.1.m", "quality": "80" }).to_string(),
    });
    if use_ == PhotoUse::Sidecar {
        p["is_sidecar"] = json!("1");
    }
    p
}

/// A video upload's `X-Instagram-Rupload-Params`: a story's says its cover is made from it, a
/// reel's that it is one.
fn video_params(upload_id: &str, w: u32, h: u32, duration_ms: u64, use_: VideoUse, me: &str) -> Value {
    let mut p = json!({
        "retry_context": RETRY_CONTEXT,
        "media_type": "2",
        "xsharing_user_ids": json!([me]).to_string(),
        "upload_id": upload_id,
        "upload_media_duration_ms": duration_ms.to_string(),
        "upload_media_width": w.to_string(),
        "upload_media_height": h.to_string(),
    });
    match use_ {
        VideoUse::Story => {
            p["extract_cover_frame"] = json!("1");
            p["content_tags"] = json!("has-overlay");
            p["for_album"] = json!("1");
        }
        VideoUse::Reel => {
            p["is_clips_video"] = json!("1");
            p["xsharing_user_ids"] = json!("[]");
            p["content_tags"] = json!("use_default_cover");
        }
    }
    p
}

/// How a picture of `w`×`h` is placed, unchanged.
fn transformation(w: u32, h: u32) -> String {
    json!({ "width": w.to_string(), "height": h.to_string(), "x_transform": "0", "y_transform": "0", "zoom": "1.0", "rotation": "0.0", "background_coverage": "0.0" }).to_string()
}

/// `media/configure_to_story/`'s signed body for a photo (aiograpi `photo_configure_to_story`, MIT).
fn story_photo_body(device: &Device, hw: &HardwareProfile, me: &str, upload_id: &str, (w, h): (u32, u32), now_s: i64) -> Value {
    let mut m = device_fields(device);
    m.extend(
        json!({
            "supported_capabilities_new": capabilities().to_string(), "has_original_sound": "1", "camera_session_id": new_uuid(),
            "scene_capture_type": "", "timezone_offset": "0", "client_shared_at": (now_s - 5).to_string(), "story_sticker_ids": "",
            "media_folder": "Camera", "configure_mode": "1", "source_type": "4", "creation_surface": "camera", "capture_type": "normal",
            "upload_id": upload_id, "client_timestamp": now_s.to_string(), "device": device_json(hw), "_uid": me,
            "composition_id": new_uuid(), "app_attribution_android_namespace": "", "media_transformation_info": transformation(w, h),
            "original_media_type": "photo", "camera_entry_point": "25", "caption": "",
            "edits": { "crop_original_size": [w as f64, h as f64], "crop_center": [0.0, -0.0], "crop_zoom": 1.0, "filter_type": 0, "filter_strength": 1.0 },
            "extra": { "source_width": w, "source_height": h },
        })
        .as_object()
        .cloned()
        .unwrap_or_default(),
    );
    Value::Object(m)
}

/// `media/configure_to_story/?video=1`'s signed body (aiograpi `video_configure_to_story`, MIT).
fn story_video_body(device: &Device, hw: &HardwareProfile, me: &str, upload_id: &str, (w, h, duration_ms): (u32, u32, u64), now_s: i64) -> Value {
    let secs = duration_ms as f64 / 1000.0;
    let mut m = device_fields(device);
    m.extend(
        json!({
            "_uid": me, "supported_capabilities_new": capabilities().to_string(), "has_original_sound": "1", "filter_type": "0",
            "camera_session_id": new_uuid(), "camera_entry_point": "35", "composition_id": new_uuid(), "timezone_offset": "0",
            "client_timestamp": now_s.to_string(), "client_shared_at": (now_s - 7).to_string(), "configure_mode": "1", "source_type": "3",
            "video_result": "", "creation_surface": "camera", "capture_type": "normal", "upload_id": upload_id, "original_media_type": "video",
            "camera_position": "back", "device": device_json(hw), "length": secs,
            "clips": [{ "length": secs, "source_type": "3", "camera_position": "back" }],
            "media_transformation_info": transformation(w, h), "extra": { "source_width": w, "source_height": h },
            "audio_muted": false, "poster_frame_index": 0, "caption": "",
        })
        .as_object()
        .cloned()
        .unwrap_or_default(),
    );
    Value::Object(m)
}

/// `media/configure_to_clips/?video=1`'s signed body (aiograpi `clip_configure`, MIT).
fn reel_body(device: &Device, hw: &HardwareProfile, upload_id: &str, (w, h, duration_ms): (u32, u32, u64), caption: &str) -> Value {
    let secs = duration_ms as f64 / 1000.0;
    let mut m = device_fields(device);
    m.extend(
        json!({
            "filter_type": "0", "timezone_offset": "0", "source_type": "4", "caption": caption, "usertags": json!({ "in": [] }).to_string(),
            "clips_share_preview_to_feed": "1", "upload_id": upload_id, "device": device_json(hw), "length": secs,
            "clips_segments_metadata": { "num_segments": 1, "clips_segments": [{
                "index": 0, "face_effect_id": null, "speed": 100, "source_type": 4, "duration_ms": duration_ms, "audio_type": "original",
                "from_draft": 0, "camera_position": -1, "media_folder": null, "media_type": "video", "original_media_type": 2,
                "original_segment_hash": null, "is_remix": false, "has_reusable_template_asset": false,
            }] },
            "clips_audio_metadata": { "original": { "volume_level": 1.0 } }, "additional_audio_info": { "has_voiceover_attribution": 0 },
            "edits": { "filter_type": 0, "filter_strength": 1.0 }, "capture_type": "clips_v2", "clips_creation_entry_point": "clips",
            "camera_entry_point": "71", "audience": "default", "include_e2ee_mentioned_user_list": "1", "hide_from_profile_grid": "false",
            "original_width": w, "original_height": h, "extra": { "source_width": w, "source_height": h }, "audio_muted": false, "poster_frame_index": 0,
        })
        .as_object()
        .cloned()
        .unwrap_or_default(),
    );
    Value::Object(m)
}

/// `media/configure/`'s signed body for a photo post (aiograpi `photo_configure`, MIT).
fn photo_body(device: &Device, hw: &HardwareProfile, upload_id: &str, (w, h): (u32, u32), caption: &str) -> Value {
    let mut m = device_fields(device);
    m.extend(
        json!({
            "timezone_offset": "0", "camera_model": hw.model, "camera_make": hw.manufacturer, "scene_type": "?", "scene_capture_type": "standard",
            "multi_sharing": "1", "media_folder": "Camera", "source_type": "4", "caption": caption, "upload_id": upload_id,
            "device": device_json(hw), "usertags": json!({ "in": [] }).to_string(),
            "edits": { "crop_original_size": [w as f64, h as f64], "crop_center": [0.0, 0.0], "crop_zoom": 1.0 },
            "extra": { "source_width": w, "source_height": h },
        })
        .as_object()
        .cloned()
        .unwrap_or_default(),
    );
    Value::Object(m)
}

/// `media/configure_sidecar/`'s signed body: the carousel's photos by upload id, in order
/// (aiograpi `album_configure`, MIT).
fn sidecar_body(device: &Device, hw: &HardwareProfile, sidecar_id: &str, children: &[(String, u32, u32)], caption: &str) -> Value {
    let dev = device_json(hw);
    let kids: Vec<Value> = children
        .iter()
        .map(|(id, w, h)| {
            json!({
                "upload_id": id, "source_type": "4", "timezone_offset": "0", "device": dev.to_string(), "scene_capture_type": "",
                "edits": json!({ "crop_original_size": [w, h], "crop_center": [0.0, -0.0], "crop_zoom": 1.0 }).to_string(),
                "extra": json!({ "source_width": w, "source_height": h }).to_string(),
            })
        })
        .collect();
    let mut m = device_fields(device);
    m.extend(
        json!({
            "timezone_offset": "0", "source_type": "4", "caption": caption, "client_sidecar_id": sidecar_id, "upload_id": sidecar_id,
            "suggested_venue_position": -1, "device": dev, "is_suggested_venue": false, "children_metadata": kids,
        })
        .as_object()
        .cloned()
        .unwrap_or_default(),
    );
    Value::Object(m)
}

/// A configure body with the caller's fields added (they win over the defaults, as the
/// website's form did).
fn with_extra(mut body: Value, extra: &[(String, String)]) -> Value {
    if let Some(o) = body.as_object_mut() {
        for (k, v) in extra {
            o.insert(k.clone(), json!(v));
        }
    }
    body
}

// ---- Ids ----

/// A reel id: an account's pk or `highlight:{id}`, digits only, so it cannot reshape a key.
fn reel_id_ok(id: &str) -> R<()> {
    let digits = id.strip_prefix("highlight:").unwrap_or(id);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        Ok(())
    } else {
        Err(err(format!("Instagram: not a valid reel id: {id:?}")))
    }
}

/// A media id as `{pk}_{owner}` or `{pk}`: (pk, owner), digits only.
fn split_media_id(id: &str) -> R<(&str, Option<&str>)> {
    let bad = || err(format!("Instagram: not a valid media id: {id:?}"));
    let (pk, owner) = match id.split_once('_') {
        Some((pk, owner)) => (pk, Some(owner)),
        None => (id, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(pk) || owner.is_some_and(|o| !digits(o)) {
        return Err(bad());
    }
    Ok((pk, owner))
}

// ---- Answers ----

/// A string or number field as text.
fn text(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// The message of an answer that isn't what was asked for.
fn answer_message(v: &Value) -> String {
    let m = v.get("error_title").or_else(|| v.get("message")).and_then(Value::as_str).unwrap_or("");
    if m.is_empty() { v.to_string().chars().take(300).collect() } else { m.to_string() }
}

/// Whether an answer or an error says the video is still being processed.
fn still_processing(msg: &str) -> bool {
    let m = msg.to_ascii_lowercase();
    m.contains("transcode") || m.contains("processing") || m.contains("http 202")
}

/// The new media's pk out of a configure's answer (`media.pk`, or `media.id` without its owner).
fn configured_pk(out: &Value) -> Option<String> {
    // The first of the two that is one: a null pk doesn't hide a good id.
    ["/media/pk", "/media/id"].iter().find_map(|k| {
        let id = out.pointer(k).and_then(id_str)?;
        let pk = id.split('_').next().unwrap_or("").to_string();
        (!pk.is_empty() && pk != "null").then_some(pk)
    })
}

/// The root field of one of the app's GraphQL answers; its errors are an error.
fn graphql_root(v: &Value, q: AppQuery) -> R<Value> {
    if let Some(e) = v.get("errors").and_then(Value::as_array).and_then(|e| e.first()) {
        let msg = e.get("message").or_else(|| e.get("summary")).and_then(Value::as_str).unwrap_or("error");
        return Err(err(format!("Instagram {}: {msg}", q.name)));
    }
    let data = v.get("data").filter(|d| d.is_object()).ok_or_else(|| err(format!("Instagram {}: no data", q.name)))?;
    // The root is named as asked; else the one object the data holds.
    data.get(q.root)
        .or_else(|| data.as_object().and_then(|o| o.values().find(|x| x.is_object())))
        .filter(|r| r.is_object())
        .cloned()
        .ok_or_else(|| err(format!("Instagram {}: no data", q.name)))
}

/// The value of `key` in `o`, or of a key ending with it (the app's canonical naming may
/// prefix a field, as `1lcreated_at`).
fn canonical(o: &Map<String, Value>, key: &str) -> Option<Value> {
    o.get(key).or_else(|| o.iter().find(|(k, _)| k.ends_with(key)).map(|(_, v)| v)).cloned()
}

/// The app's notes tray (`xdt_get_inbox_tray_items`) in the website's shape:
/// `{response: {inbox_tray_items: [{inbox_tray_item_id, inbox_tray_item_type, note_dict:
/// {author_id, text, created_at, note_response_info}, pog_info: {pog_users: [{id, …}]}}]}}`.
/// None when the answer has no tray (a failed read, not "no notes").
pub(crate) fn notes_tray_of(root: &Value) -> Option<Value> {
    let items = root.get("inbox_tray_items")?.as_array()?;
    let items: Vec<Value> = items
        .iter()
        .map(|it| {
            let Some(o) = it.as_object() else { return it.clone() };
            let mut o = o.clone();
            if let Some(Value::Object(n)) = o.get_mut("note_dict") {
                for k in ["created_at", "expires_at", "text", "author_id"] {
                    if let Some(v) = canonical(n, k).filter(|_| !n.contains_key(k)) {
                        n.insert(k.into(), v);
                    }
                }
                if text(&Value::Object(n.clone()), "author_id").is_empty() {
                    if let Some(a) = n.get("author").and_then(|a| a.get("pk").or_else(|| a.get("id"))).and_then(id_str) {
                        n.insert("author_id".into(), json!(a));
                    }
                }
            }
            if text(&Value::Object(o.clone()), "inbox_tray_item_id").is_empty() {
                let id = o.get("id").and_then(id_str).or_else(|| o.get("note_dict").and_then(|n| n.get("note_id").or_else(|| n.get("id"))).and_then(id_str));
                if let Some(id) = id {
                    o.insert("inbox_tray_item_id".into(), json!(id));
                }
            }
            if let Some(Value::Array(users)) = o.get_mut("pog_info").and_then(|p| p.get_mut("pog_users")) {
                for u in users.iter_mut().filter_map(Value::as_object_mut) {
                    if !u.contains_key("id") {
                        if let Some(pk) = u.get("pk").and_then(id_str) {
                            u.insert("id".into(), json!(pk));
                        }
                    }
                }
            }
            Value::Object(o)
        })
        .collect();
    Some(json!({ "response": { "inbox_tray_items": items } }))
}

/// Whether a note's creation answered it was made.
fn note_created(root: &Value) -> bool {
    root.get("success").and_then(Value::as_bool) == Some(true) || root.pointer("/inbox_tray_item/note_dict").is_some_and(Value::is_object)
}

/// The songs of a music answer of the app, in the story picker's form (ig/story.rs
/// `track_of`). Every object holding a `track` is one (with its `metadata`), wherever it sits
/// (a list, a playlist's sections); the 30 s preview the website gives is the app's full
/// download there.
pub(crate) fn app_tracks(v: &Value) -> Vec<Value> {
    fn walk(v: &Value, depth: usize, out: &mut Vec<Value>) {
        if depth > 8 {
            return;
        }
        match v {
            Value::Object(o) => {
                if let Some(t) = o.get("track").filter(|t| t.is_object()) {
                    out.push(json!({ "track": t, "metadata": o.get("metadata").cloned().unwrap_or(Value::Null) }));
                    return;
                }
                for x in o.values() {
                    walk(x, depth + 1, out);
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, depth + 1, out)),
            _ => {}
        }
    }
    let session = text(v, "alacorn_session_id");
    let mut found = vec![];
    walk(v, 0, &mut found);
    let mut seen = HashSet::new();
    found
        .into_iter()
        .filter_map(|mut item| {
            if let Some(t) = item.get_mut("track").and_then(Value::as_object_mut) {
                if t.get("web_30s_preview_download_url").and_then(Value::as_str).is_none_or(str::is_empty) {
                    let full = ["progressive_download_url", "fast_start_progressive_download_url"].iter().find_map(|k| t.get(*k).and_then(Value::as_str).filter(|u| !u.is_empty()).map(String::from));
                    if let Some(url) = full {
                        t.insert("web_30s_preview_download_url".into(), json!(url));
                    }
                }
            }
            crate::ig::story::track_of(&item, &session)
        })
        .filter(|t| seen.insert(text(t, "id")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::Inbox;

    fn device() -> Device {
        Device::generate()
    }

    fn signed(v: &Value) -> Value {
        // What `authed_post_signed` sends parses back to the body.
        serde_json::from_str(&v.to_string()).unwrap()
    }

    #[test]
    fn a_null_pk_does_not_hide_the_medias_id() {
        assert_eq!(configured_pk(&json!({ "media": { "pk": null, "id": "123_456" } })).as_deref(), Some("123"));
        assert_eq!(configured_pk(&json!({ "media": { "pk": "7", "id": "123_456" } })).as_deref(), Some("7"));
        assert_eq!(configured_pk(&json!({ "status": "ok" })), None);
    }

    #[test]
    fn tray_and_reels_bodies() {
        let d = device();
        let t = tray_body(&d, "T", "R");
        assert_eq!((t["reason"].as_str(), t["tray_session_id"].as_str(), t["request_id"].as_str()), (Some("cold_start"), Some("T"), Some("R")));
        assert_eq!(t["_uuid"], json!(d.device_id));
        assert_eq!(t["supported_capabilities_new"][0]["name"], "SUPPORTED_SDK_VERSIONS");
        assert_eq!(t["reel_tray_impressions"], json!({}));

        let r = signed(&reels_media_body(&d, "1111", &["2222".into(), "highlight:3333".into()]));
        assert_eq!(r["reel_ids"], json!(["2222", "highlight:3333"]));
        assert_eq!(r["_uid"], "1111");
        assert!(r["supported_capabilities_new"].as_str().unwrap().contains("FACE_TRACKER_VERSION"));
        assert!(r.get("user_ids").is_none(), "the app names them reel_ids");
    }

    #[test]
    fn reel_and_media_ids_are_checked() {
        assert!(reel_id_ok("2222").is_ok());
        assert!(reel_id_ok("highlight:17900000000000001").is_ok());
        for bad in ["", "highlight:", "12a", "1/../x", "highlight:1_2", "@me"] {
            assert!(reel_id_ok(bad).is_err(), "{bad}");
        }
        assert_eq!(split_media_id("35_2222").unwrap(), ("35", Some("2222")));
        assert_eq!(split_media_id("35").unwrap(), ("35", None));
        for bad in ["", "_2", "35_", "35_x", "3/5", "35_2_1"] {
            assert!(split_media_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn seen_receipt_names_the_story_and_its_reel() {
        let d = device();
        let b = seen_body(&d, "2222", "3500000000000000001", "2222", 1_700_000_000, 1_700_000_100).unwrap();
        assert_eq!(b["reels"], json!({ "3500000000000000001_2222_2222": ["1700000000_1700000100"] }));
        assert_eq!(b["container_module"], "feed_timeline");
        assert_eq!((b["_uuid"].as_str(), b["device_id"].as_str()), (Some(d.device_id.as_str()), Some(d.android_id.as_str())));
        for k in ["live_vods_skipped", "nuxes_skipped", "nuxes", "live_vods", "reel_media_skipped"] {
            assert_eq!(b[k], json!({}), "{k}");
        }
        // A clock behind the story's time never sends an end before its start.
        let b = seen_body(&d, "2222", "35", "2222", 1_700_000_000, 1_600_000_000).unwrap();
        assert_eq!(b["reels"]["35_2222_2222"], json!(["1700000000_1700000000"]));
        assert!(seen_body(&d, "2222", "35_2222", "2222", 1, 2).is_err(), "the pk alone");
        assert!(seen_body(&d, "x", "35", "2222", 1, 2).is_err());
    }

    #[test]
    fn story_like_body_as_the_app_sends_it() {
        let d = device();
        let b = story_like_body(&d, "1111", "35_2222", "T", "V");
        assert_eq!(b["media_id"], "35_2222");
        assert_eq!(b["_uid"], "1111");
        assert_eq!(b["source_of_like"], "button");
        assert_eq!(b["radio_type"], "wifi-none");
        assert_eq!((b["tray_session_id"].as_str(), b["viewer_session_id"].as_str()), (Some("T"), Some("V")));
        assert_eq!(b["container_module"], "reel_feed_timeline");
    }

    #[test]
    fn graphql_form_and_root() {
        let f = graphql_form(NOTES_TRAY, &json!({ "a": 1 }), "user");
        let get = |k: &str| f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).unwrap_or_default();
        assert_eq!(get("client_doc_id"), NOTES_TRAY.doc_id);
        assert_eq!(get("fb_api_req_friendly_name"), "InboxTrayRequest");
        assert_eq!(get("variables"), r#"{"a":1}"#);
        assert_eq!(get("locale"), "user");

        let ok = json!({ "data": { "xdt_get_inbox_tray_items": { "inbox_tray_items": [] } } });
        assert_eq!(graphql_root(&ok, NOTES_TRAY).unwrap(), json!({ "inbox_tray_items": [] }));
        // Another root name: the one object of the data.
        let other = json!({ "data": { "xdt_renamed": { "inbox_tray_items": [] } } });
        assert!(graphql_root(&other, NOTES_TRAY).is_ok());
        let bad = json!({ "errors": [{ "message": "doc not found" }], "data": null });
        assert!(graphql_root(&bad, NOTES_TRAY).unwrap_err().to_string().contains("doc not found"));
        assert!(graphql_root(&json!({ "data": {} }), NOTES_TRAY).is_err());
    }

    #[test]
    fn app_notes_read_as_the_websites() {
        // Shaped like aiograpi's InboxTrayRequest fixture: canonical names, `pk` users.
        let root = json!({ "inbox_tray_items": [
            { "inbox_tray_item_type": "note", "id": "17800000000000001",
              "note_dict": { "1lcreated_at": 1_700_000_000, "text": "hi", "author": { "pk": "2222" } },
              "pog_info": { "pog_users": [{ "pk": "2222", "username": "u" }] } },
            { "inbox_tray_item_type": "note", "inbox_tray_item_id": "17800000000000002",
              "note_dict": { "created_at": 1_700_000_100, "author_id": "1111", "text": "mine" },
              "pog_info": { "pog_users": [{ "id": "1111" }] } },
            { "inbox_tray_item_type": "self_pog" },
        ] });
        let v = notes_tray_of(&root).unwrap();
        let items = v.pointer("/response/inbox_tray_items").and_then(Value::as_array).unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0]["inbox_tray_item_id"], "17800000000000001");
        assert_eq!(items[0]["note_dict"]["created_at"], 1_700_000_000);
        assert_eq!(items[0]["note_dict"]["author_id"], "2222");
        assert_eq!(items[0]["pog_info"]["pog_users"][0]["id"], "2222");
        assert_eq!(items[1]["inbox_tray_item_id"], "17800000000000002");
        assert_eq!(items[1]["note_dict"]["author_id"], "1111");
        assert!(notes_tray_of(&json!({})).is_none(), "no tray is a failed read");

        assert!(note_created(&json!({ "success": true })));
        assert!(note_created(&json!({ "inbox_tray_item": { "note_dict": { "text": "x" } } })));
        assert!(!note_created(&json!({ "success": false })));
    }

    #[test]
    fn songs_of_the_apps_music_answers() {
        // A list of {track, metadata} (search_v2) and a browser's sections.
        let v = json!({ "alacorn_session_id": "S1", "items": [
            { "track": { "id": "1", "audio_asset_id": "544640338148314", "audio_cluster_id": "2006633852970439", "title": "T", "display_artist": "A",
                         "duration_in_ms": 345186, "progressive_download_url": "https://cdn/full.m4a", "highlight_start_times_in_ms": [54050] },
              "metadata": { "allow_media_creation_with_music": true } },
            { "track": { "audio_asset_id": "2" }, "metadata": { "allow_media_creation_with_music": false } },
        ], "sections": [{ "items": [{ "node": { "track": { "audio_asset_id": "544640338148314" } } }, { "track": { "audio_asset_id": "3", "web_30s_preview_download_url": "https://cdn/p.mp4" } }] }] });
        let t = app_tracks(&v);
        assert_eq!(t.len(), 2, "the refused one left out, the repeated one once");
        assert_eq!(t[0]["id"], "544640338148314");
        assert_eq!(t[0]["preview"], "https://cdn/full.m4a");
        assert_eq!(t[0]["session"], "S1");
        assert_eq!(t[0]["highlights"], json!([54050]));
        assert_eq!(t[1]["preview"], "https://cdn/p.mp4");
        assert!(app_tracks(&json!({ "status": "ok" })).is_empty());

        use crate::ig::story::{PLAYLIST_FOR_YOU, PLAYLIST_SAVED, PLAYLIST_TRENDING};
        assert_eq!(music_list_request(PLAYLIST_FOR_YOU, "U", "B").unwrap().0, "music/notes_audio_browser/");
        assert_eq!(music_list_request(PLAYLIST_TRENDING, "U", "B").unwrap().0, "music/trending/");
        assert_eq!(music_list_request(PLAYLIST_SAVED, "U", "B").unwrap().0, "music/playlist/bookmarked/");
        assert!(music_list_request("12345", "U", "B").is_none());
    }

    #[test]
    fn upload_params() {
        assert!(upload_name("1700000000123").starts_with("1700000000123_0_"));
        assert_eq!(upload_name("1").len(), "1_0_".len() + 10);
        let p = photo_params("17", PhotoUse::Single);
        assert_eq!((p["media_type"].as_str(), p["upload_id"].as_str()), (Some("1"), Some("17")));
        assert!(p.get("is_sidecar").is_none());
        assert_eq!(photo_params("17", PhotoUse::Sidecar)["is_sidecar"], "1");
        assert_eq!(photo_params("17", PhotoUse::Cover)["media_type"], "2");
        let s = video_params("17", 720, 1280, 5000, VideoUse::Story, "1111");
        assert_eq!((s["media_type"].as_str(), s["upload_media_duration_ms"].as_str(), s["upload_media_width"].as_str()), (Some("2"), Some("5000"), Some("720")));
        assert_eq!(s["xsharing_user_ids"], r#"["1111"]"#);
        assert_eq!(s["extract_cover_frame"], "1");
        assert!(s.get("is_clips_video").is_none());
        let r = video_params("17", 720, 1280, 5000, VideoUse::Reel, "1111");
        assert_eq!(r["is_clips_video"], "1");
        assert_eq!(r["upload_media_height"], "1280");
    }

    #[test]
    fn configure_bodies() {
        let (d, hw) = (device(), super::super::DEFAULT_HARDWARE);
        let extra = vec![("audience".to_string(), "besties".to_string()), ("reel_mentions".to_string(), r#"[{"user_id":"2222"}]"#.to_string())];
        let b = with_extra(story_photo_body(&d, &hw, "1111", "17", (1080, 1920), 1_700_000_000), &extra);
        assert_eq!((b["upload_id"].as_str(), b["configure_mode"].as_str(), b["_uid"].as_str()), (Some("17"), Some("1"), Some("1111")));
        assert_eq!(b["audience"], "besties");
        assert_eq!(b["reel_mentions"], r#"[{"user_id":"2222"}]"#);
        assert_eq!(b["device"]["model"], hw.model);
        assert_eq!(b["extra"], json!({ "source_width": 1080, "source_height": 1920 }));
        let mt: Value = serde_json::from_str(b["media_transformation_info"].as_str().unwrap()).unwrap();
        assert_eq!(mt["height"], "1920");

        let v = story_video_body(&d, &hw, "1111", "17", (720, 1280, 5500), 1_700_000_000);
        assert_eq!((v["length"].as_f64(), v["source_type"].as_str()), (Some(5.5), Some("3")));
        assert_eq!(v["clips"][0]["length"], 5.5);

        let r = reel_body(&d, &hw, "17", (720, 1280, 5500), "cap");
        assert_eq!((r["caption"].as_str(), r["capture_type"].as_str(), r["clips_share_preview_to_feed"].as_str()), (Some("cap"), Some("clips_v2"), Some("1")));
        assert_eq!(r["clips_segments_metadata"]["clips_segments"][0]["duration_ms"], 5500);

        let p = photo_body(&d, &hw, "17", (1080, 1350), "cap");
        assert_eq!((p["caption"].as_str(), p["upload_id"].as_str()), (Some("cap"), Some("17")));

        let c = sidecar_body(&d, &hw, "99", &[("17".into(), 1080, 1350), ("18".into(), 1080, 1350)], "cap");
        assert_eq!(c["client_sidecar_id"], "99");
        let kids = c["children_metadata"].as_array().unwrap();
        assert_eq!(kids.iter().map(|k| k["upload_id"].as_str().unwrap()).collect::<Vec<_>>(), ["17", "18"]);
        assert!(kids[0]["device"].is_string(), "each child's device goes as JSON text");
    }

    #[test]
    fn answers_read() {
        assert_eq!(configured_pk(&json!({ "media": { "pk": 3500000000000000001u64 } })).as_deref(), Some("3500000000000000001"));
        assert_eq!(configured_pk(&json!({ "media": { "id": "35_2222" } })).as_deref(), Some("35"));
        assert!(configured_pk(&json!({ "status": "ok" })).is_none());
        assert!(still_processing("Instagram media/configure_to_story/?video=1: Transcode not finished yet."));
        assert!(still_processing("HTTP 202"));
        assert!(!still_processing("Instagram media/configure/: Not authorized"));
        assert_eq!(answer_message(&json!({ "message": "m" })), "m");
    }

    #[test]
    fn bad_ids_are_refused_before_any_request() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("omni-ig-native-stories-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = std::sync::Arc::new(Inbox::open(&dir, std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        assert!(rt.block_on(n.reels_media(&["1/../x".into()])).unwrap_err().to_string().contains("reel id"));
        assert!(rt.block_on(n.story_seen("2222", "x", "2222", 1)).is_err());
        assert!(rt.block_on(n.story_like("1/2", true)).unwrap_err().to_string().contains("media id"));
        // A pk alone is the account's own post: without a session there is no owner to add.
        assert!(rt.block_on(n.delete_media("35")).is_err(), "the owner is needed");
        assert!(rt.block_on(n.delete_media("3/5")).unwrap_err().to_string().contains("media id"));
        assert!(rt.block_on(n.delete_note("1?x")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Live check of publishing a photo post on the account itself (a plain coloured picture,
    /// no caption), for the comment and like checks to have a post: prints its pk. With
    /// `IG_LIVE_DELETE_MEDIA=<pk>` it deletes that post instead. Run with:
    ///   IG_LIVE_DIR=... IG_LIVE_WRITE=self cargo test --lib ig::native::stories::tests::live_own_post -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "posts on the account itself"]
    async fn live_own_post() {
        if std::env::var("IG_LIVE_WRITE").as_deref() != Ok("self") {
            return println!("(set IG_LIVE_WRITE=self: this posts or deletes on the account itself)");
        }
        let Some(n) = live_native() else { return };
        if let Ok(pk) = std::env::var("IG_LIVE_DELETE_MEDIA") {
            return match n.delete_media(&pk).await {
                Ok(()) => println!("POST deleted"),
                Err(e) => println!("POST delete error: {e}"),
            };
        }
        let img = image::RgbImage::from_pixel(1080, 1080, image::Rgb([40, 160, 120]));
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).encode_image(&img).unwrap();
        match n.post_photo(jpeg, 1080, 1080, "").await {
            Ok(pk) => println!("POST published: pk {pk}"),
            Err(e) => println!("POST error: {e}"),
        }
    }

    fn live_native() -> Option<Native> {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else {
            println!("(set IG_LIVE_DIR to the directory live_login used)");
            return None;
        };
        let inbox = std::sync::Arc::new(Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        if n.saved_session().is_none() {
            println!("(no saved native session: run live_login first)");
            return None;
        }
        Some(n)
    }

    /// Reads, on the session `native::tests::live_login` saved: the story tray (how many reels,
    /// how many unseen), the stories of the first reel (how many, of which kinds; reading them
    /// does not tell their owner), the notes tray (how many notes, whether one is the user's
    /// own), a music search and the "For you" list (how many songs, whether they have a
    /// preview). Prints counts and shapes only, never names or text. Run with:
    ///   IG_LIVE_DIR=... cargo test --lib ig::native::stories::tests::live_stories_probe -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_stories_probe() {
        let Some(n) = live_native() else { return };
        let pause = || tokio::time::sleep(Duration::from_millis(1500));
        let me = n.own_id();
        match n.reels_tray().await {
            Ok(v) => {
                let tray = v.get("tray").and_then(Value::as_array).cloned().unwrap_or_default();
                let unseen = tray.iter().filter(|r| r.get("seen").and_then(Value::as_i64).unwrap_or(0) < r.get("latest_reel_media").and_then(Value::as_i64).unwrap_or(0)).count();
                println!("TRAY: {} reels, {unseen} unseen, keys of the first: {:?}", tray.len(), tray.first().and_then(Value::as_object).map(|o| o.keys().take(12).collect::<Vec<_>>()));
                if let Some(id) = tray.first().and_then(|r| r.get("id")).and_then(id_str) {
                    pause().await;
                    match n.reels_media(std::slice::from_ref(&id)).await {
                        Ok(v) => {
                            let items = v.pointer(&format!("/reels/{id}/items")).and_then(Value::as_array).cloned().unwrap_or_default();
                            let videos = items.iter().filter(|i| i.get("media_type").and_then(Value::as_i64) == Some(2)).count();
                            println!("REELS_MEDIA: {} stories ({videos} videos), reel found under its id: {}", items.len(), v.pointer(&format!("/reels/{id}")).is_some());
                        }
                        Err(e) => println!("REELS_MEDIA error: {e}"),
                    }
                }
            }
            Err(e) => println!("TRAY error: {e}"),
        }
        pause().await;
        match n.notes_tray().await {
            Ok(v) => {
                let items = v.pointer("/response/inbox_tray_items").and_then(Value::as_array).cloned().unwrap_or_default();
                let notes: Vec<&Value> = items.iter().filter(|i| text(i, "inbox_tray_item_type") == "note").collect();
                let mine = notes.iter().filter(|i| i.pointer("/note_dict/author_id").and_then(id_str).as_deref() == Some(me.as_str())).count();
                println!("NOTES: {} tray items, {} notes, {mine} of the user's own", items.len(), notes.len());
            }
            Err(e) => println!("NOTES error: {e}"),
        }
        pause().await;
        let browse = new_uuid();
        match n.music_search("daft punk", &browse).await {
            Ok(t) => println!("MUSIC search: {} songs, {} with a preview", t.len(), t.iter().filter(|x| !text(x, "preview").is_empty()).count()),
            Err(e) => println!("MUSIC search error: {e}"),
        }
        pause().await;
        match n.music_list(crate::ig::story::PLAYLIST_FOR_YOU, &browse).await {
            Ok(t) => println!("MUSIC for you: {} songs", t.len()),
            Err(e) => println!("MUSIC for you error: {e}"),
        }
    }

    /// Acts, on the session `native::tests::live_login` saved, only on the account itself and
    /// on `test_account`: posts a plain coloured photo story then deletes it, posts a note then
    /// deletes it; and, with `IG_LIVE_STORY_TARGET=test_account`, marks that account's newest story
    /// seen and likes then unlikes it. Nothing runs unless `IG_LIVE_WRITE=self` is set. Prints
    /// ids' presence and errors only. Run with:
    ///   IG_LIVE_DIR=... IG_LIVE_WRITE=self [IG_LIVE_STORY_TARGET=test_account] cargo test --lib ig::native::stories::tests::live_stories_write -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_stories_write() {
        if std::env::var("IG_LIVE_WRITE").as_deref() != Ok("self") {
            return println!("(set IG_LIVE_WRITE=self: this posts and deletes on the account itself)");
        }
        let Some(n) = live_native() else { return };
        let pause = || tokio::time::sleep(Duration::from_secs(3));
        let me = n.own_id();
        // IG_LIVE_ONLY_TARGET: the other account's story only, nothing posted here.
        if std::env::var_os("IG_LIVE_ONLY_TARGET").is_none() {
            // A plain coloured picture, nothing written on it.
            let img = image::RgbImage::from_pixel(1080, 1920, image::Rgb([40, 120, 200]));
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).encode_image(&img).unwrap();
            match n.post_story_photo(jpeg, 1080, 1920, &[]).await {
                Ok((pk, media)) => {
                    println!("STORY posted: pk given, media given: {}", media.is_object());
                    pause().await;
                    match n.delete_media(&format!("{pk}_{me}")).await {
                        Ok(()) => println!("STORY deleted"),
                        Err(e) => println!("STORY delete error: {e}"),
                    }
                }
                Err(e) => println!("STORY error: {e}"),
            }
            pause().await;
            match n.create_note("Mosaik check").await {
                Ok(()) => {
                    println!("NOTE posted");
                    pause().await;
                    let id = n.notes_tray().await.ok().and_then(|v| {
                        v.pointer("/response/inbox_tray_items").and_then(Value::as_array).and_then(|items| {
                            items.iter().find(|i| i.pointer("/note_dict/author_id").and_then(id_str).as_deref() == Some(me.as_str())).map(|i| text(i, "inbox_tray_item_id"))
                        })
                    });
                    match id {
                        Some(id) => match n.delete_note(&id).await {
                            Ok(()) => println!("NOTE deleted"),
                            Err(e) => println!("NOTE delete error: {e}"),
                        },
                        None => println!("NOTE: the user's own note not found in the tray"),
                    }
                }
                Err(e) => println!("NOTE error: {e}"),
            }
        }
        if std::env::var("IG_LIVE_STORY_TARGET").as_deref() != Ok(crate::ig::native::TEST_ACCOUNT) {
            return println!("(set IG_LIVE_STORY_TARGET=test_account to try seen and like on that account)");
        }
        pause().await;
        let owner = match n.authed_get(&format!("users/{}/usernameinfo/", crate::ig::native::TEST_ACCOUNT), &[]).await {
            Ok(v) => v.pointer("/user/pk").and_then(id_str).unwrap_or_default(),
            Err(e) => return println!("TARGET error: {e}"),
        };
        if owner.is_empty() {
            return println!("TARGET: not found");
        }
        pause().await;
        let v = match n.reels_media(std::slice::from_ref(&owner)).await {
            Ok(v) => v,
            Err(e) => return println!("TARGET stories error: {e}"),
        };
        let Some(newest) = v.pointer(&format!("/reels/{owner}/items")).and_then(Value::as_array).and_then(|a| a.last()).cloned() else {
            // Why: a private account not followed shows no stories (a follow request pending
            // isn't enough).
            let follow = n.authed_get(&format!("friendships/show/{owner}/"), &[]).await.ok();
            let f = |k: &str| follow.as_ref().and_then(|v| v.get(k)).and_then(Value::as_bool).unwrap_or(false);
            let alone = n.authed_get(&format!("feed/user/{owner}/story/"), &[]).await;
            let in_tray = n.reels_tray().await.ok().and_then(|t| {
                t.get("tray").and_then(Value::as_array).map(|a| a.iter().any(|r| r.pointer("/user/pk").and_then(id_str).as_deref() == Some(owner.as_str())))
            });
            println!("  in the story tray: {in_tray:?}");
            println!(
                "  answer keys {:?}; reels_media {:?}; feed/user/<pk>/story/: {}",
                v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()),
                v.get("reels_media").and_then(Value::as_array).map(Vec::len),
                match &alone {
                    Ok(a) => format!("reel given {}, items {:?}", a.get("reel").is_some_and(|r| !r.is_null()), a.pointer("/reel/items").and_then(Value::as_array).map(Vec::len)),
                    Err(e) => format!("error {e}"),
                }
            );
            return println!(
                "TARGET: no story now (reels keys: {:?}; following {}, requested {}, private {})",
                v.get("reels").and_then(Value::as_object).map(|m| m.len()),
                f("following"),
                f("outgoing_request"),
                f("is_private")
            );
        };
        let pk = text(&newest, "pk");
        let taken = newest.get("taken_at").and_then(Value::as_i64).unwrap_or(0);
        pause().await;
        println!("SEEN: {:?}", n.story_seen(&owner, &pk, &owner, taken).await.map_err(|e| e.to_string()));
        pause().await;
        println!("LIKE: {:?}", n.story_like(&pk, true).await.map_err(|e| e.to_string()));
        pause().await;
        println!("UNLIKE: {:?}", n.story_like(&format!("{pk}_{owner}"), false).await.map_err(|e| e.to_string()));
    }
}
