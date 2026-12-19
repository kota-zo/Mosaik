//! View-once and replayable photos and videos ("raven" items: `raven_media`, `visual_media`).
//!
//! Read (lab/ig-map §3, instagrapi's `VisualMedia`, MIT): `visual_media: {media: {media_type,
//! image_versions2, video_versions, ...}, view_mode, seen_user_ids, seen_count,
//! replay_expiring_at_us, url_expire_at_secs}`; older items put the media in `raven_media` and
//! the rest on the item. `view_mode` is "once", "replayable" or "permanent" (0, 1, 2 in the app).
//!
//! Marked seen: `POST direct_v2/visual_threads/{thread_id}/item_seen/` (`item_replayed/` for the
//! replay) with `item_ids` as a JSON list: older public clients' calls, in none of the
//! references here. Medium-low confidence: the live test checks it.

use serde_json::Value;

use super::direct::numeric_id;
use super::{Native, R, err};

/// How many times a view-once item may be watched.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ViewMode {
    Once,
    Replayable,
    /// Kept in the chat: an ordinary photo or video.
    Permanent,
}

/// A view-once item as read.
#[derive(Debug, Clone, PartialEq)]
pub struct Visual<'a> {
    /// The photo or video (`media_type`, `image_versions2`, `video_versions`).
    pub media: &'a Value,
    pub mode: ViewMode,
    /// Who saw it (pks).
    pub seen_by: Vec<String>,
}

fn mode_of(v: Option<&Value>) -> Option<ViewMode> {
    let v = v?;
    let m = v.as_str().map(str::to_ascii_lowercase).or_else(|| v.as_i64().map(|n| n.to_string()))?;
    Some(match m.as_str() {
        "replayable" | "replay" | "1" => ViewMode::Replayable,
        "permanent" | "keep_in_chat" | "2" => ViewMode::Permanent,
        // "once", "0", and anything new: the strictest.
        _ => ViewMode::Once,
    })
}

/// The view-once media of a `raven_media` or `visual_media` item (None: none in it).
pub fn visual_of(raw: &Value) -> Option<Visual<'_>> {
    let vm = raw.get("visual_media").filter(|v| v.is_object());
    // Null placeholders in one representation must not hide a populated alternative.
    let media = [vm.and_then(|v| v.get("media")), raw.get("raven_media"), vm.and_then(|v| v.get("raven_media"))]
        .into_iter().flatten().find(|m| m.is_object())?;
    let field = |k: &str| vm.and_then(|v| v.get(k)).filter(|v| !v.is_null()).or_else(|| raw.get(k));
    let mode = mode_of(field("view_mode")).unwrap_or(ViewMode::Once);
    let seen_by = field("seen_user_ids")
        .and_then(Value::as_array)
        .map(|l| l.iter().filter_map(super::direct::id_str).collect())
        .unwrap_or_default();
    Some(Visual { media, mode, seen_by })
}

/// The form of a view-once seen (or replayed) mark.
fn seen_form(device: &super::Device, user_id: &str, item_id: &str) -> Vec<(&'static str, String)> {
    vec![("item_ids", format!("[{item_id}]")), ("_uuid", device.device_id.clone()), ("_uid", user_id.to_string())]
}

impl Native {
    /// Tells Instagram a view-once item was watched (`replay`: its second, last watch).
    pub async fn visual_seen(&self, thread_id: &str, item_id: &str, replay: bool) -> R<()> {
        let tid = numeric_id(thread_id)?;
        let iid = numeric_id(item_id)?;
        let uid = self.saved_session().map(|s| s.user_id).ok_or_else(|| err("Instagram: no native session, log in again"))?;
        let path = format!("direct_v2/visual_threads/{tid}/{}/", if replay { "item_replayed" } else { "item_seen" });
        self.authed_post_form(&path, &seen_form(&self.device, &uid, iid)).await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn view_once_items_read() {
        let raw = json!({ "item_type": "raven_media", "visual_media": {
            "media": { "media_type": 1, "image_versions2": { "candidates": [{ "url": "https://example.invalid/r.jpg", "width": 720, "height": 1280 }] } },
            "view_mode": "replayable", "seen_user_ids": [2222, "3333"], "seen_count": 2 } });
        let v = visual_of(&raw).unwrap();
        assert_eq!((v.mode, v.seen_by.clone()), (ViewMode::Replayable, vec!["2222".to_string(), "3333".to_string()]));
        assert_eq!(v.media["media_type"], 1);
        let mixed = json!({"visual_media": {"media": null, "view_mode": null}, "raven_media": {"media_type": 1}, "view_mode": 1});
        assert_eq!(visual_of(&mixed).unwrap().mode, ViewMode::Replayable);
        // The older form: the media on its own, the rest on the item; numbers as the app's modes.
        let old = json!({ "item_type": "raven_media", "raven_media": { "media_type": 2 }, "view_mode": 0 });
        assert_eq!(visual_of(&old).map(|v| (v.mode, v.seen_by.len())), Some((ViewMode::Once, 0)));
        assert_eq!(visual_of(&json!({ "visual_media": { "media": {}, "view_mode": "permanent" } })).unwrap().mode, ViewMode::Permanent);
        assert_eq!(visual_of(&json!({ "visual_media": { "media": {}, "view_mode": "something_new" } })).unwrap().mode, ViewMode::Once);
        assert!(visual_of(&json!({ "item_type": "raven_media" })).is_none());
        assert!(visual_of(&json!({ "visual_media": { "seen_count": 1 } })).is_none());
    }

    #[test]
    fn seen_form_lists_the_item() {
        let d = super::super::Device::generate();
        let f = seen_form(&d, "1111", "319");
        assert_eq!(f, vec![("item_ids", "[319]".to_string()), ("_uuid", d.device_id.clone()), ("_uid", "1111".to_string())]);
    }

    /// Live check of the view-once seen mark on the session `live_login` saved: marks one item
    /// (`IG_VIEW_ONCE_ITEM`) of one chat (`IG_VIEW_ONCE_THREAD`, its thread id) seen, as opening
    /// it in the app does; the sender sees it opened. Run with:
    ///   IG_LIVE_DIR=... IG_VIEW_ONCE_THREAD=<thread id> IG_VIEW_ONCE_ITEM=<item id> cargo test --lib ig::native::visual::tests::live_view_once_seen -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "tells Instagram a view-once item was opened"]
    async fn live_view_once_seen() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let (Ok(dir), Ok(thread), Ok(item)) = (std::env::var("IG_LIVE_DIR"), std::env::var("IG_VIEW_ONCE_THREAD"), std::env::var("IG_VIEW_ONCE_ITEM")) else {
            return println!("(set IG_LIVE_DIR, IG_VIEW_ONCE_THREAD and IG_VIEW_ONCE_ITEM)");
        };
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        match n.visual_seen(&thread, &item, false).await {
            Ok(()) => println!("SEEN OK"),
            Err(e) => println!("SEEN error: {e}"),
        }
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        match n.thread(&thread, None, 20).await {
            Ok(t) => match t.items.iter().find(|i| i.item_id == item) {
                Some(i) => println!("  item now: {}", super::super::polls::shape(&i.raw, 0)),
                None => println!("  item no longer in the thread's latest page"),
            },
            Err(e) => println!("  thread read error: {e}"),
        }
    }
}
