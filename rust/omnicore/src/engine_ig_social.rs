// What one does with an Instagram post or reel besides looking at it: the Reels feed to
// scroll, likes, comments (read, replies, likes, written, deleted) and reposts. Each call is
// the one instagram.com makes (captured 29 Nov 2026 on the lab account), with the same
// variables, so it reads to Instagram as the website. An account logged in as the Android app
// has no web session: it makes the app's own calls instead (ig/native/social.rs), whose
// answers are read into the same JSON.

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::engine_ig::media_page;
use crate::ig;

type R<T> = Result<T, EngineError>;

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// A media's pk from what the app has: "<pk>", "<pk>_<owner>" (the shortcode is read by
/// `instagram_media` first).
fn pk_of(media_id: &str) -> R<String> {
    let pk = media_id.trim().split('_').next().unwrap_or("").to_string();
    if pk.is_empty() || !pk.chars().all(|c| c.is_ascii_digit()) {
        return Err(EngineError::msg("no media"));
    }
    Ok(pk)
}

/// A carousel photo cropped in its middle to [ratio] (width / height), at most 1080 wide.
fn carousel_crop(img: image::DynamicImage, ratio: f64) -> image::DynamicImage {
    let (w, h) = (img.width() as f64, img.height() as f64);
    let (cw, ch) = if w / h > ratio { ((h * ratio).round(), h) } else { (w, (w / ratio).round()) };
    let (cw, ch) = (cw.max(1.0) as u32, ch.max(1.0) as u32);
    let img = img.crop_imm((img.width() - cw) / 2, (img.height() - ch) / 2, cw, ch);
    if cw > 1080 { img.resize_exact(1080, (1080.0 / ratio).round() as u32, image::imageops::FilterType::Lanczos3) } else { img }
}

fn comment_id(id: &str) -> R<String> {
    let id = id.trim().to_string();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return Err(EngineError::msg("no comment"));
    }
    Ok(id)
}

/// The relay switches the website sends with its comment queries.
fn comment_flags(v: &mut Value) {
    for (k, b) in [
        ("__relay_internal__pv__PolarisIsMobileWebrelayprovider", false),
        ("__relay_internal__pv__PolarisLikedByAuthorBadgeEnabledrelayprovider", false),
        ("__relay_internal__pv__PolarisIsLoggedInrelayprovider", true),
        ("__relay_internal__pv__PolarisThreadsStyleCommentsEnabledrelayprovider", false),
        ("__relay_internal__pv__PolarisPinnedCommentsEnabledrelayprovider", false),
    ] {
        v[k] = json!(b);
    }
}

/// One comment as the app shows it: who, what, when (ms), likes, replies.
pub(crate) fn comment_out(n: &Value, me: &str) -> Value {
    let u = n.get("user").cloned().unwrap_or(Value::Null);
    let mut id = s(n, "pk");
    if id.is_empty() {
        id = s(n, "id");
    }
    let user_id = s(&u, "pk");
    let mut c = json!({
        "id": id,
        "user": s(&u, "username"),
        "user_id": user_id,
        "pic": s(&u, "profile_pic_url"),
        "verified": u.get("is_verified").and_then(Value::as_bool).unwrap_or(false),
        "text": s(n, "text"),
        "ts": n.get("created_at").and_then(Value::as_i64).unwrap_or(0) * 1000,
        "likes": n.get("comment_like_count").and_then(Value::as_i64).unwrap_or(0),
        "liked": n.get("has_liked_comment").and_then(Value::as_bool).unwrap_or(false),
        "replies": n.get("child_comment_count").and_then(Value::as_i64).unwrap_or(0),
        "parent": s(n, "parent_comment_id"),
        "pinned": n.get("is_pinned").and_then(Value::as_bool).unwrap_or(false),
        "mine": !me.is_empty() && user_id == me,
    });
    // A GIF comment has no words.
    if let Some(g) = n.pointer("/giphy_media_info/first_party_cdn_proxied_images/fixed_height/url").and_then(Value::as_str) {
        c["gif"] = json!(g);
    }
    c
}

/// A page of a comment connection: `{comments, next}`, next empty at the end.
fn comment_page(conn: &Value, me: &str) -> Value {
    let comments: Vec<Value> = conn
        .pointer("/edges")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| e.get("node"))
        .map(|n| comment_out(n, me))
        .filter(|c| c["id"] != "")
        .collect();
    let cursor = conn.pointer("/page_info/end_cursor").and_then(Value::as_str).unwrap_or("");
    let more = conn.pointer("/page_info/has_next_page").and_then(Value::as_bool).unwrap_or(false);
    json!({ "comments": comments, "next": if more { cursor } else { "" } })
}

