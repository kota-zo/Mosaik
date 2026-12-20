//! Profiles, an account's Posts, Reels and Tagged tabs, its highlights, the people search,
//! following and blocking, over the app's private API: what the website's profile page does
//! with its GraphQL queries, which an account logged in as the app cannot call.
//!
//! The app's answers are the private API's own user and media objects, the same ones the
//! website's `xdt_api__v1__…` GraphQL nodes carry; they are reshaped here into the website's
//! connections (`edges` of `node`s, `page_info`) and its profile query's `{user}`, so
//! `engine_ig`'s converters read them unchanged and the app gets the same JSON.
//!
//! Endpoints and their sources (confidence):
//! - `users/{pk}/info/` (aiograpi's `user_info_v1`, MIT; seen in mautrix-meta, AGPL, facts
//!   only): the profile. High.
//! - `friendships/show/{pk}/` (aiograpi's `user_friendship_v1`): follow and block state, which
//!   the profile's answer does not carry. High.
//! - `users/{username}/usernameinfo/` (aiograpi's `user_info_by_username_v1`): an account by
//!   its exact name. High.
//! - `users/search/` (aiograpi's `search_users_v1`): the people search. High.
//! - `feed/user/{pk}/` (aiograpi's `user_medias_paginated_v1`), `usertags/{pk}/feed/`
//!   (`usertag_medias_v1_chunk`): the Posts and Tagged tabs, `max_id` paging. High.
//! - `clips/user/` (aiograpi's `user_clips_paginated_v1`, a signed POST): the Reels tab.
//!   Medium-high: the same call, its answer as the Reels feed's (`items[].media`).
//! - `highlights/{pk}/highlights_tray/` (aiograpi's `user_highlights_v1`): the highlights,
//!   `tray[]` of `{id: "highlight:…", title, cover_media.cropped_image_version}`. High.
//! - `friendships/create|destroy|block|unblock/{pk}/` (aiograpi's `user_follow`,
//!   `user_unfollow`, `user_block`, `user_unblock`, signed POSTs): their bodies as there. High.

use serde_json::{Value, json};

use super::direct::{id_str, numeric_id};
use super::{Native, R, err};

/// Items per page of a profile's tabs, as the website asks them.
const PAGE: u32 = 12;
/// People per search, about what the app's search box shows.
const SEARCH_COUNT: u32 = 30;

/// The capabilities the app says it has when it reads a highlight tray (aiograpi's
/// `config.SUPPORTED_CAPABILITIES`, MIT).
const CAPABILITIES: &str = r#"[{"value":"119.0,120.0,121.0,122.0,123.0,124.0,125.0,126.0,127.0,128.0,129.0,130.0,131.0,132.0,133.0,134.0,135.0,136.0,137.0,138.0,139.0,140.0,141.0,142.0","name":"SUPPORTED_SDK_VERSIONS"},{"value":"14","name":"FACE_TRACKER_VERSION"},{"value":"ETC2_COMPRESSION","name":"COMPRESSION"},{"value":"gyroscope_enabled","name":"gyroscope"}]"#;

/// A profile tab of the app.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tab {
    Posts,
    Reels,
    Tagged,
}

impl Tab {
    pub fn parse(tab: &str) -> Option<Self> {
        match tab {
            "posts" => Some(Tab::Posts),
            "reels" => Some(Tab::Reels),
            "tagged" => Some(Tab::Tagged),
            _ => None,
        }
    }
}

/// Whether an error of the private API says the account isn't there (deleted, or not visible
/// to this one): `authed_send` puts the HTTP status and Instagram's message in it.
pub fn is_not_found(e: &str) -> bool {
    let e = e.to_ascii_lowercase();
    e.contains("user not found") || e.contains("http 404")
}

/// The query of `users/{pk}/info/`: the app asks its own profile as "self_profile", another
/// one as a profile opened from elsewhere (aiograpi's `user_info_v1`).
fn info_query(own: bool) -> Vec<(&'static str, String)> {
    let (entry, module) = if own { ("self_profile", "self_profile") } else { ("profile", "feed_timeline") };
    vec![("is_prefetch", "false".into()), ("entry_point", entry.into()), ("from_module", module.into()), ("is_app_start", "false".into())]
}

