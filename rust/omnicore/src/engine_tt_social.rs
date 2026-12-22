// TikTok besides its chats: the For You feed to scroll, a video's comments and a sound's page,
// as tiktok.com shows them. The feed and the comments are read here with the session (tiktok.com
// answers those without its page's signature). What tiktok.com takes only from its own page
// (a like, a comment written or deleted, a favourite, a repost, a sound's videos) the app sends
// from that page, which signs it itself as for a tap in it (TikTokPage.kt); its answers are
// read here into the shapes the app shows (the same as Instagram's posts and comments).
//
// Endpoints (captured on tiktok.com with the lab's test account, 29 Nov. 2026). The reads
// carry only what they need: with more (`app_name`, `device_platform` on comments) tiktok.com
// wants its page's signature and answers nothing.
//   GET  api/recommend/item_list/?aid=1988&count=…            For You (no cursor: new each time)
//   GET  api/comment/list/?aweme_id=…&count=…&cursor=…         comments, most liked first
//   GET  api/comment/list/reply/?item_id=…&comment_id=…        replies
//   page POST api/commit/item/digg/?aweme_id=…&type=1|0       like, unlike
//   page POST api/comment/publish/?aweme_id=…&text=…&text_extra=[]&reply_id=…&reply_to_reply_id=0
//   page POST api/comment/delete/?cid=…
//   page POST api/comment/digg/?aweme_id=…&cid=…&digg_type=1|2&channel_id=0 like, unlike a comment
//   page GET  api/item/detail/?itemId=…                        one video, with whether it is liked
//
// The writes, as tiktok.com's video page sends them (seen with the lab's test account B on its
// own video, 3 Dec. 2026): no body, the text in the query, the page's usual parameters and
// from_page=video; the page's own code adds its signature and headers. A reply to a reply
// names the thread's comment in reply_id and the reply in reply_to_reply_id. The page signs
// only once its security code has started (window.MSSDK_INITIALIZED): /explore never starts
// it, and unsigned writes get an empty answer, so the app's hidden page is /setting.
//   page POST api/item/collect/?itemId=…&secUid=<author>&action=1|2  favourite, not
//   page POST tiktok/v1/upvote/publish?item_id=… (and …/delete) repost, undo
//   page GET  api/music/detail/?musicId=…  ·  api/music/item_list/?musicID=…&count=30&cursor=…
//
// Profiles, the Following feed and search (seen on tiktok.com with the lab's test account,
// 1 Dec. 2026):
//   GET  @<username>              the profile page: its data (webapp.user-detail: the account,
//                                 its counts) is in the HTML. Its `relation` stayed 0 right
//                                 after a follow (the page's own button too), so the app keeps
//                                 what the follow answered
//   page GET api/post/item_list/?secUid=…&count=30&cursor=…&coverFormat=2&from_page=user
//                                 an account's videos. Without the page's signature and its
//                                 usual parameters (device, browser, region: TikTokPage.kt
//                                 adds them from the page) TikTok answers an empty body; then
//                                 the latest ones come from the embed below
//   GET  embed/@<username>        TikTok's creator embed (no login): its latest videos
//   GET  api/following/item_list/?count=9&cursor=…&level=1&pullType=1   Following feed (the
//                                 same answer signed by the page or not)
//   page GET api/search/user/full/?keyword=…&cursor=…     accounts
//   page GET api/search/item/full/?keyword=…&count=12&cursor=…&offset=…&search_id=<rid of the
//                                 first page>&web_search_code=…    videos (the page's usual
//                                 parameters too, else an empty body)
//   page POST api/commit/follow/user/?user_id=…&sec_user_id=…&type=1|0&action_type=1|0&from=18
//                                 &from_page=user&fromWeb=1&channel_id=0&from_pre=0, no body:
//                                 answers follow_status (1 followed, 0 not)

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};

type R<T> = Result<T, EngineError>;

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn n(v: &Value, k: &str) -> i64 {
    match v.get(k) {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        Some(Value::Bool(b)) => *b as i64,
        _ => 0,
    }
}

/// A picture's link: a string, or `{url_list | urlList: […]}`.
fn pic(v: &Value) -> String {
    if let Some(u) = v.as_str() {
        return u.to_string();
    }
    for k in ["url_list", "urlList"] {
        if let Some(u) = v.get(k).and_then(|l| l.get(0)).and_then(Value::as_str) {
            return u.to_string();
        }
    }
    String::new()
}

fn digits(id: &str, what: &str) -> R<String> {
    let id = id.trim();
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(EngineError::msg(format!("no {what}")));
    }
    Ok(id.to_string())
}

/// A sound as the app shows it under a video (the same fields as Instagram's).
pub(crate) fn music_out(m: &Value) -> Value {
    if s(m, "id").is_empty() {
        return Value::Null;
    }
    let cover = [s(m, "coverMedium"), s(m, "coverLarge"), s(m, "coverThumb")].into_iter().find(|c| !c.is_empty()).unwrap_or_default();
    json!({
        "id": s(m, "id"), "asset_id": "", "title": s(m, "title"), "artist": s(m, "authorName"), "cover": cover,
        "audio": s(m, "playUrl"), "duration_ms": n(m, "duration") * 1000, "explicit": false,
        "original": m.get("original").and_then(Value::as_bool).unwrap_or(false), "start_ms": 0, "snippet_ms": 0,
        "network": "tiktok",
    })
}

