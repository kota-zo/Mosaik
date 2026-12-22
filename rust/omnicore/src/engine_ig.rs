// The parts of instagram.com the app shows besides messages: stories, notes, profiles,
// followers, posts, highlights, message and follow requests, pinned messages. Same JSON as
// the app has always read.

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::ig::{self, best_candidate, user_out};

type R<T> = Result<T, EngineError>;

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// A time Instagram gives in seconds, as a number, a float or a string (0 when absent).
fn secs(v: &Value, k: &str) -> i64 {
    match v.get(k) {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::String(t)) => t.parse::<f64>().map(|f| f as i64).unwrap_or(0),
        _ => 0,
    }
}

/// The newest story of a tray entry or a reel: `latest_reel_media`, else its newest item.
fn reel_latest(reel: &Value) -> i64 {
    let latest = secs(reel, "latest_reel_media");
    if latest > 0 {
        return latest;
    }
    reel.get("items").and_then(Value::as_array).map_or(0, |items| items.iter().map(|it| secs(it, "taken_at")).max().unwrap_or(0))
}

/// Whether Instagram has the whole reel seen by this account: its `seen` (the time of the
/// newest story seen, 0 when none) reaches the newest story. A reel with no known story is not
/// taken as seen.
fn reel_seen_whole(reel: &Value) -> bool {
    let latest = reel_latest(reel);
    latest > 0 && secs(reel, "seen") >= latest
}

/// Whether Instagram has this story seen: taken no later than the reel's `seen`.
fn item_seen(reel_seen: i64, taken_at: i64) -> bool {
    reel_seen > 0 && taken_at > 0 && taken_at <= reel_seen
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

fn candidates(v: &Value, path: &str) -> Vec<Value> {
    v.pointer(path).and_then(Value::as_array).cloned().unwrap_or_default()
}

/// Version of a picture for a grid tile: the smallest one at least [min] px wide with the
/// picture's own proportions (Instagram also lists square crops, which would show cut).
fn thumb_candidate(list: &[Value], min: i64) -> String {
    let dims = |c: &Value| (c.get("width").and_then(Value::as_i64).unwrap_or(0), c.get("height").and_then(Value::as_i64).unwrap_or(0));
    let Some((w0, h0)) = list.iter().map(dims).max_by_key(|d| d.0 * d.1).filter(|d| d.0 > 0 && d.1 > 0) else {
        return best_candidate(list);
    };
    let ratio = w0 as f64 / h0 as f64;
    list.iter()
        .filter(|c| {
            let (w, h) = dims(c);
            w >= min && h > 0 && ((w as f64 / h as f64) - ratio).abs() < 0.03
        })
        .min_by_key(|c| dims(c).0)
        .and_then(|c| c.get("url").and_then(Value::as_str))
        .map(String::from)
        .unwrap_or_else(|| best_candidate(list))
}

/// One photo or video: kind, picture, video, and its size (so the app keeps its place
/// before it loads).
fn media_item(n: &Value) -> Value {
    let images = candidates(n, "/image_versions2/candidates");
    let videos = candidates(n, "/video_versions");
    let first = images.first().cloned().unwrap_or(Value::Null);
    let dim = |k: &str, alt: &str| n.get(k).and_then(Value::as_i64).filter(|v| *v > 0).or_else(|| first.get(alt).and_then(Value::as_i64)).unwrap_or(0);
    let mut m = json!({ "kind": "image", "image": best_candidate(&images), "thumb": thumb_candidate(&images, 360),
                        "w": dim("original_width", "width"), "h": dim("original_height", "height") });
    if n.get("media_type").and_then(Value::as_i64) == Some(2) && !videos.is_empty() {
        m["kind"] = json!("video");
        m["video"] = json!(best_candidate(&videos));
    }
    m
}

fn first_of(v: &[String]) -> String {
    v.iter().find(|c| !c.is_empty()).cloned().unwrap_or_default()
}

/// The sound of a reel, post or story, as Instagram's apps show it under the author: a song
/// (music_asset_info: title, artist, cover, the audio) or someone's original audio (whose,
/// and its audio). `id` opens its page of reels (`instagram_audio`), with `asset_id` for an
/// original audio. Reels say it in clips_metadata, posts in music_metadata, stories in
/// their music sticker.
pub(crate) fn music_out(n: &Value) -> Option<Value> {
    let song = n.pointer("/clips_metadata/music_info/music_asset_info")
        .or_else(|| n.pointer("/music_metadata/music_info/music_asset_info"))
        .or_else(|| n.pointer("/story_music_stickers/0/music_asset_info"))
        .filter(|m| m.is_object());
    if let Some(m) = song {
        let id = s(m, "audio_cluster_id");
        let id = if id.is_empty() { s(m, "id") } else { id };
        let title = s(m, "title");
        if title.is_empty() && id.is_empty() {
            return None;
        }
        // Where the song starts and how long it plays (a story's music sticker plays a part).
        let used = ["/clips_metadata/music_info/music_consumption_info", "/music_metadata/music_info/music_consumption_info", "/story_music_stickers/0/music_consumption_info"]
            .iter().find_map(|p| n.pointer(p)).cloned().unwrap_or(Value::Null);
        return Some(json!({
            "start_ms": used.get("audio_asset_start_time_in_ms").and_then(Value::as_i64).unwrap_or(0),
            "snippet_ms": used.get("overlap_duration_in_ms").and_then(Value::as_i64).unwrap_or(0),
            "id": id, "asset_id": "", "title": title, "artist": s(m, "display_artist"),
            "cover": first_of(&[s(m, "cover_artwork_thumbnail_uri"), s(m, "cover_artwork_uri")]),
            "audio": first_of(&[s(m, "progressive_download_url"), s(m, "fast_start_progressive_download_url")]),
            "duration_ms": m.get("duration_in_ms").and_then(Value::as_i64).unwrap_or(0),
            "explicit": m.get("is_explicit").and_then(Value::as_bool).unwrap_or(false),
            "original": false,
        }));
    }
    let o = n.pointer("/clips_metadata/original_sound_info").filter(|o| o.is_object())?;
    let asset = s(o, "audio_asset_id");
    if asset.is_empty() {
        return None;
    }
    let artist = o.get("ig_artist").cloned().unwrap_or(Value::Null);
    Some(json!({
        "id": asset, "asset_id": asset, "title": s(o, "original_audio_title"), "artist": s(&artist, "username"),
        "cover": s(&artist, "profile_pic_url"), "audio": s(o, "progressive_download_url"),
        "duration_ms": o.get("duration_in_ms").and_then(Value::as_i64).unwrap_or(0),
        "explicit": o.get("is_explicit").and_then(Value::as_bool).unwrap_or(false),
        "original": true,
    }))
}

/// A post, reel or tagged photo as the app lists it. Reels and tagged answers wrap the media
/// in the node ("node.media"); the posts tab gives it directly.
pub(crate) fn media_out(node: &Value) -> Value {
    let n = node.get("media").filter(|m| m.is_object()).unwrap_or(node);
    let mut p = media_item(n);
    let code = s(n, "code");
    let mut id = s(n, "pk");
    if id.is_empty() {
        id = s(n, "id").split('_').next().unwrap_or("").to_string();
    }
    let reel = s(n, "product_type") == "clips";
    p["id"] = json!(id);
    p["code"] = json!(code);
    p["url"] = json!(format!("https://www.instagram.com/{}/{code}/", if reel { "reel" } else { "p" }));
    p["likes"] = json!(n.get("like_count").and_then(Value::as_i64).unwrap_or(0));
    p["comments"] = json!(n.get("comment_count").and_then(Value::as_i64).unwrap_or(0));
    p["ts"] = json!(n.get("taken_at").and_then(Value::as_i64).unwrap_or(0) * 1000);
    p["liked"] = json!(n.get("has_liked").and_then(Value::as_bool).unwrap_or(false));
    p["pinned"] = json!(["timeline_pinned_user_ids", "clips_tab_pinned_user_ids"].iter().any(|k| n.get(*k).and_then(Value::as_array).is_some_and(|a| !a.is_empty())));
    if n.get("like_and_view_counts_disabled").and_then(Value::as_bool).unwrap_or(false) {
        p["counts_hidden"] = json!(true);
    }
    if let Some(plays) = ["play_count", "ig_play_count", "view_count"].iter().find_map(|k| n.get(*k).and_then(Value::as_i64).filter(|v| *v > 0)) {
        p["plays"] = json!(plays);
    }
    if let Some(m) = music_out(n) {
        p["music"] = m;
    }
    if let Some(r) = n.get("media_repost_count").and_then(Value::as_i64).filter(|r| *r > 0) {
        p["reposts"] = json!(r);
    }
    if n.get("comments_disabled").and_then(Value::as_bool).unwrap_or(false) || n.get("commenting_disabled_for_viewer").and_then(Value::as_bool).unwrap_or(false) {
        p["comments_off"] = json!(true);
    }
    if let Some(c) = n.pointer("/caption/text").and_then(Value::as_str).filter(|c| !c.is_empty()) {
        p["caption"] = json!(c);
    }
    if let Some(u) = n.get("user").filter(|u| u.is_object()) {
        p["owner"] = json!(s(u, "username"));
        p["owner_pic"] = json!(s(u, "profile_pic_url"));
    }
    if reel {
        p["kind"] = json!("reel");
    }
    let carousel: Vec<Value> = candidates(n, "/carousel_media").iter().map(media_item).collect();
    // The Reels and Tagged tabs give only the tile: no video, slides or date. The viewer
    // then reads the whole media (`instagram_media`).
    let media_type = n.get("media_type").and_then(Value::as_i64).unwrap_or(0);
    if (media_type == 2 && p.get("video").is_none()) || (media_type == 8 && carousel.is_empty()) {
        p["partial"] = json!(true);
    }
    if !carousel.is_empty() {
        p["kind"] = json!("carousel");
        // The tile and the viewer's first page show the first item, as on Instagram.
        for k in ["image", "thumb", "w", "h"] {
            if p[k] == "" || p[k] == 0 {
                p[k] = carousel[0][k].clone();
            }
        }
        p["carousel"] = json!(carousel);
    }
    p
}

/// Whether a value says something: not absent, null, false, empty, nor zero.
fn said(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(s)) => !s.is_empty() && s != "0",
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Bool(true)) => true,
    }
}

