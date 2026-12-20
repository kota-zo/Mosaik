//! Comments, likes and reposts of posts and reels over the app's private API, for an account
//! that runs as the Android app (the website's GraphQL refuses its session).
//!
//! Every path below is in the 458 APK's strings (`media/%s/comments/`,
//! `media/%s/comments/%s/inline_child_comments/`, `media/%s/comment/`,
//! `media/%s/comment/bulk_delete/`, `media/%s/comment_like/`, `media/%s/comment_unlike/`,
//! `media/%s/comment_likers/`, `media/%s/likers/`, `media/%s/delete/`,
//! `api/v1/media/create_note/v2/`, the like and unlike URLs). The fields and the answers'
//! shapes are adapted from aiograpi (MIT): its `comment.py` and `media.py` mixins and their
//! regression tests. Confidence per call is in its doc comment.
//!
//! The answers are the private API's own comment and user objects, which the website's
//! GraphQL nodes already are: the engine's converters read them unchanged once a page is put in
//! the website's connection shape (`{edges: [{node}], page_info: {end_cursor, has_next_page}}`).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};

use super::direct::{id_str, numeric_id};
use super::{Device, Native, R, err};

// ---- Paging ----

/// A page cursor as the UI keeps it (opaque): which way the server pages (`max:` for
/// `max_id`, `min:` for `min_id`) and the server's value, which is often a JSON string itself.
fn cursor_out(dir: &str, v: Option<&Value>) -> String {
    let v = v.and_then(|v| v.as_str().map(str::to_string).or_else(|| id_str(v)).or_else(|| v.is_object().then(|| v.to_string())));
    v.filter(|v| !v.is_empty()).map(|v| format!("{dir}:{v}")).unwrap_or_default()
}

/// The query field of a cursor `cursor_out` made (none for the first page). A bare value is
/// taken as a `max_id`, the usual "more" of the private API.
fn cursor_in(cursor: &str) -> Option<(&'static str, String)> {
    let c = cursor.trim();
    if c.is_empty() {
        return None;
    }
    Some(match c.split_once(':') {
        Some(("min", v)) => ("min_id", v.to_string()),
        Some(("max", v)) => ("max_id", v.to_string()),
        _ => ("max_id", c.to_string()),
    })
}

/// The website's connection shape around a list of comments: what `comment_page` reads.
fn connection(items: Option<&Value>, next: String) -> Value {
    let edges: Vec<Value> = items.and_then(Value::as_array).into_iter().flatten().filter(|c| c.is_object()).map(|c| json!({ "node": c })).collect();
    json!({ "edges": edges, "page_info": { "end_cursor": next, "has_next_page": !next.is_empty() } })
}

/// A page of `media/{id}/comments/` in the connection shape. Further comments come with
/// `has_more_comments` and `next_max_id` (older ones); `has_more_headload_comments` and
/// `next_min_id` page the other way, followed when there is nothing older (aiograpi's
/// `media_comments_chunk`).
pub(crate) fn comments_connection(v: &Value) -> Value {
    let more = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    let next = if more("has_more_comments") {
        cursor_out("max", v.get("next_max_id"))
    } else {
        String::new()
    };
    let next = if next.is_empty() && more("has_more_headload_comments") { cursor_out("min", v.get("next_min_id")) } else { next };
    connection(v.get("comments"), next)
}

/// A page of `inline_child_comments/` in the connection shape: `has_more_head_child_comments`
/// with `next_min_child_cursor` (as aiograpi's `media_comment_replies` pages), then
/// `has_more_tail_child_comments` with `next_max_child_cursor`.
pub(crate) fn replies_connection(v: &Value) -> Value {
    let more = |k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    let mut next = String::new();
    if more("has_more_head_child_comments") {
        next = cursor_out("min", v.get("next_min_child_cursor"));
    }
    if next.is_empty() && more("has_more_tail_child_comments") {
        next = cursor_out("max", v.get("next_max_child_cursor"));
    }
    connection(v.get("child_comments"), next)
}

// ---- People ----

/// A person of a likers list as the UI shows them: `{id, username, name, pic, verified,
/// following}`, the shape the website's likers already give.
pub(crate) fn person_out(u: &Value) -> Value {
    let s = |k: &str| u.get(k).and_then(id_str).unwrap_or_default();
    let id = Some(s("pk")).filter(|i| !i.is_empty()).unwrap_or_else(|| s("id"));
    let following = u.pointer("/friendship_status/following").and_then(Value::as_bool).or_else(|| u.get("followed_by_viewer").and_then(Value::as_bool));
    json!({
        "id": id, "username": s("username"), "name": s("full_name"), "pic": s("profile_pic_url"),
        "verified": u.get("is_verified").and_then(Value::as_bool).unwrap_or(false),
        "following": following.unwrap_or(false),
    })
}