/// Where the ID of an account's repost of a media is kept ("ig.repost.<pk>" for the first
/// account, as before; "ig#2.repost.<pk>" for the next).
fn repost_key(ig: &ig::Ig, pk: &str) -> String {
    ig.skey(&format!("repost.{pk}"))
}

/// The reels shown lately, by account (its setting key), which the website sends back so the
/// feed doesn't repeat them: one account's viewing is never sent with another's requests.
fn seen_reels() -> &'static std::sync::Mutex<std::collections::HashMap<String, std::collections::VecDeque<String>>> {
    static SEEN: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, std::collections::VecDeque<String>>>> = std::sync::OnceLock::new();
    SEEN.get_or_init(Default::default)
}

#[uniffi::export]
impl Engine {
    /// The Reels feed, as on instagram.com/reels: `{posts, next}` like a profile's posts, ten
    /// at a time. [next] is the cursor of the previous page (empty for the first).
    pub fn instagram_reels_feed(&self, login_id: String, next: String) -> R<String> {
        let ig = self.ig.of(&login_id);
        let account = ig.skey("reels");
        let seen: Vec<Value> = seen_reels().lock().unwrap_or_else(|e| e.into_inner()).get(&account).into_iter().flatten().map(|id| json!({ "id": id })).collect();
        let seen = Value::Array(seen).to_string();
        let asker = ig.clone();
        let mut page = self.rt.block_on(async move {
            let mut after = next;
            // A page that was only ads (left out) is followed by the next one, at most twice:
            // the app would otherwise take the empty page for the end.
            for _ in 0..3 {
                if asker.native_api().is_some() {
                    let page = media_page(&asker.native_reels(&after).await?);
                    after = page["next"].as_str().unwrap_or("").to_string();
                    if page["posts"].as_array().is_some_and(|p| !p.is_empty()) || after.is_empty() {
                        return Ok::<_, EngineError>(page);
                    }
                    tokio::time::sleep(crate::client_id::jitter(std::time::Duration::from_millis(600), 0.3)).await;
                    continue;
                }
                let vars = json!({
                    "after": if after.is_empty() { Value::Null } else { json!(after) },
                    "before": null,
                    "data": { "container_module": "clips_tab_desktop_page", "seen_reels": seen },
                    "first": 10,
                    "last": null,
                    "__relay_internal__pv__PolarisReelsRecoDebugOverlayEnabledrelayprovider": false,
                    "__relay_internal__pv__PolarisThreadsStyleCommentsEnabledrelayprovider": false,
                    "__relay_internal__pv__PolarisShortDramaEnabledrelayprovider": true,
                });
                let v = asker.graphql(ig::DOC_CLIPS_FEED, vars).await?;
                let page = media_page(v.get("xdt_api__v1__clips__home__connection_v2").unwrap_or(&Value::Null));
                after = page["next"].as_str().unwrap_or("").to_string();
                if page["posts"].as_array().is_some_and(|p| !p.is_empty()) || after.is_empty() {
                    return Ok::<_, EngineError>(page);
                }
                tokio::time::sleep(crate::client_id::jitter(std::time::Duration::from_millis(600), 0.3)).await;
            }
            Ok(json!({ "posts": [], "next": after }))
        })?;
        for p in page["posts"].as_array_mut().into_iter().flatten() {
            if let Some(r) = p["id"].as_str().and_then(|pk| self.ig_reposted(&ig, pk)) {
                p["repost_id"] = json!(r);
            }
        }
        {
            let mut all = seen_reels().lock().unwrap_or_else(|e| e.into_inner());
            let seen = all.entry(account).or_default();
            for p in page["posts"].as_array().into_iter().flatten() {
                if let Some(id) = p["id"].as_str() {
                    seen.push_back(id.to_string());
                }
            }
            while seen.len() > 30 {
                seen.pop_front();
            }
        }
        Ok(page.to_string())
    }