/// Whether a feed item is an ad Instagram put among the posts (the Reels feed, a sound's
/// reels): an ad's media has its ad ID and the ad's fields (`ad_id`, `ad_metadata`,
/// `ad_action`, `dr_ad_type`), the REST feeds wrap it as `injected` (with its "Sponsored"
/// label), some answers mark it `is_ad`/`is_sponsored` or put it under the item's `ad`. A
/// creator's paid partnership (`sponsor_tags`, `is_paid_partnership`) is their own post: kept.
pub(crate) fn is_ad(item: &Value) -> bool {
    let media = item.get("media").filter(|m| m.is_object());
    [Some(item), media].into_iter().flatten().any(|n| {
        ["ad_id", "ad_metadata", "ad_action", "dr_ad_type", "injected", "ad", "is_ad", "is_sponsored"].iter().any(|k| said(n.get(*k)))
            || s(n, "product_type") == "ad"
            || n.get("__typename").and_then(Value::as_str).is_some_and(|t| t.starts_with("XDTAd") || t.ends_with("AdMedia"))
            || ["sponsored_label", "ad_label"].iter().any(|k| n.get(*k).and_then(Value::as_str).is_some_and(|l| !l.is_empty()))
    })
}

/// A page of a media connection ("edges" and "page_info"): `{posts, next}`, next empty at the
/// end. Ads are left out; the cursor is the page's own, so the next page follows on as it would.
pub(crate) fn media_page(conn: &Value) -> Value {
    let posts: Vec<Value> = candidates(conn, "/edges").iter().filter_map(|e| e.get("node")).filter(|n| !is_ad(n)).map(media_out).filter(|p| p["id"] != "").collect();
    let cursor = conn.pointer("/page_info/end_cursor").and_then(Value::as_str).unwrap_or("");
    let more = conn.pointer("/page_info/has_next_page").and_then(Value::as_bool).unwrap_or(false);
    // An empty tab answers the cursor "None".
    let next = if more && !cursor.is_empty() && cursor != "None" { cursor } else { "" };
    json!({ "posts": posts, "next": next })
}

/// A profile's first page of posts, asked as soon as the profile opens so it comes with the
/// header instead of after it. Kept a minute; one request however many screens ask for it.
/// Kept per account ([account]: its setting key prefix): what one account may see of a
/// private profile is never shown to another.
type FirstPage = std::sync::Arc<tokio::sync::OnceCell<Result<String, String>>>;

fn first_page(account: &str, username: &str) -> FirstPage {
    static PAGES: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, FirstPage)>>> = std::sync::OnceLock::new();
    let mut pages = PAGES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    // A failed or stale page is asked again.
    pages.retain(|_, (t, p)| t.elapsed() < std::time::Duration::from_secs(60) && !matches!(p.get(), Some(Err(_))));
    pages.entry(format!("{account}/{}", username.to_lowercase())).or_insert_with(|| (std::time::Instant::now(), Default::default())).1.clone()
}

/// Account IDs found by username in this run (the search behind them takes half a second).
fn known_ids() -> &'static std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, String)>> {
    static IDS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, String)>>> = std::sync::OnceLock::new();
    IDS.get_or_init(Default::default)
}

/// How long a username's ID found here is taken again: a name can be given up, then taken by
/// someone else.
const KNOWN_ID_FOR: std::time::Duration = std::time::Duration::from_secs(600);

fn known_id(name: &str) -> Option<String> {
    known_ids().lock().unwrap_or_else(|e| e.into_inner()).get(&name.to_lowercase()).filter(|(at, _)| at.elapsed() < KNOWN_ID_FOR).map(|(_, id)| id.clone())
}

fn keep_known_id(name: &str, id: &str) {
    known_ids().lock().unwrap_or_else(|e| e.into_inner()).insert(name.to_lowercase(), (std::time::Instant::now(), id.to_string()));
}

/// An account's ID from its username for the app's API, which asks posts by ID: the one
/// found before in this run, else the app's exact-name lookup.
async fn native_pk(ig: &ig::Ig, username: &str) -> R<String> {
    if digits(username) {
        return Ok(username.to_string());
    }
    if let Some(id) = known_id(username) {
        return Ok(id);
    }
    let id = ig.user_by_name(username).await?.0;
    keep_known_id(username, &id);
    Ok(id)
}

/// A followers or following page, `{users, next}`. An answer without its `users` is an error,
/// not an empty list: the audience would take everyone in it for gone.
fn follows_page(v: &Value) -> R<Value> {
    let users = v.get("users").and_then(Value::as_array).ok_or_else(|| EngineError::msg("Instagram sent only a part of the list. Try again later."))?;
    let mut out = json!({ "users": users.iter().map(user_out).collect::<Vec<_>>() });
    let next = s(v, "next_max_id");
    if !next.is_empty() {
        out["next"] = json!(next);
    }
    Ok(out)
}

/// One page of an account's posts tab ([next] empty for the first).
async fn posts_page(ig: ig::Ig, username: String, next: String) -> R<String> {
    // Logged in as the app: its feed of the account (`feed/user/{pk}/`).
    if let Some(n) = ig.native_api() {
        let pk = native_pk(&ig, &username).await?;
        return Ok(media_page(&n.profile_tab(&pk, ig::native::profile::Tab::Posts, &next).await?).to_string());
    }
    let mut vars = json!({
        "data": { "count": 12, "include_reel_media_seen_timestamp": true, "include_relationship_info": true,
                  "latest_besties_reel_media": true, "latest_reel_media": true },
        "username": username,
        "__relay_internal__pv__PolarisMultiCaptionCarouselEnabledrelayprovider": true,
        "__relay_internal__pv__PolarisShortDramaEnabledrelayprovider": true,
        "__relay_internal__pv__PolarisSEOIsCrawlerrelayprovider": false,
        "__relay_internal__pv__PolarisProductTagIndicatorEnabledrelayprovider": false,
        "__relay_internal__pv__PolarisThreadsStyleCommentsEnabledrelayprovider": false,
        "__relay_internal__pv__PolarisReelsRecoDebugOverlayEnabledrelayprovider": false,
    });
    let doc = if next.is_empty() {
        ig::DOC_POSTS
    } else {
        vars["after"] = json!(next);
        vars["before"] = Value::Null;
        vars["first"] = json!(12);
        vars["last"] = Value::Null;
        vars["include_multi_captions"] = json!(true);
        ig::DOC_POSTS_PAGE
    };
    let v = ig.graphql(doc, vars).await?;
    Ok(media_page(v.get("xdt_api__v1__feed__user_timeline_graphql_connection").unwrap_or(&Value::Null)).to_string())
}

/// The first page of posts, shared with a fetch already under way for the same account.
async fn first_posts(ig: ig::Ig, username: String) -> Result<String, String> {
    let page = first_page(&ig.skey("posts"), &username);
    page.get_or_init(|| async move { posts_page(ig, username, String::new()).await.map_err(|e| e.to_string()) }).await.clone()
}

#[uniffi::export]
impl Engine {
    // ---- Profiles and people ----

    pub fn instagram_profile(&self, login_id: String, username: String) -> R<String> {
        let who = username.trim().trim_start_matches("instagram:").trim_start_matches('@').to_string();
        if who.is_empty() {
            return Err(EngineError::msg("no username"));
        }
        // As the app, the posts are asked by the account's ID: found first, so the grid's
        // request does not look the name up a second time.
        if !digits(&who) && self.ig.of(&login_id).native_api().is_some() {
            let id = self.ig_id_as(&self.ig.of(&login_id), &who)?;
            keep_known_id(&who, &id);
        }
        // The posts grid asks for them next: they load meanwhile.
        if !digits(&who) {
            let (ig, name) = (self.ig.of(&login_id), who.clone());
            self.rt.spawn(async move { first_posts(ig, name).await });
        }
        let ig = self.ig.of(&login_id);
        let igid = self.ig_id_as(&ig, &who)?;
        let id2 = igid.clone();
        let data = self.rt.block_on(async move { ig.profile_data(&id2).await })?;
        let u = data.get("user").cloned().filter(|u| !u.is_null()).ok_or_else(|| EngineError::msg("Instagram: profile not found"))?;
        let external = s(&u, "external_url");
        let links: Vec<String> = candidates(&u, "/bio_links").iter().map(|l| s(l, "url")).filter(|l| !l.is_empty() && *l != external).collect();
        let mut id = s(&u, "id");
        if id.is_empty() {
            id = s(&u, "pk");
        }
        if id.is_empty() {
            id = igid;
        }
        let mut pic = u.pointer("/hd_profile_pic_url_info/url").and_then(Value::as_str).unwrap_or("").to_string();
        if pic.is_empty() {
            pic = s(&u, "profile_pic_url");
        }
        let mut out = json!({
            "id": id, "username": s(&u, "username"), "full_name": s(&u, "full_name"), "biography": s(&u, "biography"),
            "followers": u.get("follower_count").and_then(Value::as_i64).unwrap_or(0),
            "following": u.get("following_count").and_then(Value::as_i64).unwrap_or(0),
            "posts": u.get("media_count").and_then(Value::as_i64).unwrap_or(0),
            "mutual": u.get("mutual_followers_count").and_then(Value::as_i64).unwrap_or(0),
            "private": u.get("is_private").and_then(Value::as_bool).unwrap_or(false),
            "verified": u.get("is_verified").and_then(Value::as_bool).unwrap_or(false),
            "pic_hd": pic,
            "followed_by_viewer": u.pointer("/friendship_status/following").and_then(Value::as_bool).unwrap_or(false),
            "follows_viewer": u.pointer("/friendship_status/followed_by").and_then(Value::as_bool).unwrap_or(false),
            // Asked to follow a private account, not accepted yet.
            "requested_by_viewer": u.pointer("/friendship_status/outgoing_request").and_then(Value::as_bool).unwrap_or(false),
            "has_story": u.get("latest_reel_media").and_then(Value::as_i64).unwrap_or(0) > 0,
            // -1: not said, so the app shows the Reels tab anyway.
            "reels": u.get("total_clips_count").and_then(Value::as_i64).unwrap_or(-1),
        });
        // Whether the user can write to them (the profile's "Message" button).
        out["can_message"] = json!(ig::can_message(&u).unwrap_or(true));
        if !external.is_empty() {
            out["external_url"] = json!(external);
        }
        if !links.is_empty() {
            out["links"] = json!(links);
        }
        if u.get("should_show_category").and_then(Value::as_bool).unwrap_or(false) {
            out["category"] = json!(s(&u, "category"));
        }
        Ok(out.to_string())
    }