/// The people of a `likers/` or `comment_likers/` answer (`users`).
pub(crate) fn people_of(v: &Value) -> Vec<Value> {
    v.get("users").and_then(Value::as_array).into_iter().flatten().map(person_out).filter(|p| p["id"] != "").collect()
}

// ---- Which post a comment is on ----

/// The post of each comment read lately (comment ID → media pk): the replies' endpoint takes
/// both, and the UI asks for a comment's replies by the comment alone. Comment IDs are
/// Instagram-wide, so one map serves every account.
fn media_of() -> &'static Mutex<HashMap<String, String>> {
    static MAP: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    MAP.get_or_init(Default::default)
}

/// Keeps the post of each comment of a page (its own `media_id`, else the one asked for).
fn remember_comments(media_pk: &str, comments: Option<&Value>) {
    let mut map = media_of().lock().unwrap_or_else(|e| e.into_inner());
    if map.len() > 5000 {
        map.clear();
    }
    for c in comments.and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = c.get("pk").or_else(|| c.get("id")).and_then(id_str) else { continue };
        let media = c.get("media_id").and_then(id_str).map(|m| media_pk_of(&m).to_string()).filter(|m| !m.is_empty());
        map.insert(id, media.unwrap_or_else(|| media_pk.to_string()));
    }
}

/// The post a comment was read on, if it was.
pub(crate) fn media_of_comment(comment_id: &str) -> Option<String> {
    media_of().lock().unwrap_or_else(|e| e.into_inner()).get(comment_id).cloned()
}

// ---- Media ids ----

/// The pk of "<pk>" or "<pk>_<owner>".
fn media_pk_of(media_id: &str) -> &str {
    media_id.split('_').next().unwrap_or("")
}

/// "<pk>" or "<pk>_<owner>", digits only.
fn valid_media_id(media_id: &str) -> R<&str> {
    let id = media_id.trim();
    let mut parts = id.split('_');
    let ok = parts.next().is_some_and(|p| numeric_id(p).is_ok()) && parts.next().is_none_or(|o| numeric_id(o).is_ok()) && parts.next().is_none();
    if ok { Ok(id) } else { Err(err(format!("Instagram: not a valid media id: {id:?}"))) }
}

/// The full id ("<pk>_<owner>") of a `media/{pk}/info/` answer.
fn full_id_of_info(v: &Value) -> Option<String> {
    let m = v.pointer("/items/0")?;
    if let Some(id) = m.get("id").and_then(id_str).filter(|i| i.contains('_')) {
        return Some(id);
    }
    let pk = m.get("pk").and_then(id_str)?;
    let owner = m.pointer("/user/pk").or_else(|| m.pointer("/owner/pk")).and_then(id_str)?;
    Some(format!("{pk}_{owner}"))
}

// ---- The forms ----

/// A number in `lo..=hi`, from the system's randomness (the clock if it fails).
fn random_in(lo: u64, hi: u64) -> u64 {
    let mut b = [0u8; 8];
    if getrandom::getrandom(&mut b).is_err() {
        b = (crate::inbox::now_ms() as u64).to_le_bytes();
    }
    lo + u64::from_le_bytes(b) % (hi - lo + 1)
}

/// The fields every signed action of the app carries (aiograpi's `with_action_data`).
fn action_fields(device: &Device) -> Value {
    json!({ "_uuid": device.device_id, "device_id": device.android_id, "radio_type": "wifi-none" })
}

fn merge(mut a: Value, b: Value) -> Value {
    if let (Some(a), Value::Object(b)) = (a.as_object_mut(), b) {
        a.extend(b);
    }
    a
}

/// The signed body of a post's like or unlike (aiograpi's `media_like`, MIT).
fn like_body(device: &Device, user_id: &str, media_id: &str) -> Value {
    merge(
        action_fields(device),
        json!({
            "inventory_source": "media_or_ad", "media_id": media_id, "_uid": user_id, "delivery_class": "organic",
            "tap_source": "button", "is_2m_enabled": "false", "is_from_swipe": "false", "is_carousel_bumped_post": "false",
            "floating_context_items": "[]", "media_pct_watched": "0", "container_module": "feed_timeline",
            "feed_position": random_in(0, 6).to_string(),
        }),
    )
}

/// The `user_breadcrumb` the app sends with a typed comment: how long the text is, how long
/// it took to type and in how many changes, and when, signed with the app's key (aiograpi's
/// `gen_user_breadcrumb`, MIT, with the counts as whole numbers and the base64 as text).
fn user_breadcrumb(len: usize, now_ms: i64) -> String {
    use base64::Engine as _;
    use hmac::{Hmac, Mac};
    let len = len as u64;
    let elapsed = random_in(500, 1500) + len * random_in(500, 1500);
    let changes = (len / random_in(3, 5)).max(1);
    let data = format!("{len} {elapsed} {changes} {now_ms}");
    let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(b"iN4$aGr0m").expect("HMAC takes any key");
    mac.update(data.as_bytes());
    let b64 = base64::engine::general_purpose::STANDARD;
    format!("{}\n{}\n", b64.encode(mac.finalize().into_bytes()), b64.encode(data))
}