    /// Likes (or unlikes) a post or reel.
    pub fn instagram_like_media(&self, login_id: String, media_id: String, like: bool) -> R<()> {
        let ig = self.ig.of_room(&login_id);
        let pk = pk_of(&media_id)?;
        if let Some(n) = ig.native_api() {
            return self.rt.block_on(async move { n.like_media(&pk, like).await });
        }
        let actor = self.ig_own_fbid(&ig)?;
        let doc = if like { ig::DOC_MEDIA_LIKE } else { ig::DOC_MEDIA_UNLIKE };
        let vars = json!({ "input": { "actor_id": actor, "client_mutation_id": "1", "container_module": "single_post", "media_id": pk } });
        self.rt.block_on(async move { ig.graphql(doc, vars).await }).map(|_| ())
    }

    /// A post's comments, most popular first, ten or so at a time: `{comments, next}`. Each
    /// comment: id, user, user_id, pic, verified, text, ts, likes, liked, replies (how many),
    /// parent, pinned, mine (written by this account), gif.
    pub fn instagram_comments(&self, login_id: String, media_id: String, next: String) -> R<String> {
        let ig = self.ig.of(&login_id);
        let pk = pk_of(&media_id)?;
        let me = ig.me().unwrap_or_default();
        if let Some(n) = ig.native_api() {
            let conn = self.rt.block_on(async move { n.comments(&pk, &next).await })?;
            return Ok(comment_page(&conn, &me).to_string());
        }
        let (doc, mut vars) = if next.is_empty() {
            (ig::DOC_COMMENTS, json!({ "media_id": pk }))
        } else {
            (
                ig::DOC_COMMENTS_PAGE,
                json!({ "after": next, "first": 10, "is_mobile_web": false, "liked_by_author_badge_enabled": false, "media_id": pk, "sort_order": "popular" }),
            )
        };
        comment_flags(&mut vars);
        let v = self.rt.block_on(async move { ig.graphql(doc, vars).await })?;
        Ok(comment_page(v.pointer("/comments_media/comments_connection").unwrap_or(&Value::Null), &me).to_string())
    }

    /// The replies to a comment: `{comments, next}`, same fields.
    pub fn instagram_comment_replies(&self, login_id: String, comment_id: String, next: String) -> R<String> {
        let ig = self.ig.of(&login_id);
        let id = self::comment_id(&comment_id)?;
        let me = ig.me().unwrap_or_default();
        if let Some(n) = ig.native_api() {
            let conn = self.rt.block_on(async move { n.comment_replies(&id, &next).await })?;
            return Ok(comment_page(&conn, &me).to_string());
        }
        let mut vars = json!({
            "after": if next.is_empty() { Value::Null } else { json!(next) },
            "before": null, "parent_comment_id": id, "first": null, "last": null,
        });
        comment_flags(&mut vars);
        vars.as_object_mut().map(|o| o.remove("__relay_internal__pv__PolarisIsMobileWebrelayprovider"));
        let v = self.rt.block_on(async move { ig.graphql(ig::DOC_CHILD_COMMENTS, vars).await })?;
        Ok(comment_page(v.pointer("/fetch__XIGComment/child_comments_connection").unwrap_or(&Value::Null), &me).to_string())
    }