    /// A page of someone's followers or following, [count] people asked (0: 25; Instagram gives
    /// at most about 200 a page).
    pub fn instagram_follows(&self, login_id: String, user_id: String, kind: String, next: String, query: String, count: u32) -> R<String> {
        if kind != "followers" && kind != "following" {
            return Err(EngineError::msg(format!("unknown list {kind}")));
        }
        if user_id.is_empty() {
            return Err(EngineError::msg("no user"));
        }
        let count = if count == 0 { 25 } else { count.min(200) };
        let mut q = vec![("count", count.to_string())];
        if !next.is_empty() {
            q.push(("max_id", next));
        }
        if !query.is_empty() {
            q.push(("query", query));
        }
        if kind == "followers" {
            q.push(("search_surface", "follow_list_page".into()));
        }
        let ig = self.ig.of(&login_id);
        let path = format!("friendships/{user_id}/{kind}/");
        let v = self.rt.block_on(async move { ig.api_get(&path, &q).await })?;
        Ok(follows_page(&v)?.to_string())
    }

    // ---- Stories ----

    /// The story tray: accounts with stories now, unseen first. Each says the account it was
    /// read with (`login`: the main one's ID when [login_id] is ""), so what is done from it
    /// (seen, like, reply, profile) goes from that account.
    pub fn instagram_stories(&self, login_id: String) -> R<String> {
        let ig = self.ig.of(&login_id);
        let login = ig.me().unwrap_or_default();
        let v = self.rt.block_on(async move {
            // Logged in as the app: its own tray call (ig/native/stories.rs).
            match ig.native_api() {
                Some(n) => n.reels_tray().await,
                None => ig.api_get("feed/reels_tray/", &[("reason", "cold_start".into())]).await,
            }
        })?;
        let (mut unseen, mut seen) = (vec![], vec![]);
        for t in candidates(&v, "/tray") {
            let u = user_out(t.get("user").unwrap_or(&Value::Null));
            let mut id = s(&u, "id");
            if id.is_empty() {
                id = s(&t, "id");
            }
            let latest = reel_latest(&t);
            let ig_seen = reel_seen_whole(&t);
            let here_seen = latest > 0 && self.ig.of(&login_id).seen_here_upto(&id) >= latest;
            // Watched here, ghost mode or not, is watched here: the account itself is told
            // only without ghost mode (`seen_here_only` offers to tell it later).
            let was_seen = ig_seen || here_seen;
            let mut name = s(&u, "full_name");
            if name.is_empty() {
                name = s(&u, "username");
            }
            let mut g = json!({
                "user_id": id, "username": s(&u, "username"), "name": name, "latest_ts": latest * 1000,
                "seen": was_seen, "count": t.get("media_count").and_then(Value::as_i64).unwrap_or(0),
                // Watched here in ghost mode: the account still sees them unwatched.
                "seen_here_only": here_seen && !ig_seen,
                "login": login,
            });
            let pic = s(&u, "pic");
            if !pic.is_empty() {
                g["pic"] = json!(pic);
            }
            if t.get("has_besties_media").and_then(Value::as_bool).unwrap_or(false) {
                g["close_friends"] = json!(true);
            }
            if was_seen { seen.push(g) } else { unseen.push(g) }
        }
        unseen.extend(seen);
        Ok(Value::Array(unseen).to_string())
    }