/// A video (or photo post) of tiktok.com's web lists, as the app shows a reel.
pub(crate) fn item_out(it: &Value) -> Option<Value> {
    let id = s(it, "id");
    if id.is_empty() {
        return None;
    }
    let a = &it["author"];
    let user = s(a, "uniqueId");
    let v = &it["video"];
    let play = s(v, "playAddr");
    let images: Vec<String> = it.pointer("/imagePost/images").and_then(Value::as_array).into_iter().flatten().map(|im| pic(&im["imageURL"])).filter(|u| !u.is_empty()).collect();
    if play.is_empty() && images.is_empty() {
        return None;
    }
    let (stats, v2) = (&it["stats"], &it["statsV2"]);
    let count = |k: &str| n(v2, k).max(n(stats, k));
    let cover = [s(v, "cover"), s(v, "originCover")].into_iter().chain(images.first().cloned()).find(|c| !c.is_empty()).unwrap_or_default();
    let carousel: Vec<Value> = if play.is_empty() { images.iter().map(|u| json!({ "kind": "image", "image": u, "video": "", "thumb": u })).collect() } else { vec![] };
    Some(json!({
        "id": id, "code": id, "url": format!("https://www.tiktok.com/@{user}/video/{id}"),
        "kind": if play.is_empty() { "carousel" } else { "reel" },
        "image": cover, "thumb": cover, "video": play, "carousel": carousel,
        "caption": s(it, "desc"), "likes": count("diggCount"), "comments": count("commentCount"), "plays": count("playCount"),
        "reposts": count("repostCount"), "ts": n(it, "createTime") * 1000, "pinned": false,
        "w": n(v, "width"), "h": n(v, "height"),
        "owner": user, "owner_pic": pic(&a["avatarThumb"]), "liked": it.get("digged").and_then(Value::as_bool).unwrap_or(false),
        "comments_off": n(it, "itemCommentStatus") != 0,
        "music": music_out(&it["music"]),
        "network": "tiktok", "author_sec_uid": s(a, "secUid"), "verified": a.get("verified").and_then(Value::as_bool).unwrap_or(false),
        "saved": it.get("collected").and_then(Value::as_bool).unwrap_or(false), "saves": count("collectCount"), "shares": count("shareCount"),
    }))
}

/// One video of `api/item/detail/` (what tiktok.com's video page reads), as [item_out].
pub(crate) fn item_detail(v: &Value) -> R<Value> {
    v.pointer("/itemInfo/itemStruct").and_then(item_out).ok_or_else(|| EngineError::msg("This video is no longer available."))
}

/// A comment as the app shows it (the same fields as Instagram's).
pub(crate) fn comment_out(c: &Value, me: &str) -> Value {
    let u = &c["user"];
    let parent = s(c, "reply_id");
    let gif = c.pointer("/image_list/0/origin_url").map(pic).unwrap_or_default();
    json!({
        "id": s(c, "cid"), "user": s(u, "unique_id"), "user_id": s(u, "uid"), "pic": pic(&u["avatar_thumb"]),
        "verified": !s(u, "custom_verify").is_empty(), "text": s(c, "text"), "ts": n(c, "create_time") * 1000,
        "likes": n(c, "digg_count"), "liked": n(c, "user_digged") == 1, "replies": n(c, "reply_comment_total"),
        "parent": if parent == "0" { String::new() } else { parent },
        "pinned": c.get("author_pin").and_then(Value::as_bool).unwrap_or(false) || n(c, "stick_position") > 0,
        "mine": !me.is_empty() && s(u, "uid") == me, "gif": gif,
    })
}

/// The JSON a tiktok.com page carries in `<script id="{id}" type="application/json">`.
pub(crate) fn page_data(html: &str, id: &str) -> Option<Value> {
    let at = html.find(&format!("id=\"{id}\""))?;
    let start = at + html[at..].find('>')? + 1;
    let end = start + html[start..].find("</script>")?;
    serde_json::from_str(&html[start..end]).ok()
}

/// A count of tiktok.com's stats: the exact one (statsV2, as text) when given.
fn stat(stats: &Value, v2: &Value, k: &str) -> i64 {
    n(v2, k).max(n(stats, k))
}