    /// Writes a comment on a post, or a reply to one of its comments ([reply_to] its ID);
    /// returns the new comment (same fields as `instagram_comments`).
    pub fn instagram_comment(&self, login_id: String, media_id: String, text: String, reply_to: String) -> R<String> {
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err(EngineError::msg("empty comment"));
        }
        let ig = self.ig.of_room(&login_id);
        let pk = pk_of(&media_id)?;
        let me = ig.me().unwrap_or_default();
        // A number, as the website and the app send it.
        let parent: Option<u64> = match reply_to.trim() {
            "" => None,
            r => Some(comment_id(r)?.parse().map_err(|_| EngineError::msg("no comment"))?),
        };
        let c = if let Some(n) = ig.native_api() {
            self.rt.block_on(async move { n.comment(&pk, &text, parent).await })?
        } else {
            let mut data = json!({ "comment_text": text, "media_id": pk });
            if let Some(parent) = parent {
                data["replied_to_comment_id"] = json!(parent);
            }
            let vars = json!({ "data": data, "root_connections": [] });
            let v = self.rt.block_on(async move { ig.graphql(ig::DOC_COMMENT_SUBMIT, vars).await })?;
            v.pointer("/xig_comment_create/comment").filter(|c| c.is_object()).cloned().ok_or_else(|| {
                let why = v.pointer("/xig_comment_create/message").and_then(Value::as_str).unwrap_or("Instagram did not take the comment");
                EngineError::msg(why)
            })?
        };
        let mut out = comment_out(&c, &me);
        out["mine"] = json!(true);
        if !reply_to.trim().is_empty() {
            out["parent"] = json!(reply_to.trim());
        }
        Ok(out.to_string())
    }

    /// Deletes a comment this account wrote (or one on its own post).
    pub fn instagram_delete_comment(&self, login_id: String, media_id: String, comment_id: String) -> R<()> {
        let ig = self.ig.of_room(&login_id);
        let pk = pk_of(&media_id)?;
        let id = self::comment_id(&comment_id)?;
        if let Some(n) = ig.native_api() {
            return self.rt.block_on(async move { n.delete_comment(&pk, &id).await });
        }
        let actor = self.ig_own_fbid(&ig)?;
        let vars = json!({ "input": { "actor_id": actor, "client_mutation_id": "1", "comment_id": id, "media_id": pk } });
        self.rt.block_on(async move { ig.graphql(ig::DOC_COMMENT_DELETE, vars).await }).map(|_| ())
    }

    /// Likes (or unlikes) a comment.
    pub fn instagram_like_comment(&self, login_id: String, comment_id: String, like: bool) -> R<()> {
        let ig = self.ig.of_room(&login_id);
        let id = self::comment_id(&comment_id)?;
        if let Some(n) = ig.native_api() {
            return self.rt.block_on(async move { n.like_comment(&id, like).await });
        }
        let actor = self.ig_own_fbid(&ig)?;
        let doc = if like { ig::DOC_COMMENT_LIKE } else { ig::DOC_COMMENT_UNLIKE };
        let vars = json!({ "input": { "actor_id": actor, "client_mutation_id": "1", "comment_id": id } });
        self.rt.block_on(async move { ig.graphql(doc, vars).await }).map(|_| ())
    }

    /// Reposts a post or reel to this account's followers, as the website's repost button
    /// does; returns the repost's ID, which `instagram_unrepost` takes.
    pub fn instagram_repost(&self, login_id: String, media_id: String) -> R<String> {
        let ig = self.ig.of_room(&login_id);
        let pk = pk_of(&media_id)?;
        let key = repost_key(&ig, &pk);
        let id = if let Some(n) = ig.native_api() {
            // The app's call takes the media's full ID ("<pk>_<owner>"): as given, else looked up.
            let media = media_id.trim().to_string();
            self.rt.block_on(async move { n.repost(&media).await })?
        } else {
            let actor = self.ig_own_fbid(&ig)?;
            let vars = json!({ "input": { "actor_id": actor, "client_mutation_id": "1", "audience": 7, "media_id": pk, "note_style": 13, "text": "" } });
            let v = self.rt.block_on(async move { ig.graphql(ig::DOC_REPOST, vars).await })?;
            v.pointer("/xdt_create_media_note_v2/id").map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).unwrap_or_default()
        };
        if id.is_empty() || id == "null" {
            return Err(EngineError::msg("Instagram did not take the repost"));
        }
        self.inbox.set_setting(&key, &id);
        Ok(id)
    }

    /// Takes a repost back: by the ID `instagram_repost` gave, or by the media reposted.
    pub fn instagram_unrepost(&self, login_id: String, media_id: String, repost_id: String) -> R<()> {
        let ig = self.ig.of_room(&login_id);
        let key = pk_of(&media_id).ok().map(|pk| repost_key(&ig, &pk));
        let id = Some(repost_id.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| key.as_ref().and_then(|k| self.inbox.setting(k)).filter(|s| !s.is_empty()))
            .ok_or_else(|| EngineError::msg("no repost"))?;
        if let Some(n) = ig.native_api() {
            self.rt.block_on(async move { n.unrepost(&id).await })?;
        } else {
            let actor = self.ig_own_fbid(&ig)?;
            let vars = json!({ "input": { "actor_id": actor, "client_mutation_id": "1", "note_id": id } });
            self.rt.block_on(async move { ig.graphql(ig::DOC_UNREPOST, vars).await })?;
        }
        if let Some(k) = key {
            self.inbox.set_setting(&k, "");
        }
        Ok(())
    }
}