    /// The photos and videos of one account's stories, or of several ("id1,id2"), or of a
    /// highlight ("highlight:<id>"). Reading them does not tell the account.
    pub fn instagram_story_items(&self, login_id: String, user_id: String) -> R<String> {
        let mut ids = vec![];
        for id in user_id.split(',') {
            let id = id.trim().trim_start_matches("instagram:").trim_start_matches('@');
            if id.is_empty() {
                continue;
            }
            ids.push(if digits(id) || id.starts_with("highlight:") { id.to_string() } else { self.ig_id_as(&self.ig.of(&login_id), id)? });
        }
        if ids.is_empty() {
            return Err(EngineError::msg("no user"));
        }
        let ig = self.ig.of(&login_id);
        // The account they are read with, on each item (the main one's ID for "").
        let login = ig.me().unwrap_or_default();
        let ids_for_app = ids.clone();
        let reel_ids = json!(ids).to_string();
        let v = self.rt.block_on(async move {
            match ig.native_api() {
                Some(n) => n.reels_media(&ids_for_app).await,
                None => ig.api_post("feed/reels_media/", &[("reel_ids", reel_ids)]).await,
            }
        })?;
        let mut reels: Vec<(String, Value)> = vec![];
        for id in &ids {
            if let Some(r) = v.pointer(&format!("/reels/{}", id.replace('~', "~0").replace('/', "~1"))) {
                reels.push((id.clone(), r.clone()));
            }
        }
        if reels.is_empty() && ids.len() == 1 {
            if let Some(m) = v.get("reels").and_then(Value::as_object) {
                reels.extend(m.values().map(|r| (ids[0].clone(), r.clone())));
            }
            reels.extend(candidates(&v, "/reels_media").into_iter().map(|r| (ids[0].clone(), r)));
        }
        self.ig.of(&login_id).opened_stories(&reels.iter().map(|(o, _)| o.clone()).collect::<Vec<_>>());
        let mut out = vec![];
        for (owner, reel) in reels {
            let reel_seen = secs(&reel, "seen");
            for it in candidates(&reel, "/items") {
                let mut id = s(&it, "pk");
                if id.is_empty() {
                    id = s(&it, "id");
                }
                let taken = secs(&it, "taken_at");
                let mut media_id = s(&it, "id");
                if media_id.is_empty() {
                    media_id = format!("{id}_{owner}");
                }
                let mut item = json!({
                    "id": id, "media_id": media_id, "owner_id": owner, "taken_at": taken, "ts": taken * 1000,
                    "owner_username": it.pointer("/user/username").or_else(|| reel.pointer("/user/username")).and_then(Value::as_str).unwrap_or(""),
                    "kind": "image", "image": best_candidate(&candidates(&it, "/image_versions2/candidates")),
                    "liked": it.get("has_liked").and_then(Value::as_bool).unwrap_or(false),
                    "seen": item_seen(reel_seen, taken) || self.ig.of(&login_id).seen_item_here(&id),
                    "login": login,
                });
                if it.get("media_type").and_then(Value::as_i64) == Some(2) {
                    let videos = candidates(&it, "/video_versions");
                    if !videos.is_empty() {
                        item["kind"] = json!("video");
                        item["video"] = json!(best_candidate(&videos));
                        item["duration_ms"] = json!((it.get("video_duration").and_then(Value::as_f64).unwrap_or(0.0) * 1000.0) as i64);
                    }
                }
                // What can be tapped in the story, as in the app: link stickers, the story's
                // "see more" link, and a post shared in it (opened in the app). Instagram's
                // l.instagram.com redirect is replaced by the link itself.
                let mut links: Vec<Value> = vec![];
                let mut sizes: Vec<(String, Value)> = vec![];
                let mut add = |url: String, label: String, kind: &str, x: f64, y: f64| {
                    if (url.starts_with("https://") || url.starts_with("http://")) && !links.iter().any(|l| l["url"].as_str() == Some(url.as_str())) {
                        let label = if label.is_empty() { url.clone() } else { label };
                        links.push(json!({ "url": url, "label": label, "kind": kind, "x": x, "y": y }));
                    }
                };
                for st in candidates(&it, "/story_link_stickers") {
                    let sl = st.get("story_link").unwrap_or(&Value::Null);
                    let url = ig::plain_link(&s(sl, "url"));
                    let mut label = s(sl, "link_title");
                    if label.is_empty() {
                        label = s(sl, "display_url");
                    }
                    let at = |k: &str, d: f64| st.get(k).and_then(Value::as_f64).unwrap_or(d);
                    sizes.push((url.clone(), st.clone()));
                    add(url, label, "link", at("x", 0.5), at("y", 0.75));
                }
                for cta in candidates(&it, "/story_cta") {
                    for l in candidates(&cta, "/links") {
                        add(ig::plain_link(&s(&l, "webUri")), s(&l, "linkTitle"), "link", 0.5, 0.85);
                    }
                }
                for fm in candidates(&it, "/story_feed_media") {
                    let code = s(&fm, "media_code");
                    if !code.is_empty() && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                        let reel = s(&fm, "product_type") == "clips";
                        let url = format!("https://www.instagram.com/{}/{code}/", if reel { "reel" } else { "p" });
                        let at = |k: &str, d: f64| fm.get(k).and_then(Value::as_f64).unwrap_or(d);
                        sizes.push((url.clone(), fm.clone()));
                        add(url, String::new(), if reel { "reel" } else { "post" }, at("x", 0.5), at("y", 0.5));
                    }
                }
                // People mentioned in it (tappable, as in the app), and whether the viewer is one
                // of them: such a story can be added to the viewer's own story.
                let me_pk = self.ig.of(&login_id).me().unwrap_or_default();
                let mut mentioned = it.get("is_viewer_mentioned").and_then(Value::as_bool).unwrap_or(false);
                for st in candidates(&it, "/story_bloks_stickers") {
                    let m = st.pointer("/bloks_sticker/sticker_data/ig_mention").cloned().unwrap_or(Value::Null);
                    let who = s(&m, "account_id");
                    if who.is_empty() {
                        continue;
                    }
                    if !me_pk.is_empty() && who == me_pk {
                        mentioned = true;
                    }
                    let user = s(&m, "username");
                    if !user.is_empty() {
                        let at = |k: &str, d: f64| st.get(k).and_then(Value::as_f64).unwrap_or(d);
                        add(format!("https://www.instagram.com/{user}/"), format!("@{user}"), "profile", at("x", 0.5), at("y", 0.5));
                        sizes.push((format!("https://www.instagram.com/{user}/"), st.clone()));
                    }
                }
                // The older form of the same mentions (still sent for many stories).
                for st in candidates(&it, "/reel_mentions") {
                    let user = st.pointer("/user/username").and_then(Value::as_str).unwrap_or_default().to_string();
                    if !user.is_empty() {
                        let at = |k: &str, d: f64| st.get(k).and_then(Value::as_f64).unwrap_or(d);
                        add(format!("https://www.instagram.com/{user}/"), format!("@{user}"), "profile", at("x", 0.5), at("y", 0.5));
                        sizes.push((format!("https://www.instagram.com/{user}/"), st.clone()));
                    }
                }
                sized(&mut links, &sizes);
                if !links.is_empty() {
                    item["links"] = json!(links);
                }
                // Poll stickers, where they are drawn, with the counts and the viewer's own
                // vote, as instagram.com reads them (`story_polls[].poll_sticker`).
                let polls: Vec<Value> = candidates(&it, "/story_polls").iter().filter_map(story_poll).collect();
                if !polls.is_empty() {
                    item["polls"] = json!(polls);
                }
                item["mentioned"] = json!(mentioned);
                item["can_reshare"] = json!(it.get("can_reshare").and_then(Value::as_bool).unwrap_or(mentioned));
                // The song on the story, as the app shows it at the top.
                if let Some(m) = music_out(&it) {
                    item["music"] = m;
                }
                out.push(item);
            }
        }
        Ok(Value::Array(out).to_string())
    }

    /// Remembers a story as watched here only; Instagram isn't told. Filed under `login_id`,
    /// the account the stories were opened from.
    /// Watching unseen is ghost mode's (Premium): without it Instagram is told, as by
    /// `instagram_story_seen` (a story's reel is its owner's).
    pub fn instagram_story_seen_here(&self, login_id: String, media_id: String, owner_id: String, taken_at: i64) -> R<()> {
        if !crate::premium::premium(&self.dir) {
            return self.instagram_story_seen(login_id, owner_id.clone(), media_id, owner_id, taken_at);
        }
        let pk = media_id.split('_').next().unwrap_or(&media_id).to_string();
        if !login_id.is_empty() {
            self.ig.of(&login_id).seen_here(&owner_id, &pk, taken_at);
            return Ok(());
        }
        // No account given: the one that opened these stories last (the one the viewer shows
        // them from); the main one if none did in this run.
        let ig = self
            .ig
            .all()
            .into_iter()
            .map(|a| (a.opened_stories_at(&owner_id), a))
            .filter(|(at, _)| *at > 0)
            .max_by_key(|(at, _)| *at)
            .map(|(_, a)| a)
            .unwrap_or_else(|| self.ig.main());
        ig.seen_here(&owner_id, &pk, taken_at);
        Ok(())
    }

    /// Tells the account its story was seen (unless ghost mode hides it).
    pub fn instagram_story_seen(&self, login_id: String, reel_id: String, media_id: String, owner_id: String, taken_at: i64) -> R<()> {
        let pk = media_id.split('_').next().unwrap_or(&media_id).to_string();
        self.ig.of(&login_id).seen_here(&owner_id, &pk, taken_at);
        if self.ghost_on("stories") {
            return Ok(());
        }
        let ig = self.ig.of(&login_id);
        if let Some(n) = ig.native_api() {
            return self.rt.block_on(async move { n.story_seen(&reel_id, &pk, &owner_id, taken_at).await });
        }
        let vars = json!({
            "reelId": reel_id, "reelMediaId": pk, "reelMediaOwnerId": owner_id, "reelMediaTakenAt": taken_at,
            "viewSeenAt": crate::inbox::now_ms() / 1000,
        });
        self.rt.block_on(async move { ig.graphql(ig::DOC_STORY_SEEN, vars).await }).map(|_| ())
    }

    /// Tells an account its stories watched here in ghost mode were seen (up to the last one
    /// watched here).
    pub fn instagram_story_send_seen(&self, login_id: String, user_id: String) -> R<()> {
        let ig = self.ig.of(&login_id);
        let reel_ids = json!([user_id]).to_string();
        let native = ig.native_api();
        let app = native.clone();
        let one = vec![user_id.clone()];
        let v = self.rt.block_on(async move {
            match app {
                Some(n) => n.reels_media(&one).await,
                None => ig.api_post("feed/reels_media/", &[("reel_ids", reel_ids)]).await,
            }
        })?;
        let Some(reel) = v.pointer(&format!("/reels/{user_id}")).cloned() else { return Err(EngineError::msg("no stories")) };
        let ig = self.ig.of(&login_id);
        let upto = ig.seen_here_upto(&user_id);
        let mut last: Option<(String, i64)> = None;
        for it in candidates(&reel, "/items") {
            let pk = s(&it, "pk");
            let taken = it.get("taken_at").and_then(Value::as_i64).unwrap_or(0);
            if pk.is_empty() || !(taken <= upto || ig.seen_item_here(&pk)) {
                continue;
            }
            if last.as_ref().is_none_or(|(_, t)| taken > *t) {
                last = Some((pk, taken));
            }
        }
        let Some((pk, taken)) = last else { return Ok(()) };
        if let Some(n) = native {
            return self.rt.block_on(async move { n.story_seen(&user_id, &pk, &user_id, taken).await });
        }
        let vars = json!({
            "reelId": user_id, "reelMediaId": pk, "reelMediaOwnerId": user_id, "reelMediaTakenAt": taken,
            "viewSeenAt": crate::inbox::now_ms() / 1000,
        });
        self.rt.block_on(async move { ig.graphql(ig::DOC_STORY_SEEN, vars).await }).map(|_| ())
    }

    pub fn instagram_story_like(&self, login_id: String, media_pk: String, like: bool) -> R<()> {
        let ig = self.ig.of(&login_id);
        if let Some(n) = ig.native_api() {
            return self.rt.block_on(async move { n.story_like(&media_pk, like).await });
        }
        let doc = if like { ig::DOC_STORY_LIKE } else { ig::DOC_STORY_UNLIKE };
        // As the website sends it (usePolarisStoriesV4LikeMutation, checked 22 Nov 2026).
        let actor = self.ig_own_fbid(&ig)?;
        let pk = media_pk.split('_').next().unwrap_or(&media_pk).to_string();
        let vars = json!({ "input": { "actor_id": actor, "client_mutation_id": "1", "media_id": pk } });
        self.rt.block_on(async move { ig.graphql(doc, vars).await }).map(|_| ())
    }

    /// Votes on a story's poll sticker (`vote`: the option's index). Answers the counts as
    /// Instagram gives them back (`[n, n]`), or an empty list when it doesn't say.
    pub fn instagram_story_poll_vote(&self, login_id: String, media_id: String, poll_id: String, vote: i64) -> R<String> {
        if !poll_id.chars().all(|c| c.is_ascii_digit()) || !media_id.chars().all(|c| c.is_ascii_digit() || c == '_') {
            return Err(EngineError::msg("bad poll"));
        }
        let vote = u32::try_from(vote).map_err(|_| EngineError::msg("bad poll"))?;
        let ig = self.ig.of(&login_id);
        // On the app's API for an account logged in as the app (ig/native_sync.rs).
        let v = self.rt.block_on(async move { ig.story_poll_vote(&media_id, &poll_id, vote).await })?;
        let counts: Vec<i64> = v
            .pointer("/story_polls/0/poll_sticker/tallies")
            .or_else(|| v.pointer("/poll_sticker/tallies"))
            .or_else(|| v.get("tallies"))
            .and_then(Value::as_array)
            .map(|t| t.iter().map(|x| x.get("count").and_then(Value::as_i64).unwrap_or(0)).collect())
            .unwrap_or_default();
        Ok(json!(counts).to_string())
    }

    /// Posts a photo as a story (turned into a JPEG first).
    pub fn instagram_post_story(&self, login_id: String, path: String) -> R<String> {
        let img = image::open(&path).map_err(|_| EngineError::msg("a story must be a photo (JPEG, PNG or WebP)"))?;
        let (w, h) = (img.width(), img.height());
        let mut jpeg = std::io::Cursor::new(Vec::new());
        img.to_rgb8().write_to(&mut jpeg, image::ImageFormat::Jpeg).map_err(|e| EngineError::msg(e.to_string()))?;
        let ig = self.ig.of(&login_id);
        self.rt.block_on(async move { ig.post_story(jpeg.into_inner(), w, h).await })
    }

    // ---- Notes ----

    pub fn instagram_notes(&self, login_id: String) -> R<String> {
        let ig = self.ig.of(&login_id);
        let v = self.rt.block_on(async move {
            match ig.native_api() {
                Some(n) => n.notes_tray().await,
                None => ig.graphql(ig::DOC_TRAY, json!({})).await,
            }
        })?;
        // No tray at all is a failed read (the app tries again), not "no notes".
        if v.pointer("/response/inbox_tray_items").and_then(Value::as_array).is_none() {
            let keys: Vec<&String> = v.as_object().map(|o| o.keys().collect()).unwrap_or_default();
            log::warn!("instagram: notes tray missing (keys {keys:?})");
            return Err(EngineError::msg("Instagram didn't send the notes"));
        }
        let me = self.ig.of(&login_id).me().unwrap_or_default();
        let mut out: Vec<Value> = vec![];
        for it in candidates(&v, "/response/inbox_tray_items") {
            if s(&it, "inbox_tray_item_type") != "note" {
                continue;
            }
            let Some(note) = it.get("note_dict").filter(|n| !n.is_null()) else { continue };
            let author = s(note, "author_id");
            let mut n = json!({
                "id": s(&it, "inbox_tray_item_id"), "user_id": author, "text": s(note, "text"),
                "ts": note.get("created_at").and_then(Value::as_i64).unwrap_or(0) * 1000,
                "username": "", "name": "", "pic": "",
            });
            if let Some(a) = note.pointer("/note_response_info/music_note_response_info/music_info/music_asset_info") {
                n["song"] = json!(s(a, "title"));
                n["artist"] = json!(s(a, "display_artist"));
                n["cover"] = json!(s(a, "cover_artwork_uri"));
                let mut audio = s(a, "progressive_download_url");
                if audio.is_empty() {
                    audio = s(a, "web_30s_preview_download_url");
                }
                n["audio"] = json!(audio);
                n["start_ms"] = json!(note.pointer("/note_response_info/music_note_response_info/music_info/music_consumption_info/audio_asset_start_time_in_ms").and_then(Value::as_i64).unwrap_or(0));
            }
            for u in candidates(&it, "/pog_info/pog_users") {
                if s(&u, "id") == author || n["username"] == "" {
                    n["username"] = json!(s(&u, "username"));
                    n["name"] = json!(s(&u, "full_name"));
                    n["pic"] = json!(s(&u, "profile_pic_url"));
                }
            }
            let mine = !me.is_empty() && author == me;
            n["mine"] = json!(mine);
            if mine { out.insert(0, n) } else { out.push(n) }
        }
        Ok(Value::Array(out).to_string())
    }

    pub fn instagram_set_note(&self, login_id: String, text: String) -> R<()> {
        let text = text.trim().to_string();
        if text.is_empty() {
            return Err(EngineError::msg("empty note"));
        }
        if text.chars().count() > 60 {
            return Err(EngineError::msg("a note has at most 60 characters"));
        }
        let ig = self.ig.of(&login_id);
        if let Some(n) = ig.native_api() {
            return self.rt.block_on(async move { n.create_note(&text).await });
        }
        let actor = self.ig_own_fbid(&ig)?;
        let vars = json!({ "input": {
            "actor_id": actor, "client_mutation_id": "1",
            "additional_params": { "note_create_params": { "note_create_info": null, "note_style": 0, "text": text } },
            "audience": 0, "inbox_tray_item_type": "note",
        }});
        let v = self.rt.block_on(async move { ig.graphql(ig::DOC_NOTE_CREATE, vars).await })?;
        if v.is_null() {
            return Err(EngineError::msg("Instagram did not post the note"));
        }
        Ok(())
    }

    pub fn instagram_delete_note(&self, login_id: String, note_id: String) -> R<()> {
        let ig = self.ig.of(&login_id);
        if let Some(n) = ig.native_api() {
            return self.rt.block_on(async move { n.delete_note(&note_id).await });
        }
        self.rt.block_on(async move { ig.graphql(ig::DOC_NOTE_DELETE, json!({ "inbox_tray_item_id": note_id })).await }).map(|_| ())
    }

    // ---- Posts and highlights ----

    pub fn instagram_posts(&self, login_id: String, username: String, next: String) -> R<String> {
        let username = username.trim().trim_start_matches('@').to_string();
        if username.is_empty() {
            return Err(EngineError::msg("no username"));
        }
        let ig = self.ig.of(&login_id);
        if next.is_empty() {
            return self.rt.block_on(first_posts(ig, username)).map_err(EngineError::msg);
        }
        self.rt.block_on(posts_page(ig, username, next))
    }

    /// One post or reel in full (videos, slides, caption), by its media ID; same JSON as a
    /// post of `instagram_posts`. Instagram's own post and reel pages read it the same way.
    pub fn instagram_media(&self, login_id: String, media_id: String) -> R<String> {
        // A media ID ("<pk>" or "<pk>_<owner>"), a shortcode, or a `/share/...` link to it.
        let id = media_id.trim().to_string();
        let ig = self.ig.of(&login_id);
        let v = self.rt.block_on(async move {
            let code = if ig::is_share_link(&id) {
                ig.resolve_share_url(&id).await.map(|(c, _)| c).unwrap_or(id)
            } else {
                id
            };
            let pk = match code.split('_').next().unwrap_or("") {
                p if digits(p) => p.to_string(),
                _ => ig::shortcode_pk(&code).ok_or_else(|| EngineError::msg("no media"))?,
            };
            ig.api_get(&format!("media/{pk}/info/"), &[]).await
        })?;
        let item = v.pointer("/items/0").ok_or_else(|| EngineError::msg("Instagram: post not found"))?;
        let mut out = media_out(item);
        if let Some(r) = out["id"].as_str().and_then(|pk| self.ig_reposted(&self.ig.of(&login_id), pk)) {
            out["repost_id"] = json!(r);
        }
        Ok(out.to_string())
    }

    /// A profile's Reels or Tagged tab ([tab] "reels" or "tagged"), 12 at a time; same JSON as
    /// `instagram_posts`. [next] is the cursor of the previous page.
    pub fn instagram_profile_tab(&self, login_id: String, user_id: String, tab: String, next: String) -> R<String> {
        if !digits(&user_id) {
            return Err(EngineError::msg("no user"));
        }
        let (doc, mut vars, path) = match tab.as_str() {
            "reels" => (
                ig::DOC_PROFILE_REELS,
                json!({ "data": { "include_feed_video": true, "page_size": 12, "target_user_id": user_id }, "user_id": user_id,
                        "__relay_internal__pv__PolarisShortDramaEnabledrelayprovider": true }),
                "/fetch__XDTUserDict/clips_connection",
            ),
            "tagged" => (
                ig::DOC_PROFILE_TAGGED,
                json!({ "count": 12, "user_id": user_id,
                        "__relay_internal__pv__PolarisShortDramaEnabledrelayprovider": true,
                        "__relay_internal__pv__PolarisSEOIsCrawlerrelayprovider": false }),
                "/xdt_api__v1__usertags__user_id__feed_connection",
            ),
            _ => return Err(EngineError::msg(format!("unknown tab {tab}"))),
        };
        // Logged in as the app: its own calls for the tab (`clips/user/`, `usertags/{pk}/feed/`).
        if let (Some(n), Some(t)) = (self.ig.of(&login_id).native_api(), ig::native::profile::Tab::parse(&tab)) {
            let v = self.rt.block_on(async move { n.profile_tab(&user_id, t, &next).await })?;
            return Ok(media_page(&v).to_string());
        }
        // Only the first page of these tabs was captured; later pages send the cursor the way
        // the posts tab's pagination query takes it. The app stops when a page brings nothing new.
        if !next.is_empty() {
            vars["after"] = json!(next);
            vars["before"] = Value::Null;
            vars["first"] = json!(12);
            vars["last"] = Value::Null;
        }
        let ig = self.ig.of(&login_id);
        let v = self.rt.block_on(async move { ig.graphql(doc, vars).await })?;
        Ok(media_page(v.pointer(path).unwrap_or(&Value::Null)).to_string())
    }

    pub fn instagram_highlights(&self, login_id: String, user_id: String) -> R<String> {
        let ig = self.ig.of(&login_id);
        let v = self.rt.block_on(async move {
            match ig.native_api() {
                Some(n) => n.highlights(&user_id).await,
                None => ig.graphql(ig::DOC_HIGHLIGHTS, json!({ "user_id": user_id })).await,
            }
        })?;
        let out: Vec<Value> = candidates(&v, "/highlights/edges")
            .iter()
            .map(|e| {
                let n = e.get("node").cloned().unwrap_or(Value::Null);
                let id = s(&n, "id");
                let id = if id.starts_with("highlight:") { id } else { format!("highlight:{id}") };
                json!({ "id": id, "title": s(&n, "title"), "cover": n.pointer("/cover_media/cropped_image_version/url").and_then(Value::as_str).unwrap_or("") })
            })
            .collect();
        Ok(Value::Array(out).to_string())
    }

    // ---- Requests ----

    /// Message requests, then the hidden ones. Reading them does not tell the senders.
    pub fn instagram_requests(&self, login_id: String) -> R<String> {
        let ig = self.ig.of(&login_id);
        // Logged in as the app: its pending and hidden inboxes (ig/native/threads.rs).
        if let Some(n) = ig.native_api() {
            let out = self.rt.block_on(async move { n.message_requests().await })?;
            return Ok(Value::Array(out).to_string());
        }
        let device = self.inbox.setting(&ig.skey("device")).unwrap_or_default();
        let since = (crate::inbox::now_ms() - 30 * 24 * 3600 * 1000).to_string();
        let v = self.rt.block_on(async move {
            ig.graphql(
                ig::DOC_REQUESTS,
                json!({
                    "device_id_for_iris_subscription": device,
                    "__relay_internal__pv__IGD30DayAgoTimestampMsrelayprovider": since,
                    "__relay_internal__pv__IGDPinnedThreadsRenderEnabledGKrelayprovider": true,
                    "__relay_internal__pv__IGDMaxUnreadMessagesCountrelayprovider": 5,
                    "__relay_internal__pv__IGDThreadListActionsEnabledGKrelayprovider": true,
                    "__relay_internal__pv__IGDIsProfessionalAccountGKrelayprovider": false,
                    "__relay_internal__pv__PolarisAIGMAccountLabelEnabledrelayprovider": false,
                }),
            )
            .await
        })?;
        let mut out = vec![];
        for (key, hidden) in [("get_slide_mailbox_for_iris_subscription", false), ("spamMailbox", true)] {
            for e in candidates(&v, &format!("/{key}/threads_by_folder/edges")) {
                let Some(t) = e.pointer("/node/as_ig_direct_thread") else { continue };
                let viewer = t.pointer("/viewer/id").and_then(Value::as_str).unwrap_or("");
                let users: Vec<Value> = candidates(t, "/users").iter().filter(|u| s(u, "id") != viewer).map(|u| {
                    json!({ "id": s(u, "id"), "username": s(u, "username"), "full_name": s(u, "full_name"), "pic": s(u, "profile_pic_url"), "verified": u.get("is_verified").and_then(Value::as_bool).unwrap_or(false), "private": false })
                }).collect();
                let mut title = s(t, "thread_title");
                if title.is_empty()
                    && let Some(u) = users.first() {
                        title = if s(u, "full_name").is_empty() { s(u, "username") } else { s(u, "full_name") };
                    }
                // Accepting and deleting take the thread's new ID (thread_fbid), as the website sends it.
                let mut thread_id = s(t, "thread_fbid");
                if thread_id.is_empty() {
                    thread_id = s(t, "thread_id");
                }
                let last = t.pointer("/slide_messages/edges/0/node").cloned().unwrap_or(Value::Null);
                let preview = if s(&last, "igd_snippet").is_empty() { s(&last, "text_body") } else { s(&last, "igd_snippet") };
                let ts: i64 = s(t, "last_activity_timestamp_ms").parse().unwrap_or(0);
                out.push(json!({
                    "thread_id": thread_id, "title": title, "group": t.get("is_group").and_then(Value::as_bool).unwrap_or(false),
                    "hidden": hidden, "users": users, "preview": preview, "ts": ts,
                    "unread": t.get("marked_as_unread").and_then(Value::as_bool).unwrap_or(false),
                }));
            }
        }
        Ok(Value::Array(out).to_string())
    }

    /// Accepts a message request (the chat joins the inbox) or declines it (deleted).
    pub fn instagram_answer_request(&self, login_id: String, thread_id: String, accept: bool) -> R<()> {
        let ig = self.ig.of(&login_id);
        // Logged in as the app: the request's long thread ID, as its list gave it.
        if let Some(n) = ig.native_api() {
            return self.rt.block_on(async move { if accept { n.approve_thread(&thread_id).await } else { n.hide_thread(&thread_id).await } });
        }
        self.rt.block_on(async move {
            if accept {
                ig.graphql(ig::DOC_ACCEPT, json!({ "thread_fbid": thread_id, "ig_inbox_folder": null, "offline_threading_id": crate::instagram::offline_id() })).await
            } else {
                ig.graphql(ig::DOC_DELETE_THREAD, json!({ "thread_fbid": thread_id, "should_move_future_requests_to_spam": false })).await
            }
        })?;
        Ok(())
    }

    pub fn instagram_follow_requests(&self, login_id: String) -> R<String> {
        let ig = self.ig.of(&login_id);
        let v = self.rt.block_on(async move { ig.api_get("friendships/pending/", &[]).await })?;
        Ok(Value::Array(candidates(&v, "/users").iter().map(user_out).collect()).to_string())
    }

    pub fn instagram_answer_follow(&self, login_id: String, user_id: String, approve: bool) -> R<()> {
        if !digits(&user_id) {
            return Err(EngineError::msg("bad user ID"));
        }
        let ig = self.ig.of(&login_id);
        let v = self.rt.block_on(async move {
            if approve {
                ig.api_post(&format!("friendships/approve/{user_id}/"), &[("has_seen_uk_osa_prompt", "false".into())]).await
            } else {
                ig.api_post(&format!("friendships/ignore/{user_id}/"), &[]).await
            }
        })?;
        if s(&v, "status") != "ok" {
            log::warn!("instagram: request answer {}", s(&v, "status"));
            return Err(EngineError::msg("Instagram did not take it. Try again later."));
        }
        Ok(())
    }

    // ---- Pinned messages ----

    /// Pins or unpins a message for everyone (Instagram, and WhatsApp for 7 days).
    pub fn instagram_pin_message(&self, room_id: String, event_id: String, pin: bool) -> R<()> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network == "whatsapp" {
            let (_, remote, sender) = self.inbox.remote_of(&event_id).ok_or_else(|| EngineError::msg("message not found"))?;
            let mine: bool = self.inbox.db().query_row("SELECT sender=? FROM event WHERE event_id=?", rusqlite::params![crate::inbox::ME, event_id], |r| r.get(0)).unwrap_or(false);
            let wa = self.wa_of(&room_id);
            return self.rt.block_on(async move { wa.pin_message(&room_id, &portal, &remote, &sender, mine, pin, 7).await });
        }
        if network != "instagram" {
            return Err(EngineError::msg("not an Instagram chat"));
        }
        let (_, remote, _) = self.inbox.remote_of(&event_id).ok_or_else(|| EngineError::msg("message not found"))?;
        let ig = self.ig_of(&room_id);
        self.rt.block_on(async move { ig.pin(&portal, &remote, pin).await })
    }

    /// Event IDs of the chat's pinned messages, newest pin first (those the app has).
    pub fn instagram_pinned(&self, room_id: String) -> R<String> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network == "whatsapp" {
            let ids = self.wa_of(&room_id).pinned(&room_id);
            let out: Vec<String> = ids.iter().filter_map(|id| self.inbox.event_of(&room_id, id)).collect();
            return Ok(json!(out).to_string());
        }
        if network != "instagram" {
            return Err(EngineError::msg("not an Instagram chat"));
        }
        let ig = self.ig_of(&room_id);
        let ids = self.rt.block_on(async move { ig.pinned(&portal).await })?;
        let out: Vec<String> = ids.iter().filter_map(|id| self.inbox.event_of(&room_id, id)).collect();
        Ok(json!(out).to_string())
    }
}