/// The signed body of a new comment, or of a reply to `parent` (aiograpi's `media_comment`,
/// MIT). The parent is a number, as the app sends it.
fn comment_body(device: &Device, user_id: &str, media_id: &str, text: &str, parent: Option<u64>, now_ms: i64) -> Value {
    let token = crate::instagram::uuid4();
    let mut b = merge(
        action_fields(device),
        json!({
            "delivery_class": "organic", "feed_position": random_in(0, 6).to_string(), "container_module": "feed_timeline",
            "media_id": media_id, "_uid": user_id, "tap_source": "button", "is_2m_enabled": "false",
            "is_carousel_bumped_post": "false", "is_from_swipe": "false", "floating_context_items": "[]",
            "media_pct_watched": "0", "user_breadcrumb": user_breadcrumb(text.chars().count(), now_ms),
            "idempotence_token": token, "comment_creation_key": token, "include_e2ee_mentioned_user_list": "true",
            "include_media_code": "true", "comment_text": text,
        }),
    );
    if let Some(p) = parent {
        b["replied_to_comment_id"] = json!(p);
    }
    b
}

/// The signed body of a comment's like or unlike (aiograpi's `comment_like`, MIT).
fn comment_like_body(device: &Device) -> Value {
    merge(
        action_fields(device),
        json!({ "is_carousel_bumped_post": "false", "container_module": "feed_contextual_self_profile", "feed_position": random_in(0, 6).to_string() }),
    )
}

/// The signed body of a comment's deletion (aiograpi's `comment_bulk_delete`, MIT).
fn delete_comments_body(device: &Device, ids: &[&str]) -> Value {
    merge(action_fields(device), json!({ "comment_ids_to_delete": ids.join(","), "container_module": "self_comments_v2_newsfeed_you" }))
}

/// The form of a repost, the app's two-arrow button: a media note with no text, audience 7
/// and style 13, the values the website's own repost mutation sends too (aiograpi's
/// `media_note_create`, MIT; sent unsigned).
fn repost_form(device: &Device, full_media_id: &str) -> Vec<(&'static str, String)> {
    vec![
        ("inventory_source", "recommended_clips_chaining_model".into()),
        ("media_client_position", "0".into()),
        ("media_id", full_media_id.into()),
        ("note_style", "13".into()),
        ("carousel_index", "-1".into()),
        ("text", String::new()),
        ("_uuid", device.device_id.clone()),
        ("audience", "7".into()),
        ("event_source", "ufi".into()),
        ("container_module", "clips_viewer_clips_tab".into()),
    ]
}

/// The form taking a repost back by its note's id (aiograpi's `media_note_delete`, MIT).
fn unrepost_form(device: &Device, note_id: &str) -> Vec<(&'static str, String)> {
    vec![
        ("inventory_source", "recommended_clips_chaining_model".into()),
        ("carousel_index", "-1".into()),
        ("_uuid", device.device_id.clone()),
        ("event_source", "ufi".into()),
        ("container_module", "clips_viewer_clips_tab".into()),
        ("note_id", note_id.into()),
    ]
}

/// The repost's (note's) id in `create_note/v2/`'s answer: `{id, media_id, text, status}` in
/// aiograpi's test, read under `note` or `media_note` too.
fn repost_id_of(v: &Value) -> Option<String> {
    ["/id", "/note/id", "/media_note/id", "/note_id"].iter().find_map(|p| v.pointer(p).and_then(id_str)).filter(|i| i != "null")
}

impl Native {
    fn my_id(&self) -> R<String> {
        self.saved_session().map(|s| s.user_id).filter(|u| !u.is_empty()).ok_or_else(|| err("Instagram: no native session, log in again"))
    }

    /// "<pk>_<owner>" of a media: as given when it says its owner, else read from
    /// `media/{pk}/info/` (as aiograpi's `media_id` does).
    async fn full_media_id(&self, media_id: &str) -> R<String> {
        let id = valid_media_id(media_id)?;
        if id.contains('_') {
            return Ok(id.to_string());
        }
        let v = self.authed_get(&format!("media/{id}/info/"), &[]).await?;
        full_id_of_info(&v).ok_or_else(|| err("Instagram: no such post"))
    }

    /// A page of a post's comments, in the connection shape (see [comments_connection]);
    /// `cursor` empty for the first. `GET media/{pk}/comments/` with aiograpi's
    /// `media_comments_v1_chunk` params (MIT). High confidence for the call, medium for which
    /// way the pages go.
    pub(crate) async fn comments(&self, media_id: &str, cursor: &str) -> R<Value> {
        let pk = media_pk_of(valid_media_id(media_id)?).to_string();
        let mut q: Vec<(&str, String)> = vec![("can_support_threading", "true".into()), ("permalink_enabled", "false".into())];
        q.extend(cursor_in(cursor));
        let v = self.authed_get(&format!("media/{pk}/comments/"), &q).await?;
        remember_comments(&pk, v.get("comments"));
        Ok(comments_connection(&v))
    }