#[uniffi::export]
impl Engine {
    /// A sound's page, as in the app when one taps the song or audio under a reel: the
    /// sound (`music`, as on a post) and the reels made with it, `{music, count, posts,
    /// next}`. [id] and [asset_id] are a post's `music.id` and `music.asset_id`.
    pub fn instagram_audio(&self, login_id: String, id: String, asset_id: String, next: String) -> R<String> {
        let ig = self.ig.of(&login_id);
        if id.trim().is_empty() || !id.trim().chars().all(|c| c.is_ascii_digit()) {
            return Err(EngineError::msg("no sound"));
        }
        let (id, asset) = (id.trim().to_string(), asset_id.trim().to_string());
        let v = self.rt.block_on(async move { ig.clips_music(&id, &asset, &next).await })?;
        let posts: Vec<Value> = v.get("items").and_then(Value::as_array).into_iter().flatten().filter(|n| !crate::engine_ig::is_ad(n)).map(crate::engine_ig::media_out).filter(|p| p["id"] != "").collect();
        let music = v.get("metadata").map(|m| {
            // The page's own description of the sound, read like a reel's.
            crate::engine_ig::music_out(&json!({ "clips_metadata": m })).unwrap_or(Value::Null)
        }).unwrap_or(Value::Null);
        let more = v.pointer("/paging_info/more_available").and_then(Value::as_bool).unwrap_or(false);
        let next = if more { s(v.get("paging_info").unwrap_or(&Value::Null), "max_id") } else { String::new() };
        let count = v.pointer("/media_count/clips_count").and_then(Value::as_i64).unwrap_or(0);
        Ok(json!({ "music": music, "count": count, "formatted_count": s(&v, "formatted_media_count"), "posts": posts, "next": next }).to_string())
    }