impl Engine {
    /// An account's Instagram ID from its username: from the people seen in chats, else
    /// through Instagram's search.
    pub(crate) fn ig_id(&self, who: &str) -> R<String> {
        self.ig_id_as(&self.ig.main(), who)
    }

    /// The same, a name not known here being looked up by [ig].
    fn ig_id_as(&self, ig: &ig::Ig, who: &str) -> R<String> {
        if digits(who) {
            return Ok(who.to_string());
        }
        let known: Option<String> = self
            .inbox
            .db()
            .query_row("SELECT json_extract(extra, '$.igid') FROM profile WHERE json_extract(extra, '$.username')=? LIMIT 1", [who], |r| r.get(0))
            .ok()
            .flatten();
        if let Some(id) = known.filter(|i: &String| !i.is_empty()) {
            return Ok(id);
        }
        if let Some(id) = known_id(who) {
            return Ok(id);
        }
        let ig = ig.clone();
        let name = who.to_string();
        let id = self.rt.block_on(async move { ig.user_by_name(&name).await }).map(|(id, _)| id)?;
        keep_known_id(who, &id);
        Ok(id)
    }

    /// The account's own fbid_v2, which some mutations take as actor_id.
    pub(crate) fn ig_own_fbid(&self, ig: &crate::ig::Ig) -> R<String> {
        if let Some(f) = ig.own_id_kept("fbid_v2") {
            return Ok(f);
        }
        let me = ig.me().ok_or_else(|| EngineError::msg("unknown Instagram account ID"))?;
        let of = ig.clone();
        let ig = ig.clone();
        // The profile query (its variables are `profile_vars`'), or the app's own profile.
        let v = self.rt.block_on(async move { ig.profile_data(&me).await })?;
        let f = v.pointer("/user/fbid_v2").map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).unwrap_or_default();
        if f.is_empty() || f == "null" {
            return Err(EngineError::msg("unexpected answer from Instagram"));
        }
        of.keep_own_id("fbid_v2", &f);
        Ok(f)
    }

    pub(crate) fn ghost_on(&self, key: &str) -> bool {
        self.ghost_flag(key)
    }

    /// The Instagram accounts of the account list: those logged in, then those whose web
    /// session was ended for the login as the app (to reconnect, their chats kept), unless
    /// the same account is logged in again in another slot.
    pub(crate) fn ig_listed(&self) -> Vec<ig::Ig> {
        let mut list = self.ig.paired();
        for a in self.ig.all().into_iter().filter(|a| a.web_ended()) {
            if !list.iter().any(|l| l.me() == a.me()) {
                list.push(a);
            }
        }
        list
    }

    /// An Instagram account as the account list gives it. `"web": true` while it runs on
    /// instagram.com's web client (the app invites it to log in again as the Android app);
    /// `"reconnect": true`, signed out, once its web session was ended for that.
    pub(crate) fn ig_login_entry(&self, ig: &ig::Ig) -> Value {
        let id = ig.me().unwrap_or_else(|| "instagram".into());
        let name = ig.my_name();
        let mut l = json!({ "id": id, "name": if name.is_empty() { "Instagram".to_string() } else { name }, "state": ig.bridge_state() });
        if ig.web_ended() {
            l["state"] = json!("BAD_CREDENTIALS");
            l["reconnect"] = json!(true);
        } else if !ig.native_mode() {
            l["web"] = json!(true);
        }
        l
    }
}