    /// A page of a comment's replies, in the connection shape. The endpoint needs the post
    /// too: it is the one the comment was read on ([media_of_comment]).
    /// `GET media/{pk}/comments/{cid}/inline_child_comments/` (aiograpi's
    /// `media_comment_replies`, MIT). High confidence.
    pub(crate) async fn comment_replies(&self, comment_id: &str, cursor: &str) -> R<Value> {
        let cid = numeric_id(comment_id.trim())?;
        let pk = media_of_comment(cid).ok_or_else(|| err("Instagram: open the post's comments again to see this comment's replies"))?;
        let q: Vec<(&str, String)> = cursor_in(cursor).into_iter().collect();
        let v = self.authed_get(&format!("media/{pk}/comments/{cid}/inline_child_comments/"), &q).await?;
        remember_comments(&pk, v.get("child_comments"));
        Ok(replies_connection(&v))
    }

    /// Writes a comment, or a reply to the comment `parent`; returns the new comment as the
    /// app's API gives it. `POST media/{pk}/comment/` signed (aiograpi's `media_comment`, MIT).
    /// High confidence.
    pub(crate) async fn comment(&self, media_id: &str, text: &str, parent: Option<u64>) -> R<Value> {
        let pk = media_pk_of(valid_media_id(media_id)?).to_string();
        let uid = self.my_id()?;
        let body = comment_body(&self.device, &uid, &pk, text, parent, crate::inbox::now_ms());
        let v = self.authed_post_signed(&format!("media/{pk}/comment/"), &body).await?;
        let c = v.get("comment").filter(|c| c.is_object()).cloned().ok_or_else(|| {
            err(v.get("message").and_then(Value::as_str).filter(|m| !m.is_empty()).unwrap_or("Instagram did not take the comment"))
        })?;
        remember_comments(&pk, Some(&json!([c])));
        Ok(c)
    }

    /// Deletes a comment. `POST media/{pk}/comment/bulk_delete/` signed (aiograpi's
    /// `comment_bulk_delete`, MIT; instagram4j's `Comment.delete` too). High confidence.
    pub(crate) async fn delete_comment(&self, media_id: &str, comment_id: &str) -> R<()> {
        let pk = media_pk_of(valid_media_id(media_id)?).to_string();
        let cid = numeric_id(comment_id.trim())?;
        self.authed_post_signed(&format!("media/{pk}/comment/bulk_delete/"), &delete_comments_body(&self.device, &[cid])).await.map(|_| ())
    }

    /// Likes or unlikes a comment. `POST media/{cid}/comment_like/` (`comment_unlike/`) signed
    /// (aiograpi's `comment_like`, MIT). High confidence.
    pub(crate) async fn like_comment(&self, comment_id: &str, like: bool) -> R<()> {
        let cid = numeric_id(comment_id.trim())?;
        let path = format!("media/{cid}/comment_{}/", if like { "like" } else { "unlike" });
        self.authed_post_signed(&path, &comment_like_body(&self.device)).await.map(|_| ())
    }

    /// Likes or unlikes a post or reel. `POST media/{id}/like/` (`unlike/`) signed (aiograpi's
    /// `media_like`, MIT). High confidence; the pk alone stands for the media, as instagram4j
    /// sends it.
    pub(crate) async fn like_media(&self, media_id: &str, like: bool) -> R<()> {
        let id = valid_media_id(media_id)?.to_string();
        let uid = self.my_id()?;
        let path = format!("media/{id}/{}/", if like { "like" } else { "unlike" });
        self.authed_post_signed(&path, &like_body(&self.device, &uid, &id)).await.map(|_| ())
    }

    /// Who liked a post or reel (`GET media/{pk}/likers/`, `users`; aiograpi's `media_likers`,
    /// MIT), each as [person_out]. High confidence.
    pub(crate) async fn likers(&self, media_id: &str) -> R<Vec<Value>> {
        let pk = media_pk_of(valid_media_id(media_id)?).to_string();
        let v = self.authed_get(&format!("media/{pk}/likers/"), &[]).await?;
        Ok(people_of(&v))
    }

    /// Who liked a comment (`GET media/{cid}/comment_likers/`, `users`, one page; aiograpi's
    /// `comment_likers_v1`, MIT), each as [person_out]. High confidence.
    pub(crate) async fn comment_likers(&self, comment_id: &str) -> R<Vec<Value>> {
        let cid = numeric_id(comment_id.trim())?;
        let v = self.authed_get(&format!("media/{cid}/comment_likers/"), &[]).await?;
        Ok(people_of(&v))
    }