/// The profile's user as the website's profile query gives it: the app's user, with the
/// follow state (`friendships/show`) as its `friendship_status`, the largest HD photo as
/// `hd_profile_pic_url_info` when only `hd_profile_pic_versions` came, and the category shown
/// when the app says one without saying whether to show it.
pub fn profile_user(user: &Value, friendship: Option<&Value>) -> Value {
    let mut u = user.clone();
    let Some(o) = u.as_object_mut() else { return Value::Null };
    if let Some(f) = friendship.filter(|f| f.is_object()) {
        // The relationship's own fields only, not the answer's `status`.
        let mut f = f.clone();
        if let Some(fo) = f.as_object_mut() {
            fo.remove("status");
        }
        o.insert("friendship_status".into(), f);
    }
    let has_hd = o.get("hd_profile_pic_url_info").and_then(|i| i.get("url")).and_then(Value::as_str).is_some_and(|s| !s.is_empty());
    if !has_hd {
        let largest = o
            .get("hd_profile_pic_versions")
            .and_then(Value::as_array)
            .and_then(|l| l.iter().filter(|c| c.get("url").is_some()).max_by_key(|c| c.get("width").and_then(Value::as_i64).unwrap_or(0)))
            .cloned();
        if let Some(c) = largest {
            o.insert("hd_profile_pic_url_info".into(), c);
        }
    }
    if !o.contains_key("should_show_category") {
        let shown = o.get("category").and_then(Value::as_str).is_some_and(|c| !c.is_empty());
        o.insert("should_show_category".into(), json!(shown));
    }
    u
}

/// A page of the app's media feeds in the website's connection shape: `items` (the media, or
/// `{media}` as clips/user gives them), the cursor as `next_max_id` or `paging_info.max_id`,
/// and whether more come (`more_available`; a cursor alone says so when that is absent).
pub fn feed_connection(v: &Value) -> Value {
    let items = v.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
    let edges: Vec<Value> = items.into_iter().filter(Value::is_object).map(|node| json!({ "node": node })).collect();
    let cursor = ["/next_max_id", "/paging_info/max_id", "/max_id"]
        .iter()
        .find_map(|p| v.pointer(p).and_then(id_str))
        .filter(|c| c != "None")
        .unwrap_or_default();
    let more = ["/more_available", "/paging_info/more_available"].iter().find_map(|p| v.pointer(p).and_then(Value::as_bool)).unwrap_or(!cursor.is_empty());
    json!({ "edges": edges, "page_info": { "end_cursor": cursor, "has_next_page": more && !cursor.is_empty() } })
}

/// The highlight tray in the website's shape (`highlights.edges[].node`): the app's tray items
/// already are its nodes (`id`, `title`, `cover_media.cropped_image_version.url`).
pub fn highlights_connection(v: &Value) -> Value {
    let tray = v.get("tray").and_then(Value::as_array).cloned().unwrap_or_default();
    let edges: Vec<Value> = tray.into_iter().filter(Value::is_object).map(|node| json!({ "node": node })).collect();
    json!({ "highlights": { "edges": edges } })
}

/// The signed body of a profile tab's POST (`clips/user/`, aiograpi's
/// `user_clips_paginated_v1`).
fn clips_body(uuid: &str, pk: &str, max_id: &str) -> Value {
    json!({ "target_user_id": pk, "max_id": max_id, "page_size": PAGE.to_string(), "include_feed_video": "true", "_uuid": uuid })
}

/// The signed body of a follow or unfollow, as aiograpi's `user_follow`/`user_unfollow`
/// (`with_action_data`: `_uuid`, `device_id`, `radio_type`).
fn follow_body(device: &super::Device, me: &str, pk: &str, follow: bool) -> Value {
    let mut b = json!({ "_uuid": device.device_id, "device_id": device.android_id, "radio_type": "wifi-none",
                        "user_id": pk, "_uid": me, "container_module": "profile" });
    if follow {
        b["include_follow_friction_check"] = json!("1");
    }
    b
}

/// The signed body of a block or unblock from a profile (aiograpi's `user_block` /
/// `user_unblock`).
fn block_body(device: &super::Device, me: &str, pk: &str, block: bool) -> Value {
    if block {
        json!({ "surface": "profile", "is_auto_block_enabled": "false", "user_id": pk, "_uid": me, "_uuid": device.device_id })
    } else {
        json!({ "container_module": "profile", "user_id": pk, "_uid": me, "_uuid": device.device_id })
    }
}