#[uniffi::export]
impl Engine {
    /// The Instagram account stops using its instagram.com session, to log in again as the
    /// Android app: as after an expired session, its chats stay and it is listed with
    /// `"reconnect": true` until logged in again (a new login fills its slot). Nothing for an
    /// account already logged in as the app.
    pub fn instagram_end_web_session(&self, login_id: String) -> R<()> {
        let ig = self.ig.known(&login_id).ok_or_else(|| EngineError::msg("unknown Instagram account"))?;
        ig.end_web_session();
        Ok(())
    }
}

// ---- Chat management on Instagram (the shared chat calls hand Instagram rooms here) ----

impl Engine {
    fn ig_room(&self, room: &str) -> Option<String> {
        self.inbox.portal(room).filter(|p| p.0 == ig::NET).map(|p| p.2)
    }

    fn ig_is_group(&self, room: &str) -> bool {
        self.inbox.db().query_row("SELECT is_dm FROM room WHERE room_id=?", [room], |r| r.get::<_, i64>(0)).map(|d| d == 0).unwrap_or(false)
    }

    /// Someone named by the app (a member's user ID, a chat with them, an Instagram ID or a
    /// username): their messaging ID (FBID) when known, and their Instagram ID.
    pub(crate) fn ig_person(&self, who: &str) -> R<(Option<String>, String)> {
        let who = who.trim();
        let db_igid = |user: &str| -> Option<String> {
            self.inbox
                .db()
                .query_row("SELECT json_extract(extra, '$.igid') FROM profile WHERE user_id=?", [user], |r| r.get::<_, Option<String>>(0))
                .ok()
                .flatten()
                .filter(|s| !s.is_empty())
        };
        let fbid_of = |user: &str| user.strip_prefix("@instagram_").and_then(|r| r.split(':').next()).map(str::to_string);
        // A chat (a contact of the picker is its 1:1 chat): its other person.
        let portal = who.strip_prefix("@instagram_").map(|r| r.split(':').next().unwrap_or(r)).unwrap_or(who);
        if who.starts_with('!') || portal.contains('|') {
            // The chat by its room ID (as the pickers give it) or by its thread.
            let column = if who.starts_with('!') { "r.room_id" } else { "r.portal_id" };
            let other: Option<String> = self
                .inbox
                .db()
                .query_row(
                    &format!(
                        "SELECT m.user_id FROM room r JOIN member m ON m.room_id=r.room_id JOIN profile p ON p.user_id=m.user_id
                         WHERE r.network='instagram' AND {column}=?1 AND json_extract(p.extra, '$.igid')<>'' AND json_extract(p.extra, '$.igid')<>r.login_id LIMIT 1"
                    ),
                    [if who.starts_with('!') { who } else { portal }],
                    |r| r.get(0),
                )
                .ok();
            let Some(user) = other else { return Err(EngineError::msg("this person is not known here yet")) };
            let igid = db_igid(&user).unwrap_or_default();
            return Ok((fbid_of(&user), igid));
        }
        if who.starts_with("@instagram_") {
            let igid = db_igid(who).ok_or_else(|| EngineError::msg("this person's Instagram ID is not known here yet"))?;
            return Ok((fbid_of(who), igid));
        }
        let igid = self.ig_id(who.trim_start_matches("instagram:").trim_start_matches('@'))?;
        let user: Option<String> = self
            .inbox
            .db()
            .query_row("SELECT user_id FROM profile WHERE json_extract(extra, '$.igid')=? AND user_id LIKE '@instagram_%' LIMIT 1", [&igid], |r| r.get(0))
            .ok();
        Ok((user.as_deref().and_then(fbid_of), igid))
    }

    /// Renames an Instagram group; None for other chats.
    pub(crate) fn ig_set_room_name(&self, room: &str, name: &str) -> Option<R<()>> {
        let portal = self.ig_room(room)?;
        if !self.ig_is_group(room) {
            return Some(Err(EngineError::msg("only a group can be renamed on Instagram")));
        }
        let ig = self.ig_of(room);
        let n = name.trim().to_string();
        let r = self.rt.block_on(async move { ig.rename_thread(&portal, &n).await });
        if r.is_ok() {
            self.inbox.set_room_field(room, "name", name.trim());
            self.inbox.emit("room", room, "", "", None);
        }
        Some(r)
    }