    /// Publishes a photo (JPEG, PNG or WebP) as a post with its caption; returns its ID.
    pub fn instagram_post_photo(&self, login_id: String, path: String, caption: String) -> R<String> {
        let img = image::open(&path).map_err(|_| EngineError::msg("a post must be a photo (JPEG, PNG or WebP)"))?;
        // Instagram takes 4:5 to 1.91:1 at most 1440 wide; the app crops before, this only sizes.
        let img = if img.width() > 1440 { img.resize(1440, 1440 * img.height() / img.width(), image::imageops::FilterType::Lanczos3) } else { img };
        let (w, h) = (img.width(), img.height());
        let mut jpeg = Vec::new();
        img.to_rgb8().write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).map_err(|e| EngineError::msg(e.to_string()))?;
        let ig = self.ig.of_room(&login_id);
        self.rt.block_on(async move { ig.post_photo(jpeg, w, h, &caption).await })
    }

    /// Publishes 2 to 20 photos (JPEG, PNG or WebP; [paths_json] a JSON list of their paths,
    /// in order) as one carousel post with its caption; returns its ID. Each photo is cropped
    /// in its middle to the first one's shape (kept between 4:5 and 1.91:1), as Instagram's
    /// carousels have one shape.
    pub fn instagram_post_carousel(&self, login_id: String, paths_json: String, caption: String) -> R<String> {
        let paths: Vec<String> = serde_json::from_str(&paths_json).map_err(|_| EngineError::msg("bad list of photos"))?;
        if !(2..=20).contains(&paths.len()) {
            return Err(EngineError::msg("a carousel has 2 to 20 photos"));
        }
        let mut ratio = 0f64;
        let mut photos = Vec::new();
        for p in &paths {
            // By its content: a photo picked on the phone may have any name.
            let img = image::ImageReader::open(p).and_then(|r| r.with_guessed_format()).ok().and_then(|r| r.decode().ok());
            let img = img.ok_or_else(|| EngineError::msg("a post must be a photo (JPEG, PNG or WebP)"))?;
            if ratio == 0.0 {
                ratio = (img.width() as f64 / img.height().max(1) as f64).clamp(0.8, 1.91);
            }
            let img = carousel_crop(img, ratio);
            let (w, h) = (img.width(), img.height());
            let mut jpeg = Vec::new();
            img.to_rgb8().write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).map_err(|e| EngineError::msg(e.to_string()))?;
            photos.push((jpeg, w, h));
        }
        let ig = self.ig.of_room(&login_id);
        self.rt.block_on(async move { ig.post_carousel(photos, &caption).await })
    }

    /// Who liked a post or reel: `[{id, username, name, pic, verified, following}]`, the page
    /// Instagram shows under its likes (up to about a hundred; empty when the author hides them).
    pub fn instagram_likers(&self, login_id: String, media_id: String) -> R<String> {
        let ig = self.ig.of(&login_id);
        let pk = pk_of(&media_id)?;
        if let Some(n) = ig.native_api() {
            let people = self.rt.block_on(async move { n.likers(&pk).await })?;
            return Ok(Value::Array(people).to_string());
        }
        let v = self.rt.block_on(async move { ig.graphql(ig::DOC_LIKERS, json!({ "media_id": pk, "show_story_rings": false })).await })?;
        let out: Vec<Value> = v
            .pointer("/fetch__XDTMediaDict/likers_connection/edges")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|e| e.get("node"))
            .map(|n| {
                json!({
                    "id": if s(n, "pk").is_empty() { s(n, "id") } else { s(n, "pk") },
                    "username": s(n, "username"), "name": s(n, "full_name"), "pic": s(n, "profile_pic_url"),
                    "verified": n.get("is_verified").and_then(Value::as_bool).unwrap_or(false),
                    "following": n.pointer("/friendship_status/following").and_then(Value::as_bool).unwrap_or(false),
                })
            })
            .collect();
        Ok(Value::Array(out).to_string())
    }

    /// Who liked a comment, a page at a time: `{people, next}`, each person as in
    /// `instagram_likers`; [next] is the cursor of the page before ("" for the first).
    pub fn instagram_comment_likers(&self, login_id: String, comment_id: String, next: String) -> R<String> {
        let ig = self.ig.of(&login_id);
        let id = self::comment_id(&comment_id)?;
        let (people, next) = self.rt.block_on(async move { ig.comment_likers(&id, &next).await })?;
        Ok(json!({ "people": people, "next": next }).to_string())
    }

    /// Publishes a photo story mentioning people (`[{user_id, x, y, width, height}]`, where the
    /// picture shows their name, in fractions of it): they are told, and their name opens their
    /// profile, as with the app's mention sticker. A story the user was mentioned in is added to
    /// their own story this way (the app draws the picture: the story, its author's name).
    pub fn instagram_post_story_mentioning(&self, login_id: String, path: String, mentions_json: String) -> R<String> {
        let list: Vec<Value> = serde_json::from_str(&mentions_json).map_err(|_| EngineError::msg("bad mentions"))?;
        let models: Vec<Value> = list
            .iter()
            .filter(|m| !s(m, "user_id").is_empty())
            .map(|m| {
                let f = |k: &str, d: f64| m.get(k).and_then(Value::as_f64).unwrap_or(d);
                json!({ "x": f("x", 0.5), "y": f("y", 0.5), "z": 0, "width": f("width", 0.5), "height": f("height", 0.08), "rotation": 0.0,
                        "type": "mention", "user_id": s(m, "user_id"), "is_sticker": false, "display_type": "mention_username" })
            })
            .collect();
        let extra = if models.is_empty() { json!({}) } else { json!({ "reel_mentions": Value::Array(models.clone()).to_string(), "tap_models": Value::Array(models).to_string() }) };
        let out: Value = serde_json::from_str(&self.instagram_post_story_raw(login_id, path, extra.to_string())?).unwrap_or(Value::Null);
        Ok(out["id"].as_str().unwrap_or("").to_string())
    }

    /// Publishes a photo story with more of the app's configure fields, given as a JSON object
    /// of strings (`reel_mentions`, `tap_models`, `reshared_media_id`…): the lab's way to try
    /// what Instagram's app sends. Returns the story's media as Instagram gave it back.
    pub fn instagram_post_story_raw(&self, login_id: String, path: String, extra_json: String) -> R<String> {
        let img = image::open(&path).map_err(|_| EngineError::msg("a story must be a photo (JPEG, PNG or WebP)"))?;
        let (w, h) = (img.width(), img.height());
        let mut jpeg = std::io::Cursor::new(Vec::new());
        img.to_rgb8().write_to(&mut jpeg, image::ImageFormat::Jpeg).map_err(|e| EngineError::msg(e.to_string()))?;
        let extra: serde_json::Map<String, Value> = serde_json::from_str(&extra_json).map_err(|_| EngineError::msg("bad fields"))?;
        let fields: Vec<(String, String)> = extra.into_iter().map(|(k, v)| { let v = v.as_str().map(String::from).unwrap_or_else(|| v.to_string()); (k, v) }).collect();
        let ig = self.ig.of_room(&login_id);
        let (pk, media) = self.rt.block_on(async move { ig.post_story_with(jpeg.into_inner(), w, h, fields).await })?;
        Ok(json!({ "id": pk, "media": media }).to_string())
    }

    /// Publishes a video (MP4, H.264/AAC) as a reel, or as a story with [story]; [cover] is a
    /// JPEG of its first picture, [w]×[h] its size and [duration_ms] its length. Returns its ID.
    pub fn instagram_post_video(&self, login_id: String, path: String, cover: String, w: u32, h: u32, duration_ms: u64, caption: String, story: bool) -> R<String> {
        let mp4 = std::fs::read(&path).map_err(|_| EngineError::msg("the video can't be read"))?;
        let cover = std::fs::read(&cover).map_err(|_| EngineError::msg("the video's picture can't be read"))?;
        if w == 0 || h == 0 || duration_ms == 0 {
            return Err(EngineError::msg("the video's size and length are needed"));
        }
        let ig = self.ig.of_room(&login_id);
        self.rt.block_on(async move {
            if story { ig.post_video_story(mp4, cover, w, h, duration_ms).await } else { ig.post_reel(mp4, cover, w, h, duration_ms, &caption).await }
        })
    }

    /// Deletes one of this account's posts or reels.
    pub fn instagram_delete_post(&self, login_id: String, media_id: String) -> R<()> {
        let ig = self.ig.of_room(&login_id);
        let id = media_id.trim().to_string();
        if id.is_empty() {
            return Err(EngineError::msg("no media"));
        }
        if let Some(n) = ig.native_api() {
            return self.rt.block_on(async move { n.delete_media(&id).await });
        }
        self.rt.block_on(async move { ig.delete_media(&id).await })
    }
}