impl Native {
    fn me(&self) -> R<String> {
        self.saved_session().map(|s| s.user_id).ok_or_else(|| err("Instagram: no native session, log in again"))
    }

    /// The account's user object (`users/{pk}/info/`).
    pub async fn user_info(&self, pk: &str) -> R<Value> {
        let pk = numeric_id(pk)?;
        let own = self.me().is_ok_and(|me| me == pk);
        let v = self.authed_get(&format!("users/{pk}/info/"), &info_query(own)).await?;
        v.get("user").filter(|u| u.is_object()).cloned().ok_or_else(|| err("Instagram: User not found"))
    }

    /// The follow and block state with an account (`friendships/show/{pk}/`): `following`,
    /// `followed_by`, `outgoing_request`, `blocking`, ...
    pub async fn friendship(&self, pk: &str) -> R<Value> {
        let pk = numeric_id(pk)?;
        self.authed_get(&format!("friendships/show/{pk}/"), &[("is_external_deeplink_profile_view", "false".into())]).await
    }

    /// The profile of an account as the website's profile query answers it: `{user}`, the user
    /// null when Instagram has none to show (deleted, or not visible to this account). Its
    /// follow state is asked alongside, except for the account's own profile.
    pub async fn profile(&self, pk: &str) -> R<Value> {
        let own = self.me().is_ok_and(|me| me == pk);
        let (info, friendship) = if own {
            (self.user_info(pk).await, None)
        } else {
            let (i, f) = tokio::join!(self.user_info(pk), self.friendship(pk));
            (i, f.ok())
        };
        match info {
            Ok(u) => Ok(json!({ "user": profile_user(&u, friendship.as_ref()) })),
            Err(e) if is_not_found(&e.to_string()) => Ok(json!({ "user": null })),
            Err(e) => Err(e),
        }
    }

    /// An account by its exact username (`users/{username}/usernameinfo/`): its user object.
    pub async fn user_by_username(&self, username: &str) -> R<Value> {
        let name = username.trim().trim_start_matches('@');
        if name.is_empty() || name.len() > 30 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_') {
            return Err(err(format!("Instagram: @{name} not found")));
        }
        match self.authed_get(&format!("users/{name}/usernameinfo/"), &[]).await {
            Ok(v) => v.get("user").filter(|u| u.is_object()).cloned().ok_or_else(|| err(format!("Instagram: @{name} not found"))),
            Err(e) if is_not_found(&e.to_string()) => Err(err(format!("Instagram: @{name} not found"))),
            Err(e) => Err(e),
        }
    }

    /// Accounts matching a name, as the app's search box finds them (`users/search/`).
    pub async fn search_users(&self, query: &str) -> R<Vec<Value>> {
        let v = self.authed_get("users/search/", &[("query", query.to_string()), ("count", SEARCH_COUNT.to_string())]).await?;
        Ok(v.get("users").and_then(Value::as_array).cloned().unwrap_or_default())
    }

    /// One page of an account's Posts, Reels or Tagged tab in the website's connection shape
    /// (`max_id` empty for the first page).
    pub async fn profile_tab(&self, pk: &str, tab: Tab, max_id: &str) -> R<Value> {
        let pk = numeric_id(pk)?;
        let mut q: Vec<(&str, String)> = vec![];
        if !max_id.is_empty() {
            q.push(("max_id", max_id.to_string()));
        }
        let v = match tab {
            Tab::Posts => {
                q.push(("count", PAGE.to_string()));
                self.authed_get(&format!("feed/user/{pk}/"), &q).await?
            }
            Tab::Tagged => self.authed_get(&format!("usertags/{pk}/feed/"), &q).await?,
            Tab::Reels => self.authed_post_signed("clips/user/", &clips_body(&self.device.device_id, pk, max_id)).await?,
        };
        Ok(feed_connection(&v))
    }

    /// An account's highlights in the website's shape (`highlights/{pk}/highlights_tray/`).
    pub async fn highlights(&self, pk: &str) -> R<Value> {
        let pk = numeric_id(pk)?;
        let q = [("supported_capabilities_new", CAPABILITIES.to_string()), ("phone_id", self.device.phone_id.clone())];
        Ok(highlights_connection(&self.authed_get(&format!("highlights/{pk}/highlights_tray/"), &q).await?))
    }

    /// Follows or unfollows an account (unfollowing also withdraws a request): the
    /// `friendship_status` Instagram answers.
    pub async fn set_follow(&self, pk: &str, follow: bool) -> R<Value> {
        let pk = numeric_id(pk)?;
        let me = self.me()?;
        let path = format!("friendships/{}/{pk}/", if follow { "create" } else { "destroy" });
        let v = self.authed_post_signed(&path, &follow_body(&self.device, &me, pk, follow)).await?;
        v.get("friendship_status").filter(|f| f.is_object()).cloned().ok_or_else(|| err("Instagram did not answer"))
    }

    /// Blocks or unblocks an account: the `friendship_status` Instagram answers.
    pub async fn set_blocked(&self, pk: &str, block: bool) -> R<Value> {
        let pk = numeric_id(pk)?;
        let me = self.me()?;
        let path = format!("friendships/{}/{pk}/", if block { "block" } else { "unblock" });
        let v = self.authed_post_signed(&path, &block_body(&self.device, &me, pk, block)).await?;
        Ok(v.get("friendship_status").cloned().unwrap_or(Value::Null))
    }
}