/// An account of its profile page (webapp.user-detail), shaped as an Instagram profile plus
/// network "tiktok", sec_uid, likes, friends and me. None when TikTok has no such account.
pub(crate) fn profile_out(ud: &Value, me: &str) -> Option<Value> {
    if n(ud, "statusCode") != 0 {
        return None;
    }
    let info = &ud["userInfo"];
    let u = &info["user"];
    let id = s(u, "id");
    if id.is_empty() {
        return None;
    }
    let (st, v2) = (&info["stats"], &info["statsV2"]);
    let pic = [s(u, "avatarLarger"), s(u, "avatarMedium"), s(u, "avatarThumb")].into_iter().find(|p| !p.is_empty()).unwrap_or_default();
    let link = u.pointer("/bioLink/link").and_then(Value::as_str).unwrap_or("").to_string();
    // How the account relates to the user: 1 followed by them, 2 both follow each other.
    let relation = n(u, "relation");
    Some(json!({
        "id": id, "username": s(u, "uniqueId"), "full_name": s(u, "nickname"), "biography": s(u, "signature"),
        "external_url": link, "links": [], "category": "",
        "followers": stat(st, v2, "followerCount"), "following": stat(st, v2, "followingCount"), "posts": stat(st, v2, "videoCount"),
        "likes": stat(st, v2, "heartCount"), "friends": stat(st, v2, "friendCount"),
        "private": u.get("privateAccount").and_then(Value::as_bool).unwrap_or(false) || u.get("secret").and_then(Value::as_bool).unwrap_or(false),
        "verified": u.get("verified").and_then(Value::as_bool).unwrap_or(false), "pic_hd": pic,
        "followed_by_viewer": relation == 1 || relation == 2, "follows_viewer": relation == 2,
        "mutual": 0, "has_story": false, "reels": -1,
        "network": "tiktok", "sec_uid": s(u, "secUid"), "me": !me.is_empty() && id == me,
    }))
}

/// The latest videos of TikTok's creator embed (`__FRONTITY_CONNECT_STATE__`): tiles to read in
/// full when opened (partial; their likes and comments come with [Engine::tiktok_media]).
pub(crate) fn embed_items(state: &Value) -> Vec<Value> {
    let Some(data) = state.pointer("/source/data").and_then(Value::as_object) else { return vec![] };
    let list = data.values().find_map(|d| d.get("videoList").and_then(Value::as_array)).cloned().unwrap_or_default();
    list.iter()
        .filter_map(|v| {
            let id = s(v, "id");
            let play = s(v, "playAddr");
            if id.is_empty() || play.is_empty() || v.get("privateItem").and_then(Value::as_bool).unwrap_or(false) {
                return None;
            }
            let user = s(v, "authorUniqueId");
            let cover = [s(v, "originCoverUrl"), s(v, "coverUrl")].into_iter().find(|c| !c.is_empty()).unwrap_or_default();
            Some(json!({
                "id": id, "code": id, "url": format!("https://www.tiktok.com/@{user}/video/{id}"), "kind": "reel",
                "image": cover, "thumb": cover, "video": play, "carousel": [], "caption": s(v, "desc"),
                "likes": 0, "comments": 0, "plays": n(v, "playCount"), "ts": 0, "pinned": false,
                "w": n(v, "width"), "h": n(v, "height"), "owner": user, "partial": true, "network": "tiktok",
            }))
        })
        .collect()
}

/// An account found by tiktok.com's search, shaped as Instagram's user rows plus followers,
/// sec_uid and following (the user follows it).
pub(crate) fn search_user_out(row: &Value) -> Option<Value> {
    let u = &row["user_info"];
    let id = s(u, "uid");
    if id.is_empty() {
        return None;
    }
    Some(json!({
        "id": id, "username": s(u, "unique_id"), "full_name": s(u, "nickname"), "pic": pic(&u["avatar_thumb"]),
        "verified": !s(u, "custom_verify").is_empty() || !s(u, "enterprise_verify_reason").is_empty(), "private": false,
        "followers": n(u, "follower_count"), "sec_uid": s(u, "sec_uid"), "following": n(u, "follow_status") != 0,
    }))
}

/// A video read in full ([crate::tt::Tt::video_info]), as a reel; `video_cookie` is the cookie
/// its video link wants.
pub(crate) fn media_out(id: &str, v: &Value) -> Value {
    let user = s(v, "username");
    json!({
        "id": id, "code": id, "url": format!("https://www.tiktok.com/@{user}/video/{id}"), "kind": "reel",
        "image": s(v, "cover"), "thumb": s(v, "cover"), "video": s(v, "url"), "video_cookie": s(v, "cookie"), "carousel": [],
        "caption": s(v, "desc"), "likes": n(v, "likes"), "comments": n(v, "comments"), "ts": 0, "pinned": false,
        "w": n(v, "w"), "h": n(v, "h"), "owner": user, "owner_pic": s(v, "avatar"), "network": "tiktok",
    })
}

/// The video of tiktok.com's page for one video: the `itemStruct` of its `webapp.video-detail`
/// (`webapp.reflow.video.detail` as a phone's browser gets it).
pub(crate) fn page_item(html: &str) -> R<Value> {
    let d = page_data(html, "__UNIVERSAL_DATA_FOR_REHYDRATION__").ok_or_else(|| EngineError::msg("TikTok's answer can't be read"))?;
    let scope = &d["__DEFAULT_SCOPE__"];
    // The first of the two that really holds the video (one can be there, empty).
    ["webapp.video-detail", "webapp.reflow.video.detail"]
        .iter()
        .map(|k| &scope[*k])
        .filter(|d| n(d, "statusCode") == 0)
        .filter_map(|d| d.pointer("/itemInfo/itemStruct"))
        .find(|it| !s(it, "id").is_empty())
        .cloned()
        .ok_or_else(|| EngineError::msg("This video is no longer available."))
}