    /// Adds someone to an Instagram group, removes them, or leaves it; None for other chats.
    pub(crate) fn ig_set_membership(&self, room: &str, user_id: &str, membership: &str) -> Option<R<()>> {
        let portal = self.ig_room(room)?;
        // A 1:1 chat has no members to change (Instagram makes a new group for that).
        if !self.ig_is_group(room) {
            return Some(Err(EngineError::msg("this is a 1:1 chat: start a group instead")));
        }
        let ig = self.ig_of(room);
        let own = user_id.is_empty() || user_id == crate::inbox::ME;
        let r = (|| -> R<()> {
            if own && membership == "leave" {
                let ig = ig.clone();
                let p = portal.clone();
                self.rt.block_on(async move { ig.leave_thread(&p).await })?;
                let _ = self.inbox.db().execute("UPDATE member SET membership='leave' WHERE room_id=? AND user_id=?", rusqlite::params![room, crate::inbox::ME]);
                self.set_archived(room.to_string(), true)?;
                return Ok(());
            }
            let (_, igid) = self.ig_person(user_id)?;
            if igid.is_empty() {
                return Err(EngineError::msg("this person's Instagram ID is not known here yet"));
            }
            let (ig, p) = (ig.clone(), portal.clone());
            if matches!(membership, "invite" | "join") {
                self.rt.block_on(async move { ig.add_users(&p, &[igid]).await })?;
            } else {
                self.rt.block_on(async move { ig.remove_user(&p, &igid).await })?;
                let _ = self.inbox.db().execute("UPDATE member SET membership='leave' WHERE room_id=? AND user_id=?", rusqlite::params![room, user_id]);
            }
            Ok(())
        })();
        if r.is_ok() {
            // The group as Instagram has it now (its people).
            let (ig, rm) = (self.ig_of(room), room.to_string());
            let key = portal.split('|').next().unwrap_or(&portal).to_string();
            self.rt.spawn(async move { ig.backfill(&rm, &key).await });
            self.inbox.emit("room", room, "", "", None);
        }
        Some(r)
    }

    /// Blocks or unblocks the other person of an Instagram 1:1 chat; None for other chats.
    pub(crate) fn ig_set_blocked(&self, room: &str, block: bool) -> Option<R<()>> {
        self.ig_room(room)?;
        let ig = self.ig_of(room);
        let Some(igid) = ig.dm_igid(room) else { return Some(Err(EngineError::msg("this person's Instagram ID is not known here yet"))) };
        Some(self.rt.block_on(async move { ig.set_blocked(&igid, block).await }))
    }

    /// Deletes an Instagram conversation from the account (a group is left first, or it would
    /// come back); runs in the background, as the chat goes from here at once.
    pub(crate) fn ig_delete_chat(&self, room: &str) -> bool {
        let Some(portal) = self.ig_room(room) else { return false };
        let ig = self.ig_of(room);
        let group = self.ig_is_group(room);
        let joined = !self
            .inbox
            .db()
            .query_row("SELECT membership FROM member WHERE room_id=? AND user_id=?", rusqlite::params![room, crate::inbox::ME], |r| r.get::<_, String>(0))
            .is_ok_and(|m| m == "leave");
        self.rt.spawn(async move {
            if group && joined
                && let Err(e) = ig.leave_thread(&portal).await {
                    log::warn!("instagram delete chat: leaving the group: {e}");
                }
            if let Err(e) = ig.hide_thread(&portal).await {
                log::warn!("instagram delete chat: {e}");
            }
        });
        true
    }