// ---- Routing on the account: the web's GraphQL, or the app's API when it runs as the app ----

impl crate::ig::Ig {
    /// The profile query's answer for an account ID (`{user}`, null when not visible): the
    /// website's `DOC_PROFILE`, or the app's profile for an account logged in as the app.
    pub(crate) async fn profile_data(&self, igid: &str) -> R<Value> {
        if let Some(n) = self.native_api() {
            return n.profile(igid).await;
        }
        self.graphql(crate::ig::DOC_PROFILE, crate::ig::profile_vars(igid)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_are_read() {
        assert_eq!(Tab::parse("posts"), Some(Tab::Posts));
        assert_eq!(Tab::parse("reels"), Some(Tab::Reels));
        assert_eq!(Tab::parse("tagged"), Some(Tab::Tagged));
        assert_eq!(Tab::parse("saved"), None);
    }

    #[test]
    fn not_found_is_told_apart() {
        assert!(is_not_found("Instagram users/1/info/: User not found (HTTP 404)"));
        assert!(is_not_found("Instagram users/x/usernameinfo/: HTTP 404"));
        assert!(!is_not_found("Instagram users/1/info/: login_required (HTTP 403)"));
        assert!(!is_not_found("Instagram users/1/info/: Please wait a few minutes before you try again. (HTTP 429)"));
    }

    #[test]
    fn info_asks_as_the_app() {
        assert_eq!(info_query(true)[1], ("entry_point", "self_profile".to_string()));
        assert_eq!(info_query(false)[1], ("entry_point", "profile".to_string()));
        assert_eq!(info_query(false)[2], ("from_module", "feed_timeline".to_string()));
    }

    #[test]
    fn the_profile_reads_as_the_websites() {
        // users/{pk}/info/'s user and friendships/show's answer, as the app gets them.
        let user = json!({ "pk": 55, "pk_id": "55", "username": "some.one", "full_name": "Some One", "biography": "bio",
            "follower_count": 10, "following_count": 20, "media_count": 3, "mutual_followers_count": 1,
            "is_private": true, "is_verified": false, "profile_pic_url": "https://example.invalid/s.jpg",
            "hd_profile_pic_versions": [{ "width": 320, "url": "https://example.invalid/320.jpg" }, { "width": 640, "url": "https://example.invalid/640.jpg" }],
            "external_url": "https://example.invalid", "bio_links": [{ "url": "https://example.invalid/a" }],
            "category": "Artist", "latest_reel_media": 1700000000, "total_clips_count": 4, "fbid_v2": 17841400000000000u64 });
        let f = json!({ "following": true, "followed_by": false, "outgoing_request": false, "blocking": false, "status": "ok" });
        let u = profile_user(&user, Some(&f));
        assert_eq!(u["hd_profile_pic_url_info"]["url"], "https://example.invalid/640.jpg");
        assert_eq!(u["friendship_status"], json!({ "following": true, "followed_by": false, "outgoing_request": false, "blocking": false }));
        assert_eq!(u["should_show_category"], true);
        assert_eq!(u["follower_count"], 10);
        // An HD photo given is kept; a category the app says not to show stays hidden.
        let given = json!({ "hd_profile_pic_url_info": { "url": "https://example.invalid/hd.jpg" }, "hd_profile_pic_versions": [{ "width": 1, "url": "x" }],
                            "category": "Artist", "should_show_category": false });
        let u = profile_user(&given, None);
        assert_eq!((u["hd_profile_pic_url_info"]["url"].as_str(), u["should_show_category"].as_bool()), (Some("https://example.invalid/hd.jpg"), Some(false)));
        assert!(u.get("friendship_status").is_none());
        assert_eq!(profile_user(&Value::Null, None), Value::Null);
    }

    #[test]
    fn feeds_read_as_connections() {
        // feed/user and usertags: the media in items, next_max_id and more_available.
        let posts = json!({ "items": [{ "pk": 1, "code": "A" }, { "pk": 2, "code": "B" }], "next_max_id": "2_55", "more_available": true, "status": "ok" });
        let c = feed_connection(&posts);
        assert_eq!(c["edges"].as_array().unwrap().len(), 2);
        assert_eq!(c["edges"][1]["node"]["code"], "B");
        assert_eq!(c["page_info"], json!({ "end_cursor": "2_55", "has_next_page": true }));
        // clips/user: {media} items, paging_info.
        let reels = json!({ "items": [{ "media": { "pk": 3, "product_type": "clips" } }], "paging_info": { "max_id": "QVFE", "more_available": false } });
        let c = feed_connection(&reels);
        assert_eq!(c["edges"][0]["node"]["media"]["pk"], 3);
        assert_eq!(c["page_info"], json!({ "end_cursor": "QVFE", "has_next_page": false }));
        // The end: no cursor, or a cursor without more_available said.
        assert_eq!(feed_connection(&json!({ "items": [], "more_available": false }))["page_info"]["has_next_page"], false);
        assert_eq!(feed_connection(&json!({ "items": [], "next_max_id": "9" }))["page_info"]["has_next_page"], true);
        assert_eq!(feed_connection(&json!({ "items": [], "next_max_id": "None", "more_available": true }))["page_info"]["has_next_page"], false);
    }

    #[test]
    fn app_pages_give_the_same_posts_as_the_web() {
        // The reshaped page goes through the website's converter, as engine_ig reads it.
        let v = json!({ "items": [
            { "pk": "11", "id": "11_55", "code": "Ab", "media_type": 1, "taken_at": 1700000000, "like_count": 4,
              "image_versions2": { "candidates": [{ "url": "https://example.invalid/1.jpg", "width": 1080, "height": 1350 }] } },
            { "pk": "12", "code": "Ad", "media_type": 1, "ad_id": "999" },
        ], "next_max_id": "11_55", "more_available": true });
        let page = crate::engine_ig::media_page(&feed_connection(&v));
        assert_eq!(page["posts"].as_array().unwrap().len(), 1, "the ad is left out");
        assert_eq!(page["posts"][0]["id"], "11");
        assert_eq!(page["posts"][0]["ts"], 1_700_000_000_000i64);
        assert_eq!(page["next"], "11_55");
        let reels = json!({ "items": [{ "media": { "pk": "21", "code": "R", "media_type": 2, "product_type": "clips",
            "video_versions": [{ "url": "https://example.invalid/r.mp4", "width": 720 }] } }], "paging_info": { "max_id": "", "more_available": false } });
        let page = crate::engine_ig::media_page(&feed_connection(&reels));
        assert_eq!((page["posts"][0]["kind"].as_str(), page["posts"][0].get("partial").is_none(), page["next"].as_str()), (Some("reel"), true, Some("")));
    }

    #[test]
    fn highlights_read_as_the_websites() {
        let v = json!({ "tray": [{ "id": "highlight:17890", "title": "Trip", "cover_media": { "cropped_image_version": { "url": "https://example.invalid/c.jpg" } } }], "status": "ok" });
        let c = highlights_connection(&v);
        assert_eq!(c.pointer("/highlights/edges/0/node/id").and_then(Value::as_str), Some("highlight:17890"));
        assert_eq!(c.pointer("/highlights/edges/0/node/cover_media/cropped_image_version/url").and_then(Value::as_str), Some("https://example.invalid/c.jpg"));
        assert_eq!(highlights_connection(&json!({}))["highlights"]["edges"], json!([]));
    }

    #[test]
    fn bodies_are_the_apps() {
        let d = super::super::Device::generate();
        let f = follow_body(&d, "1111", "55", true);
        assert_eq!((f["user_id"].as_str(), f["_uid"].as_str(), f["include_follow_friction_check"].as_str()), (Some("55"), Some("1111"), Some("1")));
        assert_eq!((f["_uuid"].as_str(), f["device_id"].as_str()), (Some(d.device_id.as_str()), Some(d.android_id.as_str())));
        assert!(follow_body(&d, "1111", "55", false).get("include_follow_friction_check").is_none());
        let b = block_body(&d, "1111", "55", true);
        assert_eq!((b["surface"].as_str(), b["is_auto_block_enabled"].as_str()), (Some("profile"), Some("false")));
        let u = block_body(&d, "1111", "55", false);
        assert_eq!((u["container_module"].as_str(), u.get("surface")), (Some("profile"), None));
        let c = clips_body(&d.device_id, "55", "");
        assert_eq!((c["target_user_id"].as_str(), c["page_size"].as_str(), c["include_feed_video"].as_str()), (Some("55"), Some("12"), Some("true")));
        assert!(serde_json::from_str::<Value>(CAPABILITIES).unwrap().as_array().is_some_and(|a| a.len() == 4));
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

    /// Which of the fields the profile screen reads came (never their values).
    fn fields_given(u: &Value) -> String {
        let keys = ["username", "full_name", "biography", "follower_count", "following_count", "media_count", "mutual_followers_count", "is_private",
                    "is_verified", "hd_profile_pic_url_info", "profile_pic_url", "friendship_status", "latest_reel_media", "total_clips_count",
                    "external_url", "bio_links", "category", "should_show_category", "fbid_v2"];
        keys.iter().map(|k| format!("{k}:{}", if u.get(*k).is_some_and(|v| !v.is_null()) { "y" } else { "-" })).collect::<Vec<_>>().join(" ")
    }

    /// Reads, on the session `native::tests::live_login` saved, the account's own profile and
    /// `test_account`'s (or `IG_LIVE_PROFILE`'s): the name lookup, the profile (which fields
    /// came), the follow state's keys, the first two pages of the Posts tab and the first of
    /// Reels and Tagged (counts, whether videos and a cursor came), the highlights (count), and
    /// the people search (count, whether the name is among them). Reads only; prints counts
    /// and field names, never names, captions or links. Run with:
    ///   IG_LIVE_DIR=... cargo test --lib ig::native::profile::tests::live_profile_probe -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_profile_probe() {
        let Some(n) = live_native() else { return };
        let pause = || tokio::time::sleep(std::time::Duration::from_millis(1500));
        let me = n.saved_session().unwrap().user_id;
        let other = std::env::var("IG_LIVE_PROFILE").unwrap_or_else(|_| crate::ig::native::TEST_ACCOUNT.into());
        let other_pk = match n.user_by_username(&other).await {
            Ok(u) => {
                println!("USERNAMEINFO: found, pk given: {}", u.get("pk").and_then(id_str).is_some());
                u.get("pk").and_then(id_str)
            }
            Err(e) => {
                println!("USERNAMEINFO error: {e}");
                None
            }
        };
        pause().await;
        for (label, pk) in [("own", Some(me.clone())), ("other", other_pk)] {
            let Some(pk) = pk else { continue };
            match n.profile(&pk).await {
                Ok(d) => println!("PROFILE {label}: user given: {}; {}", d["user"].is_object(), fields_given(&d["user"])),
                Err(e) => println!("PROFILE {label} error: {e}"),
            }
            pause().await;
            if label == "other" {
                match n.friendship(&pk).await {
                    Ok(f) => println!("FRIENDSHIP keys: {:?}", f.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default()),
                    Err(e) => println!("FRIENDSHIP error: {e}"),
                }
                pause().await;
            }
            for (tab, pages) in [(Tab::Posts, 2), (Tab::Reels, 1), (Tab::Tagged, 1)] {
                let mut next = String::new();
                for page in 0..pages {
                    match n.profile_tab(&pk, tab, &next).await {
                        Ok(c) => {
                            let p = crate::engine_ig::media_page(&c);
                            let posts = p["posts"].as_array().cloned().unwrap_or_default();
                            let videos = posts.iter().filter(|x| x.get("video").is_some()).count();
                            let partial = posts.iter().filter(|x| x.get("partial").is_some()).count();
                            println!("TAB {label} {tab:?} page {page}: {} edges, {} posts, {videos} with a video, {partial} partial, next: {}",
                                c["edges"].as_array().map_or(0, Vec::len), posts.len(), !p["next"].as_str().unwrap_or("").is_empty());
                            next = p["next"].as_str().unwrap_or("").to_string();
                        }
                        Err(e) => println!("TAB {label} {tab:?} error: {e}"),
                    }
                    pause().await;
                    if next.is_empty() {
                        break;
                    }
                }
            }
            match n.highlights(&pk).await {
                Ok(h) => {
                    let edges = h.pointer("/highlights/edges").and_then(Value::as_array).cloned().unwrap_or_default();
                    let covers = edges.iter().filter(|e| e.pointer("/node/cover_media/cropped_image_version/url").is_some()).count();
                    let ids = edges.iter().filter(|e| e.pointer("/node/id").and_then(Value::as_str).is_some_and(|i| i.starts_with("highlight:"))).count();
                    println!("HIGHLIGHTS {label}: {} ({covers} with a cover, {ids} with a highlight: id)", edges.len());
                }
                Err(e) => println!("HIGHLIGHTS {label} error: {e}"),
            }
            pause().await;
        }
        match n.search_users(&other).await {
            Ok(users) => {
                let exact = users.iter().any(|u| u.get("username").and_then(Value::as_str).is_some_and(|x| x.eq_ignore_ascii_case(&other)));
                let with_pk = users.iter().filter(|u| u.get("pk").and_then(id_str).is_some()).count();
                println!("SEARCH: {} people ({with_pk} with a pk), the name among them: {exact}", users.len());
            }
            Err(e) => println!("SEARCH error: {e}"),
        }
    }

    /// Follows `test_account` and unfollows it again (or the other way round when already
    /// followed), then the same with blocking: blocking ends following both ways, so it runs
    /// only with `IG_LIVE_BLOCK=1`. Acts only when `IG_LIVE_TARGET=test_account`. Prints the
    /// follow state's flags after each step. Run with:
    ///   IG_LIVE_DIR=... IG_LIVE_TARGET=test_account [IG_LIVE_BLOCK=1] cargo test --lib ig::native::profile::tests::live_follow_block -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "follows, unfollows (and blocks) an account on the live servers"]
    async fn live_follow_block() {
        if std::env::var("IG_LIVE_TARGET").as_deref() != Ok(crate::ig::native::TEST_ACCOUNT) {
            return println!("(set IG_LIVE_TARGET=test_account: the only account this may act on)");
        }
        let Some(n) = live_native() else { return };
        let pause = || tokio::time::sleep(std::time::Duration::from_secs(3));
        let pk = match n.user_by_username(crate::ig::native::TEST_ACCOUNT).await.map(|u| u.get("pk").and_then(id_str)) {
            Ok(Some(pk)) => pk,
            other => return println!("USERNAMEINFO: no pk ({:?})", other.err().map(|e| e.to_string())),
        };
        let flags = |f: &Value| format!("following={} requested={} blocking={}", f["following"], f["outgoing_request"], f["blocking"]);
        let was = match n.friendship(&pk).await {
            Ok(f) => f["following"].as_bool().unwrap_or(false) || f["outgoing_request"].as_bool().unwrap_or(false),
            Err(e) => return println!("FRIENDSHIP error: {e}"),
        };
        println!("following before: {was}");
        for follow in [!was, was] {
            pause().await;
            match n.set_follow(&pk, follow).await {
                Ok(f) => println!("{} -> {}", if follow { "FOLLOW" } else { "UNFOLLOW" }, flags(&f)),
                Err(e) => println!("{} error: {e}", if follow { "FOLLOW" } else { "UNFOLLOW" }),
            }
        }
        if std::env::var("IG_LIVE_BLOCK").as_deref() != Ok("1") {
            return println!("(blocking not tried: set IG_LIVE_BLOCK=1)");
        }
        for block in [true, false] {
            pause().await;
            match n.set_blocked(&pk, block).await {
                Ok(f) => println!("{} -> {}", if block { "BLOCK" } else { "UNBLOCK" }, flags(&f)),
                Err(e) => println!("{} error: {e}", if block { "BLOCK" } else { "UNBLOCK" }),
            }
        }
    }
}