/// The links a video of tiktok.com's page plays from, best first: its own, its download link,
/// then each of its qualities (H.264 first: not every phone plays the others).
pub(crate) fn video_links(it: &Value) -> Vec<String> {
    let v = &it["video"];
    let mut gears: Vec<&Value> = v.get("bitrateInfo").and_then(Value::as_array).into_iter().flatten().collect();
    gears.sort_by_key(|g| !s(g, "CodecType").starts_with("h264"));
    let mut links: Vec<String> = vec![s(v, "playAddr"), s(v, "downloadAddr")];
    for g in gears {
        links.extend(g.pointer("/PlayAddr/UrlList").and_then(Value::as_array).into_iter().flatten().filter_map(|u| u.as_str().map(str::to_string)));
    }
    let mut seen = std::collections::HashSet::new();
    links.into_iter().filter(|l| l.starts_with("https://") && seen.insert(l.clone())).collect()
}

/// The `tt_chain_token` cookie the video links of a tiktok.com page are tied to (they name it in
/// `tk=`, and its video servers answer 403 with another): the one the page set, else the one
/// sent to it. Empty when there is none.
pub(crate) fn chain_token(set_cookies: &[String], sent: &str) -> String {
    set_cookies
        .iter()
        .filter_map(|c| c.split(';').next())
        .chain(sent.split(';'))
        .map(str::trim)
        .find(|c| c.strip_prefix("tt_chain_token=").is_some_and(|v| !v.is_empty()))
        .unwrap_or("")
        .to_string()
}

/// A video of tiktok.com's page as `tiktok_video` gives it: the link it plays from and the
/// cookie that link wants, its cover, size, text, author and counts.
pub(crate) fn video_out(it: &Value, url: &str, cookie: &str) -> Value {
    let (v, a) = (&it["video"], &it["author"]);
    let cover = [s(v, "cover"), s(v, "originCover")].into_iter().find(|c| !c.is_empty()).unwrap_or_default();
    let avatar = [s(a, "avatarMedium"), s(a, "avatarThumb"), s(a, "avatarLarger")].into_iter().find(|c| !c.is_empty()).unwrap_or_default();
    json!({
        "url": url, "cookie": cookie, "cover": cover, "w": n(v, "width"), "h": n(v, "height"),
        "desc": s(it, "desc"), "author": s(a, "nickname"), "username": s(a, "uniqueId"), "avatar": avatar,
        "likes": stat(&it["stats"], &it["statsV2"], "diggCount"), "comments": stat(&it["stats"], &it["statsV2"], "commentCount"),
    })
}

/// The ID of a search's first page, which its next pages name (`search_id`).
fn search_id(v: &Value) -> String {
    let rid = s(v, "rid");
    if rid.is_empty() { v.pointer("/log_pb/impr_id").and_then(Value::as_str).unwrap_or("").to_string() } else { rid }
}

fn page_of(v: &Value, list: &str, out: impl Fn(&Value) -> Option<Value>, cursor: &str, more: &str) -> Value {
    let items: Vec<Value> = v.get(list).and_then(Value::as_array).into_iter().flatten().filter_map(out).collect();
    let has_more = n(v, more) != 0;
    let next = if has_more { s(v, cursor) } else { String::new() };
    json!({ "posts": items, "next": next })
}

#[uniffi::export]
impl Engine {
    /// TikTok's For You feed, ten videos at a time (each read is new, as on tiktok.com):
    /// `{posts, next}`, each post shaped like an Instagram reel plus network "tiktok",
    /// author_sec_uid, saved, saves, shares.
    pub fn tiktok_feed(&self, next: String) -> R<String> {
        let _ = next;
        let tt = self.tt_social();
        let v = self.rt.block_on(async move { tt.web_get("api/recommend/item_list/?aid=1988&device_platform=web_pc&count=10").await })?;
        let mut page = page_of(&v, "itemList", item_out, "cursor", "hasMore");
        // The feed has no cursor: "more" while TikTok says so.
        if n(&v, "hasMore") != 0 {
            page["next"] = json!("more");
        }
        Ok(page.to_string())
    }

    /// A video's comments ([parent] empty) or a comment's replies, twenty at a time:
    /// `{comments, next}` with the fields of `instagram_comments`.
    pub fn tiktok_comments(&self, video_id: String, parent: String, next: String) -> R<String> {
        let video = digits(&video_id, "video")?;
        let cursor = if next.is_empty() { "0".to_string() } else { digits(&next, "page")? };
        let path = if parent.is_empty() {
            format!("api/comment/list/?aid=1988&aweme_id={video}&count=20&cursor={cursor}")
        } else {
            let parent = digits(&parent, "comment")?;
            format!("api/comment/list/reply/?aid=1988&item_id={video}&comment_id={parent}&count=10&cursor={cursor}")
        };
        let tt = self.tt_social();
        let me = self.tt_social().me().unwrap_or_default();
        let v = self.rt.block_on(async move { tt.web_get(&path).await })?;
        let comments: Vec<Value> = v.get("comments").and_then(Value::as_array).into_iter().flatten().map(|c| comment_out(c, &me)).collect();
        let next = if n(&v, "has_more") != 0 { s(&v, "cursor") } else { String::new() };
        Ok(json!({ "comments": comments, "next": next }).to_string())
    }