    /// Reposts a post or reel; returns the repost's id, which [Self::unrepost] takes.
    /// `POST media/create_note/v2/` unsigned with the full media id (aiograpi's
    /// `media_note_create`, MIT, "Native reposts" in its guide). Medium-high confidence: the
    /// call and its values are aiograpi's and match the website's repost; the answer's id is
    /// read where aiograpi's test has it.
    pub(crate) async fn repost(&self, media_id: &str) -> R<String> {
        let full = self.full_media_id(media_id).await?;
        let v = self.authed_post_form("media/create_note/v2/", &repost_form(&self.device, &full)).await?;
        repost_id_of(&v).ok_or_else(|| err("Instagram did not take the repost"))
    }

    /// Takes a repost back by its id. `POST media/delete_note/` unsigned (aiograpi's
    /// `media_note_delete`, MIT). Medium-high confidence.
    pub(crate) async fn unrepost(&self, note_id: &str) -> R<()> {
        let id = numeric_id(note_id.trim())?;
        self.authed_post_form("media/delete_note/", &unrepost_form(&self.device, id)).await.map(|_| ())
    }

    /// Deletes one of the account's own posts or reels (its own, so the owner part of the id is
    /// the account). `POST media/{id}/delete/` signed with `media_id` (aiograpi's
    /// `media_delete`, MIT). High confidence; `did_delete` says it was.
    pub(crate) async fn delete_media(&self, media_id: &str) -> R<()> {
        let id = valid_media_id(media_id)?;
        let full = if id.contains('_') { id.to_string() } else { format!("{id}_{}", self.my_id()?) };
        let body = merge(json!({ "_uuid": self.device.device_id, "device_id": self.device.android_id }), json!({ "media_id": full }));
        let v = self.authed_post_signed(&format!("media/{full}/delete/"), &body).await?;
        if v.get("did_delete").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(err("Instagram did not delete the post"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_go_both_ways() {
        assert_eq!(cursor_out("max", Some(&json!("{\"server_cursor\":\"QVF\"}"))), "max:{\"server_cursor\":\"QVF\"}");
        assert_eq!(cursor_out("min", Some(&json!(17890000000000001u64))), "min:17890000000000001");
        assert_eq!(cursor_out("max", Some(&json!(""))), "");
        assert_eq!(cursor_out("max", None), "");
        assert_eq!(cursor_in(""), None);
        assert_eq!(cursor_in("max:{\"a\":1}"), Some(("max_id", "{\"a\":1}".to_string())));
        assert_eq!(cursor_in("min:123"), Some(("min_id", "123".to_string())));
        assert_eq!(cursor_in("QVFabc"), Some(("max_id", "QVFabc".to_string())));
    }

    #[test]
    fn a_comments_page_reads_as_the_website_s() {
        // Shaped like media/{id}/comments/ (aiograpi's regression fixtures).
        let v = json!({
            "comments": [
                { "pk": 18201299050387986u64, "text": "Pure art", "created_at": 1795192843, "comment_like_count": 3,
                  "has_liked_comment": true, "child_comment_count": 2, "media_id": 3884795301060104481u64,
                  "user": { "pk": 57083830571u64, "username": "someone", "profile_pic_url": "https://cdn.example/p.jpg", "is_verified": false } },
                { "pk": "1", "text": "moi", "user": { "pk": "9", "username": "me" } }
            ],
            "has_more_comments": true, "next_max_id": "{\"server_cursor\":\"x\"}",
            "has_more_headload_comments": false, "comment_count": 12, "status": "ok"
        });
        let conn = comments_connection(&v);
        assert_eq!(conn["page_info"]["end_cursor"], "max:{\"server_cursor\":\"x\"}");
        assert_eq!(conn["page_info"]["has_next_page"], true);
        assert_eq!(conn["edges"].as_array().unwrap().len(), 2);
        assert_eq!(conn["edges"][0]["node"]["text"], "Pure art");
        // Nothing older: the other way, then the end.
        let head = comments_connection(&json!({ "comments": [], "has_more_comments": false, "has_more_headload_comments": true, "next_min_id": "abc" }));
        assert_eq!(head["page_info"]["end_cursor"], "min:abc");
        let end = comments_connection(&json!({ "comments": [], "has_more_comments": false, "next_max_id": "zz" }));
        assert_eq!((end["page_info"]["end_cursor"].clone(), end["page_info"]["has_next_page"].clone()), (json!(""), json!(false)));
    }

    #[test]
    fn replies_page_by_their_cursors() {
        let v = json!({
            "child_comments": [{ "pk": "5", "text": "re", "parent_comment_id": "4", "user": { "pk": "2", "username": "x" } }],
            "has_more_head_child_comments": true, "next_min_child_cursor": "QVFh",
            "has_more_tail_child_comments": false, "next_max_child_cursor": null
        });
        let conn = replies_connection(&v);
        assert_eq!(conn["page_info"]["end_cursor"], "min:QVFh");
        assert_eq!(conn["edges"][0]["node"]["parent_comment_id"], "4");
        let tail = replies_connection(&json!({ "child_comments": [], "has_more_tail_child_comments": true, "next_max_child_cursor": "T" }));
        assert_eq!(tail["page_info"]["end_cursor"], "max:T");
        assert_eq!(replies_connection(&json!({}))["page_info"]["has_next_page"], false);
    }

    #[test]
    fn comments_remember_their_post() {
        remember_comments("111", Some(&json!([{ "pk": 9000000000000001u64, "media_id": "222_333" }, { "pk": "9000000000000002" }, { "text": "no id" }])));
        assert_eq!(media_of_comment("9000000000000001").as_deref(), Some("222"));
        assert_eq!(media_of_comment("9000000000000002").as_deref(), Some("111"));
        assert_eq!(media_of_comment("9000000000000003"), None);
    }

    #[test]
    fn likers_read_as_people() {
        let v = json!({ "users": [
            { "pk": 57083830571u64, "username": "someone", "full_name": "Some One", "profile_pic_url": "https://cdn.example/p.jpg",
              "is_verified": true, "friendship_status": { "following": true } },
            { "pk_id": "3", "id": "3", "username": "other", "followed_by_viewer": false },
            { "username": "no id" }
        ], "user_count": 3, "status": "ok" });
        let p = people_of(&v);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0], json!({ "id": "57083830571", "username": "someone", "name": "Some One", "pic": "https://cdn.example/p.jpg", "verified": true, "following": true }));
        assert_eq!((p[1]["id"].clone(), p[1]["following"].clone(), p[1]["name"].clone()), (json!("3"), json!(false), json!("")));
    }

    #[test]
    fn media_ids_are_checked() {
        assert_eq!(valid_media_id(" 123_456 ").unwrap(), "123_456");
        assert_eq!(valid_media_id("123").unwrap(), "123");
        assert!(valid_media_id("Df9h09LhePj").is_err());
        assert!(valid_media_id("1_2_3").is_err());
        assert!(valid_media_id("1_").is_err());
        assert_eq!(media_pk_of("123_456"), "123");
        assert_eq!(full_id_of_info(&json!({ "items": [{ "id": "5_6", "pk": 5 }] })).as_deref(), Some("5_6"));
        assert_eq!(full_id_of_info(&json!({ "items": [{ "pk": 5, "user": { "pk": 7 } }] })).as_deref(), Some("5_7"));
        assert_eq!(full_id_of_info(&json!({ "items": [] })), None);
    }

    #[test]
    fn the_forms_carry_the_app_s_fields() {
        let d = Device::generate();
        let like = like_body(&d, "1111", "123_456");
        assert_eq!((like["media_id"].as_str(), like["_uid"].as_str(), like["_uuid"].as_str()), (Some("123_456"), Some("1111"), Some(d.device_id.as_str())));
        assert_eq!(like["device_id"], d.android_id);
        assert_eq!(like["radio_type"], "wifi-none");
        assert!(like["feed_position"].as_str().unwrap().parse::<u8>().unwrap() <= 6);

        let c = comment_body(&d, "1111", "123", "hello", Some(18000000000000001), 1_765_600_000_000);
        assert_eq!(c["comment_text"], "hello");
        assert_eq!(c["replied_to_comment_id"], json!(18000000000000001u64));
        assert_eq!(c["idempotence_token"], c["comment_creation_key"]);
        assert!(comment_body(&d, "1111", "123", "hello", None, 0).get("replied_to_comment_id").is_none());
        // The breadcrumb: the HMAC and the data it signs, base64, one per line.
        let crumb = c["user_breadcrumb"].as_str().unwrap();
        let lines: Vec<&str> = crumb.split('\n').collect();
        assert_eq!(lines.len(), 3);
        use base64::Engine as _;
        let data = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(lines[1]).unwrap()).unwrap();
        let f: Vec<&str> = data.split(' ').collect();
        assert_eq!((f[0], f[3]), ("5", "1765600000000"));
        assert!(f[2].parse::<u64>().unwrap() >= 1);
        assert_eq!(base64::engine::general_purpose::STANDARD.decode(lines[0]).unwrap().len(), 32);

        assert_eq!(delete_comments_body(&d, &["7", "8"])["comment_ids_to_delete"], "7,8");
        assert_eq!(comment_like_body(&d)["_uuid"], d.device_id);

        let r = repost_form(&d, "5_6");
        assert!(r.contains(&("media_id", "5_6".to_string())) && r.contains(&("audience", "7".to_string())) && r.contains(&("note_style", "13".to_string())));
        assert!(unrepost_form(&d, "99").contains(&("note_id", "99".to_string())));
    }