impl Engine {
    /// Whether this account reposted the media (from Mosaik: Instagram's answers don't say).
    pub(crate) fn ig_reposted(&self, ig: &ig::Ig, pk: &str) -> Option<String> {
        self.inbox.setting(&repost_key(ig, pk)).filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_of_a_page() {
        // Shaped like PolarisPostCommentsPaginationQuery's answer (29 Nov 2026).
        let v = json!({ "comments_media": { "comments_connection": {
            "edges": [
                { "node": { "pk": "18201299050387986", "created_at": 1795192843, "has_liked_comment": true, "child_comment_count": 3,
                    "parent_comment_id": null, "text": "Pure art", "comment_like_count": 3, "is_pinned": null,
                    "user": { "pk": "57083830571", "username": "someone", "profile_pic_url": "https://cdn.example/p.jpg", "is_verified": false } } },
                { "node": { "pk": "1", "text": "moi", "user": { "pk": "9", "username": "me" } } }
            ],
            "page_info": { "end_cursor": "{\"bifilter_token\":\"x\"}", "has_next_page": true } } } });
        let page = comment_page(v.pointer("/comments_media/comments_connection").unwrap(), "9");
        assert_eq!(page["next"], "{\"bifilter_token\":\"x\"}");
        let c = &page["comments"];
        assert_eq!(c[0]["id"], "18201299050387986");
        assert_eq!(c[0]["user"], "someone");
        assert_eq!(c[0]["ts"], 1795192843000i64);
        assert_eq!(c[0]["liked"], true);
        assert_eq!(c[0]["replies"], 3);
        assert_eq!(c[0]["parent"], "");
        assert_eq!(c[0]["mine"], false);
        assert_eq!(c[1]["mine"], true);
        // The last page says so.
        let end = comment_page(&json!({ "edges": [], "page_info": { "end_cursor": "z", "has_next_page": false } }), "");
        assert_eq!(end["next"], "");
    }

    #[test]
    fn media_ids() {
        assert_eq!(pk_of("4034529615833064419_27396045986").unwrap(), "4034529615833064419");
        assert!(pk_of("Df9h09LhePj").is_err());
        assert!(comment_id("12a").is_err());
    }

    #[test]
    fn carousel_photos_take_the_first_shape() {
        let tall = image::DynamicImage::new_rgb8(720, 1280);
        let c = carousel_crop(tall, 1.0);
        assert_eq!((c.width(), c.height()), (720, 720));
        let wide = image::DynamicImage::new_rgb8(2000, 1000);
        let c = carousel_crop(wide, 0.8);
        assert_eq!((c.width(), c.height()), (800, 1000));
        let big = image::DynamicImage::new_rgb8(3000, 3000);
        let c = carousel_crop(big, 1.0);
        assert_eq!((c.width(), c.height()), (1080, 1080));
    }
}