    /// Reads what TikTok's page answered (TikTokPage.kt) into the app's shapes: `kind` is
    /// "items" (a list of videos: `{posts, next}`), "music" (a sound's detail: `{music, count}`)
    /// "comment" (a comment just written: the comment) or "item" (one video read in full from
    /// `api/item/detail/`: the post, with whether the user liked it and saved it).
    pub fn tiktok_read(&self, kind: String, raw: String) -> R<String> {
        let v: Value = serde_json::from_str(&raw).map_err(|_| EngineError::msg("TikTok's answer can't be read"))?;
        let me = self.tt_social().me().unwrap_or_default();
        let out = match kind.as_str() {
            "items" => page_of(&v, "itemList", item_out, "cursor", "hasMore"),
            "music" => {
                let mi = &v["musicInfo"];
                json!({ "music": music_out(&mi["music"]), "count": n(&mi["stats"], "videoCount") })
            }
            "comment" => comment_out(&v["comment"], &me),
            "item" => item_detail(&v)?,
            // tiktok.com's search page: accounts (`{users, next}`) or videos (`{posts, next}`).
            "search_users" => {
                let users: Vec<Value> = v.get("user_list").and_then(Value::as_array).into_iter().flatten().filter_map(search_user_out).collect();
                let next = if n(&v, "has_more") != 0 { s(&v, "cursor") } else { String::new() };
                json!({ "users": users, "next": next, "search_id": search_id(&v) })
            }
            "search_items" => {
                let mut page = page_of(&v, "item_list", item_out, "cursor", "has_more");
                page["search_id"] = json!(search_id(&v));
                page
            }
            _ => return Err(EngineError::msg("unknown TikTok answer")),
        };
        Ok(out.to_string())
    }