    #[test]
    fn a_repost_s_id_is_read() {
        assert_eq!(repost_id_of(&json!({ "id": "17881913307564398", "media_id": "3884795301060104481", "status": "ok" })).as_deref(), Some("17881913307564398"));
        assert_eq!(repost_id_of(&json!({ "note": { "id": 42 } })).as_deref(), Some("42"));
        assert_eq!(repost_id_of(&json!({ "status": "ok" })), None);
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
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        if n.saved_session().is_none() {
            println!("(no saved native session: run live_login first)");
            return None;
        }
        Some(n)
    }

    /// Reads, on the session `native::tests::live_login` saved, the comments (two pages), the
    /// replies of one comment that has some, the likers, and one comment's likers of a post:
    /// `IG_SOCIAL_MEDIA` (a media pk), else the account's latest post with comments. Prints
    /// counts and whether there is a next page, never names or text. Reads only. Run with:
    ///   IG_LIVE_DIR=... [IG_SOCIAL_MEDIA=<media pk>] cargo test --lib ig::native::social::tests::live_social_read -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_social_read() {
        let Some(n) = live_native() else { return };
        let pause = || tokio::time::sleep(std::time::Duration::from_millis(1500));
        let media = match std::env::var("IG_SOCIAL_MEDIA") {
            Ok(m) => m,
            Err(_) => {
                let uid = n.my_id().unwrap();
                let feed = match n.authed_get(&format!("feed/user/{uid}/"), &[]).await {
                    Ok(f) => f,
                    Err(e) => return println!("FEED error: {e}"),
                };
                let items = feed.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
                println!("own posts on the first page: {}", items.len());
                let pick = items.iter().find(|m| m.get("comment_count").and_then(Value::as_i64).unwrap_or(0) > 0).or(items.first());
                match pick.and_then(|m| m.get("pk")).and_then(id_str) {
                    Some(pk) => pk,
                    None => return println!("(no post to read)"),
                }
            }
        };
        pause().await;
        let mut first: Option<Value> = None;
        let mut cursor = String::new();
        for page in 0..2 {
            match n.comments(&media, &cursor).await {
                Ok(c) => {
                    let edges = c["edges"].as_array().cloned().unwrap_or_default();
                    println!("comments page {page}: {} comments, next: {}", edges.len(), c["page_info"]["has_next_page"]);
                    let with_replies = edges.iter().filter(|e| e["node"]["child_comment_count"].as_i64().unwrap_or(0) > 0).count();
                    let with_likes = edges.iter().filter(|e| e["node"]["comment_like_count"].as_i64().unwrap_or(0) > 0).count();
                    println!("  with replies: {with_replies}, with likes: {with_likes}");
                    if first.is_none() {
                        first = Some(Value::Array(edges.iter().map(|e| e["node"].clone()).collect()));
                    }
                    cursor = c["page_info"]["end_cursor"].as_str().unwrap_or("").to_string();
                    if cursor.is_empty() {
                        break;
                    }
                }
                Err(e) => {
                    println!("COMMENTS error: {e}");
                    break;
                }
            }
            pause().await;
        }
        let comments = first.and_then(|v| v.as_array().cloned()).unwrap_or_default();
        if let Some(c) = comments.iter().find(|c| c["child_comment_count"].as_i64().unwrap_or(0) > 0).and_then(|c| c.get("pk")).and_then(id_str) {
            pause().await;
            match n.comment_replies(&c, "").await {
                Ok(r) => println!("replies: {} read, next: {}", r["edges"].as_array().map_or(0, Vec::len), r["page_info"]["has_next_page"]),
                Err(e) => println!("REPLIES error: {e}"),
            }
        }
        if let Some(c) = comments.iter().find(|c| c["comment_like_count"].as_i64().unwrap_or(0) > 0).and_then(|c| c.get("pk")).and_then(id_str) {
            pause().await;
            match n.comment_likers(&c).await {
                Ok(p) => println!("comment likers: {}", p.len()),
                Err(e) => println!("COMMENT LIKERS error: {e}"),
            }
        }
        pause().await;
        match n.likers(&media).await {
            Ok(p) => println!("likers: {} (following: {})", p.len(), p.iter().filter(|x| x["following"] == true).count()),
            Err(e) => println!("LIKERS error: {e}"),
        }
    }

    /// Reposts the newest post of a public account (`IG_LIVE_REPOST_USER`, by default
    /// `instagram`) and takes the repost back. Prints what each step answered. Run with:
    ///   IG_LIVE_DIR=... IG_LIVE_WRITE=self cargo test --lib ig::native::social::tests::live_repost_public -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "reposts on Instagram"]
    async fn live_repost_public() {
        if std::env::var("IG_LIVE_WRITE").as_deref() != Ok("self") {
            return println!("(set IG_LIVE_WRITE=self: this reposts on the account itself)");
        }
        let Some(n) = live_native() else { return };
        let pause = || tokio::time::sleep(std::time::Duration::from_millis(2500));
        let user = std::env::var("IG_LIVE_REPOST_USER").unwrap_or_else(|_| "instagram".into());
        let owner = match n.authed_get(&format!("users/{user}/usernameinfo/"), &[]).await {
            Ok(v) => v.pointer("/user/pk").and_then(id_str).unwrap_or_default(),
            Err(e) => return println!("OWNER error: {e}"),
        };
        pause().await;
        let feed = match n.authed_get(&format!("feed/user/{owner}/"), &[]).await {
            Ok(v) => v,
            Err(e) => return println!("FEED error: {e}"),
        };
        let Some(media) = feed.pointer("/items/0/id").and_then(id_str) else {
            return println!("FEED: no post");
        };
        println!("post found (kind {:?})", feed.pointer("/items/0/media_type"));
        pause().await;
        match n.repost(&media).await {
            Ok(id) => {
                println!("repost: ok (has id: {})", !id.is_empty());
                pause().await;
                match n.unrepost(&id).await {
                    Ok(()) => println!("unrepost: ok"),
                    Err(e) => println!("UNREPOST error: {e}"),
                }
            }
            Err(e) => println!("REPOST error: {e}"),
        }
    }

    /// Likes and unlikes a post, writes a comment and a reply to it, likes and unlikes the
    /// comment, deletes both, then reposts the post and takes the repost back, on the session
    /// `native::tests::live_login` saved. `IG_SOCIAL_WRITE_MEDIA` names the post (a media pk);
    /// it is refused unless the post is the account's own or test_account's. Prints what each
    /// step answered, never names or text. Run with:
    ///   IG_LIVE_DIR=... IG_SOCIAL_WRITE_MEDIA=<media pk> cargo test --lib ig::native::social::tests::live_social_write -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "likes, comments and reposts on Instagram"]
    async fn live_social_write() {
        let Ok(media) = std::env::var("IG_SOCIAL_WRITE_MEDIA") else {
            return println!("(set IG_SOCIAL_WRITE_MEDIA to a post of the account's own or of test_account)");
        };
        let Some(n) = live_native() else { return };
        let pause = || tokio::time::sleep(std::time::Duration::from_millis(2500));
        let uid = n.my_id().unwrap();
        let info = match n.authed_get(&format!("media/{}/info/", media_pk_of(&media)), &[]).await {
            Ok(v) => v,
            Err(e) => return println!("INFO error: {e}"),
        };
        let owner_pk = info.pointer("/items/0/user/pk").and_then(id_str).unwrap_or_default();
        let owner_name = info.pointer("/items/0/user/username").and_then(Value::as_str).unwrap_or("");
        if owner_pk != uid && owner_name != crate::ig::native::TEST_ACCOUNT {
            return println!("(refused: the post is neither the account's own nor test_account's)");
        }
        let step = |what: &str, r: R<()>| match r {
            Ok(()) => println!("{what}: ok"),
            Err(e) => println!("{what} error: {e}"),
        };
        pause().await;
        step("like", n.like_media(&media, true).await);
        pause().await;
        step("unlike", n.like_media(&media, false).await);
        pause().await;
        let c = match n.comment(&media, "Mosaik check", None).await {
            Ok(c) => c,
            Err(e) => return println!("COMMENT error: {e}"),
        };
        let cid = c.get("pk").and_then(id_str).unwrap_or_default();
        println!("comment: ok (has id: {})", !cid.is_empty());
        pause().await;
        let parent: Option<u64> = cid.parse().ok();
        let reply = n.comment(&media, "Mosaik check reply", parent).await;
        let rid = reply.as_ref().ok().and_then(|r| r.get("pk")).and_then(id_str).unwrap_or_default();
        println!("reply: {}", if reply.is_ok() { "ok" } else { "error" });
        pause().await;
        match n.comment_replies(&cid, "").await {
            Ok(r) => println!("replies read: {}", r["edges"].as_array().map_or(0, Vec::len)),
            Err(e) => println!("REPLIES error: {e}"),
        }
        pause().await;
        step("comment like", n.like_comment(&cid, true).await);
        pause().await;
        match n.comment_likers(&cid).await {
            Ok(p) => println!("comment likers: {}", p.len()),
            Err(e) => println!("COMMENT LIKERS error: {e}"),
        }
        pause().await;
        step("comment unlike", n.like_comment(&cid, false).await);
        if !rid.is_empty() {
            pause().await;
            step("delete reply", n.delete_comment(&media, &rid).await);
        }
        pause().await;
        step("delete comment", n.delete_comment(&media, &cid).await);
        pause().await;
        match n.repost(&media).await {
            Ok(id) => {
                println!("repost: ok");
                pause().await;
                step("unrepost", n.unrepost(&id).await);
            }
            Err(e) => println!("REPOST error: {e}"),
        }
    }
}