    /// Creates an Instagram group with people (user IDs, chats or usernames): two at least, as
    /// Instagram makes a group of three people or more (with one, it gives back the 1:1 chat).
    pub(crate) fn ig_create_group(&self, login_id: &str, name: &str, people: &[String]) -> R<String> {
        let ig = self.ig.of(login_id);
        // Logged in as the app: a group of people's Instagram IDs (ig/native/threads.rs).
        if ig.native_api().is_some() {
            let mut igids = Vec::new();
            for p in people {
                let (_, igid) = self.ig_person(p)?;
                if igid.is_empty() {
                    return Err(EngineError::msg("this person's Instagram ID is not known here yet"));
                }
                igids.push(igid);
            }
            igids.sort();
            igids.dedup();
            if igids.len() < 2 {
                return Err(EngineError::msg("an Instagram group needs at least two other people"));
            }
            let title = name.trim().to_string();
            return self.rt.block_on(async move { ig.native_create_group(&igids, &title).await });
        }
        let mut fbids = Vec::new();
        for p in people {
            let (fbid, igid) = self.ig_person(p)?;
            match fbid {
                Some(f) => fbids.push(f),
                None => return Err(EngineError::msg(crate::said::fill("Start a chat with %1$s first, then add them to a group.", &[if igid.is_empty() { p.as_str() } else { igid.as_str() }]))),
            }
        }
        fbids.sort();
        fbids.dedup();
        if fbids.len() < 2 {
            return Err(EngineError::msg("an Instagram group needs at least two other people"));
        }
        let title = name.trim().to_string();
        let room = self.rt.block_on(async move {
            let thread = ig.create_group(&fbids, &title).await?;
            ig.room_of_new_thread(&thread).await
        })?;
        if !self.ig_is_group(&room) {
            return Err(EngineError::msg("Instagram gave back a 1:1 chat, not a group"));
        }
        Ok(room)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_follow_list_without_its_people_is_an_error_not_an_empty_list() {
        let page = follows_page(&json!({ "users": [{ "pk": "5", "username": "ana" }], "next_max_id": "25", "status": "ok" })).unwrap();
        assert_eq!((page["users"].as_array().unwrap().len(), page["users"][0]["id"].as_str(), page["next"].as_str()), (1, Some("5"), Some("25")));
        assert_eq!(follows_page(&json!({ "users": [], "status": "ok" })).unwrap(), json!({ "users": [] }), "nobody, said so");
        for v in [json!({ "status": "ok" }), json!({ "users": null }), json!({ "users": "x" }), Value::Null] {
            assert!(follows_page(&v).is_err(), "{v}");
        }
    }

    #[test]
    fn a_reel_is_seen_whole_when_seen_reaches_its_newest_story() {
        assert!(reel_seen_whole(&json!({ "latest_reel_media": 1700000100, "seen": 1700000100 })));
        assert!(!reel_seen_whole(&json!({ "latest_reel_media": 1700000100, "seen": 1700000050 })), "partly");
        assert!(!reel_seen_whole(&json!({ "latest_reel_media": 1700000100, "seen": 0 })));
        assert!(!reel_seen_whole(&json!({ "seen": 0 })), "no story known: not seen");
        assert!(reel_seen_whole(&json!({ "latest_reel_media": 1700000100.0, "seen": "1700000200" })));
        // No latest_reel_media: its newest item.
        assert!(!reel_seen_whole(&json!({ "seen": 10, "items": [{ "taken_at": 5 }, { "taken_at": 20 }] })));
        assert!(reel_seen_whole(&json!({ "seen": 20, "items": [{ "taken_at": 5 }, { "taken_at": 20 }] })));
        assert!(item_seen(20, 5) && item_seen(20, 20));
        assert!(!item_seen(20, 21) && !item_seen(0, 5) && !item_seen(20, 0));
    }

    fn cands(w: i64, h: i64, sizes: &[(i64, i64)]) -> Value {
        let mut list = vec![json!({ "width": w, "height": h, "url": format!("https://cdn.example/full_{w}x{h}.jpg") })];
        list.extend(sizes.iter().map(|(w, h)| json!({ "width": w, "height": h, "url": format!("https://cdn.example/{w}x{h}.jpg") })));
        json!({ "candidates": list })
    }

    // Shaped like PolarisProfilePostsQuery's answer: a reel pinned, a carousel, a photo.
    fn timeline() -> Value {
        json!({ "xdt_api__v1__feed__user_timeline_graphql_connection": {
            "edges": [
                { "node": { "pk": "111", "id": "111_9", "code": "AAA", "media_type": 2, "product_type": "clips",
                    "original_width": 1080, "original_height": 1920, "taken_at": 1700000000, "like_count": 5, "comment_count": 2,
                    "timeline_pinned_user_ids": ["9"], "caption": { "text": "un reel" },
                    "user": { "username": "someone", "profile_pic_url": "https://cdn.example/pic.jpg" },
                    "image_versions2": cands(1215, 2160, &[(1080, 1920), (480, 853), (320, 569), (1080, 1080), (480, 480)]),
                    "video_versions": [{ "width": 720, "height": 1280, "url": "https://cdn.example/v.mp4" }] } },
                { "node": { "pk": "222", "code": "BBB", "media_type": 8, "product_type": "carousel_container",
                    "timeline_pinned_user_ids": [], "like_and_view_counts_disabled": true, "caption": null,
                    "carousel_media": [
                        { "media_type": 1, "original_width": 1080, "original_height": 1350,
                          "image_versions2": cands(1080, 1350, &[(480, 600), (320, 400), (480, 480)]) },
                        { "media_type": 2, "original_width": 720, "original_height": 1280,
                          "image_versions2": cands(720, 1280, &[(480, 853)]),
                          "video_versions": [{ "width": 720, "height": 1280, "url": "https://cdn.example/c.mp4" }] } ] } },
                { "node": { "pk": 333, "code": "CCC", "media_type": 1, "product_type": "feed",
                    "image_versions2": cands(2731, 4096, &[(1080, 1620), (480, 720), (320, 480), (1080, 1080)]) } }
            ],
            "page_info": { "end_cursor": "cur1", "has_next_page": true, "has_previous_page": false, "start_cursor": null } } })
    }

    #[test]
    fn posts_page() {
        let v = timeline();
        let page = media_page(&v["xdt_api__v1__feed__user_timeline_graphql_connection"]);
        assert_eq!(page["next"], "cur1");
        let p = &page["posts"];
        assert_eq!(p.as_array().unwrap().len(), 3);
        assert_eq!(p[0]["kind"], "reel");
        assert_eq!(p[0]["url"], "https://www.instagram.com/reel/AAA/");
        assert_eq!(p[0]["video"], "https://cdn.example/v.mp4");
        assert_eq!(p[0]["image"], "https://cdn.example/full_1215x2160.jpg");
        // The grid takes a small 9:16 version, not a square crop.
        assert_eq!(p[0]["thumb"], "https://cdn.example/480x853.jpg");
        assert_eq!((p[0]["w"].as_i64(), p[0]["h"].as_i64()), (Some(1080), Some(1920)));
        assert_eq!(p[0]["pinned"], true);
        assert_eq!(p[0]["owner"], "someone");
        assert_eq!(p[0]["caption"], "un reel");
        assert_eq!(p[0]["ts"], 1_700_000_000_000i64);
        assert_eq!(p[1]["kind"], "carousel");
        assert_eq!(p[1]["pinned"], false);
        assert_eq!(p[1]["counts_hidden"], true);
        assert_eq!(p[1]["url"], "https://www.instagram.com/p/BBB/");
        assert_eq!(p[1]["thumb"], "https://cdn.example/480x600.jpg");
        assert_eq!((p[1]["w"].as_i64(), p[1]["h"].as_i64()), (Some(1080), Some(1350)));
        assert_eq!(p[1]["carousel"][1]["kind"], "video");
        assert_eq!(p[1]["carousel"][1]["video"], "https://cdn.example/c.mp4");
        assert!(p[1].get("caption").is_none());
        assert_eq!(p[2]["id"], "333");
        assert_eq!(p[2]["kind"], "image");
        assert_eq!(p[2]["image"], "https://cdn.example/1080x1620.jpg");
        assert_eq!(p[2]["thumb"], "https://cdn.example/480x720.jpg");
        assert_eq!((p[2]["w"].as_i64(), p[2]["h"].as_i64()), (Some(2731), Some(4096)));
    }

    #[test]
    fn reels_and_tagged_pages() {
        // PolarisProfileReelsTabContentQuery: the media sits in node.media.
        let v = json!({ "fetch__XDTUserDict": { "id": "9", "clips_connection": {
            "edges": [{ "node": { "__typename": "XDTClipsItem", "media": { "pk": "444", "code": "DDD", "media_type": 2, "product_type": "clips",
                "play_count": 1234, "original_width": 720, "original_height": 1280,
                "image_versions2": cands(720, 1280, &[(480, 853)]),
                "video_versions": [{ "width": 720, "height": 1280, "url": "https://cdn.example/r.mp4" }] } } }],
            "page_info": { "end_cursor": "cur2", "has_next_page": true } } } });
        let page = media_page(v.pointer("/fetch__XDTUserDict/clips_connection").unwrap());
        assert_eq!(page["posts"][0]["id"], "444");
        assert_eq!(page["posts"][0]["kind"], "reel");
        assert_eq!(page["posts"][0]["plays"], 1234);
        assert_eq!(page["next"], "cur2");
        // An empty tab, as captured: no edges and the cursor "None".
        let v = json!({ "xdt_api__v1__usertags__user_id__feed_connection": { "edges": [],
            "page_info": { "end_cursor": "None", "has_next_page": false, "has_previous_page": false, "start_cursor": null } } });
        let page = media_page(&v["xdt_api__v1__usertags__user_id__feed_connection"]);
        assert_eq!(page["posts"].as_array().unwrap().len(), 0);
        assert_eq!(page["next"], "");
        // A tagged photo by someone else, with only "id" ("<pk>_<owner>").
        let v = json!({ "edges": [{ "node": { "id": "555_8", "code": "EEE", "media_type": 1, "user": { "username": "other" },
            "image_versions2": cands(1080, 1080, &[(480, 480)]) } }], "page_info": { "end_cursor": "None", "has_next_page": true } });
        let page = media_page(&v);
        assert_eq!(page["posts"][0]["id"], "555");
        assert_eq!(page["posts"][0]["owner"], "other");
        assert_eq!(page["posts"][0]["thumb"], "https://cdn.example/480x480.jpg");
        assert_eq!(page["next"], "");
    }

    #[test]
    fn ads_are_left_out_of_feeds_and_the_cursor_kept() {
        let reel = |pk: &str| json!({ "pk": pk, "code": format!("C{pk}"), "media_type": 2, "product_type": "clips", "ad_id": null, "is_paid_partnership": false,
            "image_versions2": cands(720, 1280, &[]), "video_versions": [{ "width": 720, "height": 1280, "url": "https://cdn.example/r.mp4" }] });
        // The Reels feed: an ad among reels, marked by its ad ID and its button; a creator's
        // paid partnership stays.
        let mut ad = reel("2");
        ad["ad_id"] = json!("120211111111111111");
        ad["ad_action"] = json!("Learn more");
        let mut partner = reel("3");
        partner["is_paid_partnership"] = json!(true);
        partner["sponsor_tags"] = json!([{ "sponsor": { "username": "brand" } }]);
        let conn = json!({ "edges": [
                { "node": { "__typename": "XDTClipsItem", "media": reel("1") } },
                { "node": { "__typename": "XDTClipsItem", "media": ad } },
                { "node": { "__typename": "XDTClipsItem", "media": partner } }],
            "page_info": { "end_cursor": "cursor-after-the-ad", "has_next_page": true } });
        let page = media_page(&conn);
        let ids: Vec<&str> = page["posts"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap()).collect();
        assert_eq!(ids, ["1", "3"]);
        assert_eq!(page["next"], "cursor-after-the-ad");
        // Other ways an answer marks one: REST's "injected" with its label, ad metadata, flags,
        // the item's own ad, an ad type.
        let marked = [
            json!({ "pk": "5", "injected": { "label": "Sponsored", "show_icon": true } }),
            json!({ "pk": "5", "ad_metadata": [{ "value": "1", "type": 1 }] }),
            json!({ "pk": "5", "is_ad": true }),
            json!({ "pk": "5", "dr_ad_type": 1 }),
            json!({ "media": { "pk": "5" }, "ad": { "id": "9" } }),
            json!({ "pk": "5", "product_type": "ad" }),
            json!({ "__typename": "XDTAdMedia", "pk": "5" }),
            json!({ "pk": "5", "sponsored_label": "Sponsored" }),
        ];
        for m in &marked {
            assert!(is_ad(m), "{m}");
        }
        for m in [reel("1"), json!({ "pk": "6", "injected": null, "ad_id": "", "ad_metadata": [], "is_ad": false, "ad": null, "dr_ad_type": 0 })] {
            assert!(!is_ad(&m), "{m}");
        }
        // A page of ads only: nothing shown, still a next page.
        let conn = json!({ "edges": [{ "node": { "media": { "pk": "8", "ad_id": "1" } } }], "page_info": { "end_cursor": "c2", "has_next_page": true } });
        let page = media_page(&conn);
        assert_eq!(page["posts"].as_array().unwrap().len(), 0);
        assert_eq!(page["next"], "c2");
    }

    #[test]
    fn tab_tiles_are_partial_until_read_in_full() {
        // A reels tab tile, as captured: thumbnail and counts, no video_versions nor taken_at.
        let tile = json!({ "media": { "pk": "666", "id": "666_9", "code": "FFF", "media_type": 2, "product_type": "clips",
            "play_count": 42, "clips_tab_pinned_user_ids": ["9"], "original_width": 720, "original_height": 1280,
            "image_versions2": cands(640, 1136, &[(480, 852), (320, 568), (640, 640)]) } });
        let p = media_out(&tile);
        assert_eq!(p["kind"], "reel");
        assert_eq!(p["partial"], true);
        assert_eq!(p["pinned"], true);
        assert_eq!(p["thumb"], "https://cdn.example/480x852.jpg");
        // The same reel from GET media/{id}/info/ ("items"), complete.
        let info = json!({ "num_results": 1, "status": "ok", "items": [{ "pk": "666", "id": "666_9", "code": "FFF", "media_type": 2,
            "product_type": "clips", "play_count": 42, "ig_play_count": 42, "taken_at": 1700000000, "like_count": 3, "comment_count": 1,
            "original_width": 720, "original_height": 1280, "caption": { "pk": "1", "text": "légende" },
            "user": { "pk": "9", "username": "someone", "profile_pic_url": "https://cdn.example/pic.jpg" },
            "image_versions2": cands(640, 1136, &[(320, 568)]),
            "video_versions": [{ "type": 101, "width": 720, "height": 1280, "url": "https://cdn.example/full.mp4" }] }] });
        let p = media_out(&info["items"][0]);
        assert!(p.get("partial").is_none());
        assert_eq!(p["video"], "https://cdn.example/full.mp4");
        assert_eq!(p["caption"], "légende");
        assert_eq!(p["plays"], 42);
        assert_eq!(p["owner"], "someone");
        // A tagged carousel without its slides is partial too.
        let p = media_out(&json!({ "pk": "777", "code": "GGG", "media_type": 8, "image_versions2": cands(1080, 1350, &[]) }));
        assert_eq!(p["partial"], true);
    }
}

/// Gives tappable things their sticker's size and angle (fractions of the story), so the app
/// can make that very area tappable, as Instagram does.
fn sized(links: &mut [Value], sizes: &[(String, Value)]) {
    for (url, st) in sizes {
        if let Some(l) = links.iter_mut().find(|l| l["url"].as_str() == Some(url.as_str())) {
            for (k, out) in [("width", "w"), ("height", "h"), ("rotation", "r")] {
                if let Some(v) = st.get(k).and_then(Value::as_f64) {
                    l[out] = json!(v);
                }
            }
        }
    }
}

/// One poll sticker of a story: `{id, question, options: [{text, count}], vote, can_vote, x, y, w, h, r}`
/// (`vote`: the index the viewer chose, null when they haven't).
fn story_poll(st: &Value) -> Option<Value> {
    let p = st.get("poll_sticker")?;
    let id = match p.get("poll_id") {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return None,
    };
    let options: Vec<Value> = p
        .get("tallies")
        .and_then(Value::as_array)?
        .iter()
        .map(|t| json!({ "text": t.get("text").and_then(Value::as_str).unwrap_or(""), "count": t.get("count").and_then(Value::as_i64).unwrap_or(0) }))
        .collect();
    if options.len() < 2 {
        return None;
    }
    let f = |k: &str, d: f64| st.get(k).and_then(Value::as_f64).unwrap_or(d);
    Some(json!({
        "id": id,
        "question": p.get("question").and_then(Value::as_str).unwrap_or(""),
        "options": options,
        "vote": p.get("viewer_vote").and_then(Value::as_i64),
        "can_vote": p.get("viewer_can_vote").and_then(Value::as_bool).unwrap_or(false) && !p.get("finished").and_then(Value::as_bool).unwrap_or(false),
        "x": f("x", 0.5), "y": f("y", 0.5), "w": f("width", 0.6), "h": f("height", 0.2), "r": f("rotation", 0.0),
    }))
}

#[cfg(test)]
mod story_sticker_tests {
    use super::*;

    #[test]
    fn poll_sticker_is_read() {
        let st = json!({ "x": 0.5, "y": 0.62, "width": 0.7, "height": 0.21, "rotation": 0.0,
            "poll_sticker": { "poll_id": 17900000000000001u64, "question": "Plage ?", "viewer_can_vote": true, "viewer_vote": null, "finished": false,
                "tallies": [{ "text": "Oui", "count": 3, "font_size": 35.0 }, { "text": "Non", "count": 1, "font_size": 35.0 }] } });
        let p = story_poll(&st).unwrap();
        assert_eq!(p["id"], "17900000000000001");
        assert_eq!(p["options"][0]["count"], 3);
        assert_eq!(p["vote"], Value::Null);
        assert_eq!(p["can_vote"], true);
        assert_eq!(p["h"], 0.21);
        assert!(story_poll(&json!({ "poll_sticker": { "poll_id": "1", "tallies": [] } })).is_none());
    }

    #[test]
    fn a_first_page_of_posts_is_kept_per_account() {
        let a = super::first_page("ig.posts", "Someone");
        let again = super::first_page("ig.posts", "someone");
        let b = super::first_page("ig#2.posts", "someone");
        assert!(std::sync::Arc::ptr_eq(&a, &again));
        assert!(!std::sync::Arc::ptr_eq(&a, &b), "another account must not get the page this one read");
    }
}