    /// A TikTok account's profile, by username ([username] empty: the user's own), shaped as
    /// `instagram_profile` plus network "tiktok", sec_uid, likes, friends and me.
    pub fn tiktok_profile(&self, username: String) -> R<String> {
        let tt = self.tt_social();
        let me = self.tt_social().me().unwrap_or_default();
        self.rt.block_on(async move {
            let mut who = username.trim().trim_start_matches('@').to_string();
            if who.is_empty() {
                who = match tt.my_username() {
                    Some(u) => u,
                    // Only a display name was kept: the username is in tiktok.com's own page.
                    None => {
                        let html = tt.web_page("explore").await?;
                        page_data(&html, "__UNIVERSAL_DATA_FOR_REHYDRATION__")
                            .and_then(|d| d.pointer("/__DEFAULT_SCOPE__/webapp.app-context/user/uniqueId").and_then(Value::as_str).map(str::to_string))
                            .filter(|u| !u.is_empty())
                            .ok_or_else(|| EngineError::msg("Log in to TikTok again in Mosaik to see your profile."))?
                    }
                };
            }
            if !who.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_') {
                return Err(EngineError::msg("not a TikTok username"));
            }
            let html = tt.web_page(&format!("@{who}")).await?;
            let ud = page_data(&html, "__UNIVERSAL_DATA_FOR_REHYDRATION__").map(|d| d["__DEFAULT_SCOPE__"]["webapp.user-detail"].clone()).unwrap_or(Value::Null);
            profile_out(&ud, &me).map(|p| p.to_string()).ok_or_else(|| EngineError::msg("This TikTok account isn't available."))
        })
    }

    /// An account's videos, thirty at a time: `{posts, next}` as `tiktok_feed`, without the
    /// page (the app asks tiktok.com's page first: TikTok wants its signature for this list).
    /// When TikTok answers nothing, the first page is the latest videos of its creator embed,
    /// read in full when opened.
    pub fn tiktok_videos(&self, username: String, sec_uid: String, next: String) -> R<String> {
        let cursor = if next.is_empty() { "0".to_string() } else { digits(&next, "page")? };
        let who = username.trim().trim_start_matches('@').to_string();
        if !who.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_') {
            return Err(EngineError::msg("not a TikTok username"));
        }
        let sec = percent_encoding::utf8_percent_encode(sec_uid.trim(), percent_encoding::NON_ALPHANUMERIC).to_string();
        let tt = self.tt_social();
        self.rt.block_on(async move {
            let listed = if sec.is_empty() {
                Err(EngineError::msg("no account"))
            } else {
                let path = format!("api/post/item_list/?aid=1988&app_name=tiktok_web&device_platform=web_pc&secUid={sec}&count=30&cursor={cursor}&coverFormat=2&from_page=user&needPinnedItemIds=true&post_item_list_request_type=0");
                tt.web_get(&path).await
            };
            match listed {
                Ok(v) if v.get("itemList").and_then(Value::as_array).is_some_and(|l| !l.is_empty()) => Ok(page_of(&v, "itemList", item_out, "cursor", "hasMore").to_string()),
                // Further pages: an empty one keeps TikTok's cursor when it says there is more.
                Ok(v) if cursor != "0" => {
                    let mut p = page_of(&v, "itemList", item_out, "cursor", "hasMore");
                    if p["next"].as_str() == Some(cursor.as_str()) {
                        p["next"] = json!("");
                    }
                    Ok(p.to_string())
                }
                Err(e) if cursor != "0" => Err(e),
                _ => {
                    if who.is_empty() {
                        return Ok(json!({ "posts": [], "next": "" }).to_string());
                    }
                    let html = tt.web_page(&format!("embed/@{who}")).await?;
                    let posts = page_data(&html, "__FRONTITY_CONNECT_STATE__").map(|st| embed_items(&st)).unwrap_or_default();
                    Ok(json!({ "posts": posts, "next": "" }).to_string())
                }
            }
        })
    }

    /// TikTok's Following feed (the videos of the accounts the user follows), as `tiktok_feed`.
    pub fn tiktok_following(&self, next: String) -> R<String> {
        let cursor = if next.is_empty() { "0".to_string() } else { digits(&next, "page")? };
        let tt = self.tt_social();
        let v = self.rt.block_on(async move {
            tt.web_get(&format!("api/following/item_list/?aid=1988&device_platform=web_pc&count=9&cursor={cursor}&level=1&pullType={}&from_page=following", if cursor == "0" { 1 } else { 2 })).await
        })?;
        Ok(page_of(&v, "itemList", item_out, "cursor", "hasMore").to_string())
    }

    /// A TikTok video read in full (from its public page), as a reel: the tile of a list that
    /// gave only its picture and video.
    pub fn tiktok_media(&self, video_id: String) -> R<String> {
        let id = digits(&video_id, "video")?;
        let tt = self.tt_social();
        let v = self.rt.block_on({
            let id = id.clone();
            async move { tt.video_info(&id).await }
        })?;
        Ok(media_out(&id, &v).to_string())
    }

    /// The Cookie header TikTok's video servers want for the feed's videos (with its referrer).
    pub fn tiktok_video_cookie(&self) -> String {
        self.tt_social().video_cookie()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_comments_and_sounds() {
        let feed = json!({ "hasMore": true, "itemList": [
            { "id": "7712715749621615878", "desc": "hello", "createTime": 1793890595, "digged": true, "collected": false, "itemCommentStatus": 0,
              "author": { "uniqueId": "someone", "secUid": "MS4w", "avatarThumb": "https://p16/a.jpg", "verified": false },
              "stats": { "diggCount": 468700, "commentCount": 274, "playCount": 2800000, "shareCount": 55700, "collectCount": 16700 },
              "statsV2": { "diggCount": "468700", "commentCount": "274", "playCount": "2800000", "repostCount": "3", "collectCount": "16668" },
              "video": { "playAddr": "https://v16/v.mp4", "cover": "https://p16/c.jpg", "width": 576, "height": 1024 },
              "music": { "id": "7655809431465380624", "title": "Originalton", "authorName": "someone", "coverMedium": "https://p16/m.jpg", "playUrl": "https://sf16/m.mp3", "duration": 8, "original": true } },
            { "id": "1", "author": {}, "video": {} },
            { "id": "2", "author": { "uniqueId": "x" }, "video": {}, "imagePost": { "images": [{ "imageURL": { "urlList": ["https://p16/i1.jpg"] } }] } }
        ]});
        let page = page_of(&feed, "itemList", item_out, "cursor", "hasMore");
        let posts = page["posts"].as_array().unwrap();
        assert_eq!(posts.len(), 2, "a video without anything to show is left out");
        let p = &posts[0];
        assert_eq!(p["kind"], "reel");
        assert_eq!(p["url"], "https://www.tiktok.com/@someone/video/7712715749621615878");
        assert_eq!(p["likes"], 468700);
        assert_eq!(p["saves"], 16700);
        assert_eq!(p["reposts"], 3);
        assert_eq!(p["ts"], 1793890595000i64);
        assert_eq!(p["liked"], true);
        assert_eq!(p["music"]["artist"], "someone");
        assert_eq!(p["music"]["duration_ms"], 8000);
        assert_eq!(p["music"]["original"], true);
        assert_eq!(posts[1]["kind"], "carousel");
        assert_eq!(posts[1]["carousel"][0]["image"], "https://p16/i1.jpg");

        let c = json!({ "cid": "77", "text": "hi", "create_time": 1795993587, "digg_count": 2, "user_digged": 1, "reply_comment_total": 4,
            "reply_id": "0", "author_pin": false, "user": { "uid": "9", "unique_id": "me_here", "avatar_thumb": { "url_list": ["https://p16/u.jpg"] }, "custom_verify": "" } });
        let o = comment_out(&c, "9");
        assert_eq!(o["id"], "77");
        assert_eq!(o["liked"], true);
        assert_eq!(o["mine"], true);
        assert_eq!(o["parent"], "");
        assert_eq!(o["ts"], 1795993587000i64);
        assert_eq!(o["pic"], "https://p16/u.jpg");
        let reply = comment_out(&json!({ "cid": "78", "reply_id": "77", "user": { "uid": "8" } }), "9");
        assert_eq!(reply["parent"], "77");
        assert_eq!(reply["mine"], false);
    }

    #[test]
    fn one_video_in_full_and_a_comment_just_written() {
        let detail = json!({ "statusCode": 0, "status_code": 0, "itemInfo": { "itemStruct": {
            "id": "7715019131703020822", "desc": "", "createTime": 1796292693, "digged": true, "collected": false,
            "author": { "uniqueId": "someone", "secUid": "MS4w" }, "stats": { "diggCount": 1, "commentCount": 0 },
            "video": { "playAddr": "https://v16/v.mp4", "cover": "https://p16/c.jpg", "width": 720, "height": 1280 } } } });
        let p = item_detail(&detail).unwrap();
        assert_eq!(p["id"], "7715019131703020822");
        assert_eq!(p["liked"], true);
        assert_eq!(p["likes"], 1);
        assert_eq!(p["network"], "tiktok");
        assert!(item_detail(&json!({ "statusCode": 0, "itemInfo": {} })).is_err());
        // The answer of api/comment/publish/: the comment under "comment".
        let written = json!({ "status_code": 0, "status_msg": "Comment sent successfully", "comment": { "cid": "7715020028337013526",
            "reply_id": "7715020006497338134", "reply_to_reply_id": "0", "text": "Test Mosaik reply", "create_time": 1796293150,
            "digg_count": 0, "user_digged": 0, "user": { "uid": "5", "unique_id": "tester" } } });
        let c = comment_out(&written["comment"], "5");
        assert_eq!(c["id"], "7715020028337013526");
        assert_eq!(c["parent"], "7715020006497338134");
        assert_eq!(c["text"], "Test Mosaik reply");
        assert_eq!(c["mine"], true);
    }

    #[test]
    fn profiles_embeds_and_search() {
        let data = json!({ "__DEFAULT_SCOPE__": { "webapp.user-detail": { "statusCode": 0, "userInfo": {
            "user": { "id": "42", "uniqueId": "someone", "nickname": "Some One", "signature": "hi", "secUid": "MS4w", "verified": true,
                      "privateAccount": false, "relation": 2, "avatarLarger": "https://p16/big.jpg", "bioLink": { "link": "https://example.org" } },
            "stats": { "followerCount": 97300000, "followingCount": 2, "heartCount": 470000000, "videoCount": 1509 },
            "statsV2": { "followerCount": "97315322", "followingCount": "2", "heartCount": "469997751", "videoCount": "1509" } } } } });
        let html = format!("<html><script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\" type=\"application/json\">{data}</script><script>x</script></html>");
        let d = page_data(&html, "__UNIVERSAL_DATA_FOR_REHYDRATION__").unwrap();
        let p = profile_out(&d["__DEFAULT_SCOPE__"]["webapp.user-detail"], "42").unwrap();
        assert_eq!(p["username"], "someone");
        assert_eq!(p["followers"], 97315322, "the exact count");
        assert_eq!(p["likes"], 470000000);
        assert_eq!(p["external_url"], "https://example.org");
        assert_eq!(p["followed_by_viewer"], true);
        assert_eq!(p["follows_viewer"], true);
        assert_eq!(p["me"], true);
        assert!(profile_out(&json!({ "statusCode": 10221, "userInfo": {} }), "").is_none(), "no such account");
        assert!(page_data("<html></html>", "__UNIVERSAL_DATA_FOR_REHYDRATION__").is_none());

        let st = json!({ "source": { "data": { "/embed/@someone": { "videoList": [
            { "id": "7", "desc": "a", "coverUrl": "https://p16/c.jpg", "playAddr": "https://v16/v.mp4", "playCount": 12, "width": 720, "height": 1280, "authorUniqueId": "someone" },
            { "id": "8", "playAddr": "", "authorUniqueId": "someone" },
            { "id": "9", "playAddr": "https://v16/p.mp4", "privateItem": true } ] } } } });
        let items = embed_items(&st);
        assert_eq!(items.len(), 1, "nothing to play, or private: left out");
        assert_eq!(items[0]["url"], "https://www.tiktok.com/@someone/video/7");
        assert_eq!(items[0]["partial"], true);
        assert_eq!(items[0]["plays"], 12);

        let row = json!({ "user_info": { "uid": "5", "unique_id": "cats", "nickname": "Cats", "avatar_thumb": { "url_list": ["https://p16/a.jpg"] },
            "custom_verify": "", "enterprise_verify_reason": "", "follower_count": 2700000, "sec_uid": "MS4x", "follow_status": 1 } });
        let u = search_user_out(&row).unwrap();
        assert_eq!(u["username"], "cats");
        assert_eq!(u["pic"], "https://p16/a.jpg");
        assert_eq!(u["following"], true);
        assert_eq!(u["verified"], false);
        assert_eq!(search_id(&json!({ "rid": "R1", "log_pb": { "impr_id": "R2" } })), "R1");
        assert_eq!(search_id(&json!({ "log_pb": { "impr_id": "R2" } })), "R2");

        let m = media_out("7", &json!({ "url": "https://v16/v.mp4", "cover": "https://p16/c.jpg", "desc": "a", "username": "someone", "likes": 3, "comments": 1, "w": 720, "h": 1280 }));
        assert_eq!(m["video"], "https://v16/v.mp4");
        assert_eq!(m["likes"], 3);
        assert!(m.get("partial").is_none());
    }

    /// A video's public page (as tiktok.com served it on 6 Dec. 2026, when its embed player API
    /// started answering 40302 "embed request rejected"): its links, best first, and the
    /// tt_chain_token they are tied to.
    #[test]
    fn a_videos_page_gives_its_links_and_the_cookie_they_want() {
        let play = "https://v16-webapp-prime.tiktok.com/video/tos/alisg/a/?a=1988&tk=tt_chain_token";
        let item = json!({
            "id": "7710348513128828191", "desc": "top 10", "createTime": "1796427247",
            "video": { "id": "7710348513128828191", "width": "720", "height": "1280", "cover": "https://p16-common-sign.tiktokcdn-eu.com/c.jpeg",
                "playAddr": play, "downloadAddr": "https://v16-webapp-prime.tiktok.com/video/tos/alisg/d/",
                "bitrateInfo": [
                    { "CodecType": "h265_hvc1", "PlayAddr": { "UrlList": ["https://v16-webapp-prime.tiktok.com/h265/", "http://insecure/"] } },
                    { "CodecType": "h264", "PlayAddr": { "UrlList": [play, "https://v19-webapp-prime.tiktok.com/h264/"] } } ] },
            "author": { "uniqueId": "tiktok", "nickname": "TikTok", "avatarThumb": "https://p16/a.jpeg" },
            "stats": { "diggCount": 19300, "commentCount": 5176 }, "statsV2": { "diggCount": "19300", "commentCount": "5176" },
        });
        let page = |scope: Value| format!("<html><script id=\"__UNIVERSAL_DATA_FOR_REHYDRATION__\" type=\"application/json\">{}</script></html>", json!({ "__DEFAULT_SCOPE__": scope }));
        let detail = json!({ "statusCode": 0, "itemInfo": { "itemStruct": item } });
        let it = page_item(&page(json!({ "webapp.video-detail": detail }))).unwrap();
        assert_eq!(it["id"], "7710348513128828191");
        // A phone's browser gets the same video under another name.
        assert_eq!(page_item(&page(json!({ "webapp.reflow.video.detail": detail }))).unwrap()["id"], "7710348513128828191");
        assert!(page_item(&page(json!({ "webapp.video-detail": { "statusCode": 10204, "itemInfo": {} } }))).is_err(), "a deleted video");
        assert!(page_item("<html>blocked</html>").is_err());

        assert_eq!(
            video_links(&it),
            vec![
                play.to_string(),
                "https://v16-webapp-prime.tiktok.com/video/tos/alisg/d/".to_string(),
                "https://v19-webapp-prime.tiktok.com/h264/".to_string(),
                "https://v16-webapp-prime.tiktok.com/h265/".to_string(),
            ],
            "its own link first, then H.264 before H.265, each once, https only"
        );

        let set = vec!["ttwid=1%7Cx; path=/".to_string(), "tt_chain_token=lAew8JDe==; path=/; domain=.tiktok.com".to_string()];
        assert_eq!(chain_token(&set, ""), "tt_chain_token=lAew8JDe==", "the cookie the page set");
        assert_eq!(chain_token(&[], "sessionid=s; tt_chain_token=Old=="), "tt_chain_token=Old==", "else the session's, which the page kept");
        assert_eq!(chain_token(&set, "tt_chain_token=Old=="), "tt_chain_token=lAew8JDe==", "a new one wins");
        assert_eq!(chain_token(&["tt_chain_token=; Max-Age=0".to_string()], ""), "");

        let v = video_out(&it, play, "tt_chain_token=lAew8JDe==");
        assert_eq!(v["url"], play);
        assert_eq!(v["cookie"], "tt_chain_token=lAew8JDe==");
        assert_eq!((v["w"].as_i64(), v["h"].as_i64()), (Some(720), Some(1280)), "sizes given as text");
        assert_eq!(v["username"], "tiktok");
        assert_eq!(v["author"], "TikTok");
        assert_eq!(v["avatar"], "https://p16/a.jpeg");
        assert_eq!(v["likes"], 19300);
        assert_eq!(v["comments"], 5176);
        assert_eq!(v["cover"], "https://p16-common-sign.tiktokcdn-eu.com/c.jpeg");
        let m = media_out("7710348513128828191", &v);
        assert_eq!(m["video"], play);
        assert_eq!(m["video_cookie"], "tt_chain_token=lAew8JDe==", "a profile's tile read in full keeps its cookie");
    }
}
