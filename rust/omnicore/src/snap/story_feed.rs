//! Friends' stories for the signed-in account: the list (with what was watched already), the
//! media of one snap, and "watched" told to Snapchat. Wire formats in `story.rs`.
use super::story::{self, Receipt, StoryGroup};
use super::{Snap, transport};
use crate::inbox::now_ms;

/// Friends' stories in Mosaik. Off until watched and marked as seen live: only the listing was
/// checked against Snapchat (1 and 2 Dec 2026); the only account whose story the lab may open had none up, so
/// the media download and "watched" wait for `watches_only_the_main_accounts_story`.
/// `OMNI_SNAP_STORIES=1` turns it on for a test.
const STORIES: bool = false;

pub fn stories_enabled() -> bool {
    STORIES || std::env::var_os("OMNI_SNAP_STORIES").is_some_and(|v| v == "1")
}

pub(crate) struct Feed {
    pub groups: Vec<StoryGroup>,
    /// Snap ids this account already watched (from Snapchat's view history).
    pub watched: std::collections::HashSet<String>,
}

/// Lists the stories with the session `cookies` (the account's own and its friends'), as the
/// account's `browser`.
pub(super) async fn fetch(cookies: &str, browser: crate::client_id::Browser) -> Result<(String, Feed), String> {
    let http = transport::client(browser).map_err(|e| e.to_string())?;
    let access = transport::authorize(&http, cookies, browser).await.map_err(|e| e.to_string())?;
    let now = now_ms();
    let body = story::feed_request(&access.me, &crate::client_id::locale(), now, &story::request_id()).map_err(str::to_string)?;
    let raw = transport::story_call(&http, &access, story::FEED_PATH, body).await.map_err(|e| e.to_string())?;
    let groups = story::decode_feed(&raw).map_err(str::to_string)?;
    let body = story::view_history_request(&access.me, now, &story::request_id()).map_err(str::to_string)?;
    // Without the history every story shows as new, which is still usable.
    let watched = match transport::story_call(&http, &access, story::VIEW_HISTORY_PATH, body).await {
        Ok(raw) => story::decode_view_history(&raw).map_err(str::to_string)?.into_iter().map(|(id, _)| id).collect(),
        Err(e) => {
            log::warn!("snapchat stories: view history unavailable: {e}");
            Default::default()
        }
    };
    Ok((access.me, Feed { groups, watched }))
}

impl Snap {
    pub(crate) async fn stories(&self) -> Result<(String, Feed), String> {
        if !stories_enabled() {
            return Err("Snapchat stories are not available yet.".into());
        }
        let account = self.account_ready().await.ok_or("Snapchat is not connected.")?;
        let (me, feed) = fetch(&account.cookies, self.browser()).await?;
        if me != account.id {
            return Err(transport::Error::Auth.to_string());
        }
        Ok((me, feed))
    }

    /// Tells Snapchat one snap of a friend's story was watched (from `viewed_at_ms`), as Snapchat
    /// Web does when it shows it. The caller decides (ghost mode, seen receipts setting).
    pub(crate) async fn story_watched(&self, snap_id: &str, owner: &str, created_ms: i64, expires_ms: i64, viewed_at_ms: i64) -> Result<(), String> {
        if !stories_enabled() {
            return Err("Snapchat stories are not available yet.".into());
        }
        let account = self.account_ready().await.ok_or("Snapchat is not connected.")?;
        let http = self.http().map_err(|e| e.to_string())?;
        let access = self.authorize(&http, &account.cookies).await.map_err(|e| e.to_string())?;
        if access.me != account.id {
            return Err(transport::Error::Auth.to_string());
        }
        if owner.eq_ignore_ascii_case(&access.me) {
            return Ok(()); // one's own story: nothing to tell
        }
        let r = Receipt { snap_id, owner, created_ms, expires_ms, viewed_at_ms };
        let body = story::read_receipts_request(&access.me, now_ms(), &story::request_id(), &[r]).map_err(str::to_string)?;
        transport::story_call(&http, &access, story::READ_RECEIPTS_PATH, body).await.map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Receipt, story};

    /// The browser a lab session's requests name (Mosaik's current one).
    fn lab_browser() -> crate::client_id::Browser {
        crate::client_id::Browser::current(crate::client_id::network_platform(super::super::NET))
    }

    /// Lists the stories of a lab session (cookie header in the 0600 file `SNAP_COOKIES`) and
    /// prints only counts: no names, ids or media.
    #[test]
    #[ignore = "needs a lab Snapchat session"]
    fn lists_stories_of_a_lab_session() {
        let path = std::env::var("SNAP_COOKIES").expect("SNAP_COOKIES");
        let cookies = super::transport::account_cookies(&std::fs::read_to_string(path).unwrap()).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (_, feed) = rt.block_on(super::fetch(&cookies, lab_browser())).unwrap();
        let friends = feed.groups.iter().filter(|g| !g.mine).count();
        let snaps: usize = feed.groups.iter().map(|g| g.snaps.len()).sum();
        let with_media = feed.groups.iter().flat_map(|g| &g.snaps).filter(|s| !s.media_url.is_empty() && s.key.len() == 44 && s.iv.len() == 24).count();
        let named = feed.groups.iter().filter(|g| !g.username.is_empty()).count();
        println!(
            "{} groups ({friends} friends', {} own), {snaps} snaps, {with_media} with address+key+iv, {named} with a username, {} watched in history",
            feed.groups.len(),
            feed.groups.len() - friends,
            feed.watched.len()
        );
    }

    /// The live check with the lab's second account: of all the stories it lists, only the
    /// story of the account named in the file `SNAP_MAIN` (the user's main account) is touched.
    /// One of its snaps is downloaded and decrypted as the app does it, and with `SNAP_TELL=1`
    /// Snapchat is told it was watched and the view history is read again. Prints only counts,
    /// sizes and the media type: no names, ids or media. Stops at the first error.
    #[test]
    #[ignore = "needs a lab Snapchat session"]
    fn watches_only_the_main_accounts_story() {
        let path = std::env::var("SNAP_COOKIES").expect("SNAP_COOKIES");
        let cookies = super::transport::account_cookies(&std::fs::read_to_string(path).unwrap()).unwrap();
        let main = std::fs::read_to_string(std::env::var("SNAP_MAIN").expect("SNAP_MAIN")).unwrap().trim().trim_start_matches('@').to_ascii_lowercase();
        assert!(!main.is_empty(), "no main account named");
        let tell = std::env::var("SNAP_TELL").is_ok_and(|v| v == "1");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let (me, feed) = super::fetch(&cookies, lab_browser()).await.unwrap();
            let named = feed.groups.iter().filter(|g| !g.mine && !g.username.is_empty()).count();
            let mains: Vec<_> = feed.groups.iter().filter(|g| !g.mine && g.username.eq_ignore_ascii_case(&main)).collect();
            println!("{named} friends' cards with a username; main account's: {}", mains.len());
            // Cross-check with the main account's user id when known (`SNAP_MAIN_ID`, a file).
            if let Ok(p) = std::env::var("SNAP_MAIN_ID") {
                let id = std::fs::read_to_string(p).unwrap().trim().to_ascii_lowercase();
                let by_id = feed.groups.iter().filter(|g| !g.mine && g.owner == id).count();
                let agree = mains.iter().all(|g| g.owner == id);
                println!("cards of the main account's user id: {by_id} (username and id agree: {agree})");
            }
            let Some(g) = mains.first() else { return };
            let now = crate::inbox::now_ms();
            let live: Vec<_> = g.snaps.iter().filter(|s| s.expires_ms == 0 || s.expires_ms > now).collect();
            let fresh: Vec<_> = live.iter().filter(|s| !feed.watched.contains(&s.id)).collect();
            println!("main: {} live snaps, {} not watched yet", live.len(), fresh.len());
            let Some(s) = fresh.first().copied().or(live.first()) else { return };
            let source = serde_json::json!({ "snap_bolt": s.media_url, "key": s.key, "iv": s.iv, "mime": "image/jpeg", "name": "story.jpg" });
            let (bytes, mime, _) = super::Snap::bolt(&source, lab_browser()).await.unwrap();
            println!("media: kind {:?}, {} bytes decrypted, sniffed as {mime}", s.kind, bytes.len());
            if !tell {
                return;
            }
            let http = super::transport::client(lab_browser()).unwrap();
            let access = super::transport::authorize(&http, &cookies, lab_browser()).await.unwrap();
            assert_eq!(access.me, me);
            assert!(!g.owner.eq_ignore_ascii_case(&me));
            let r = Receipt { snap_id: &s.id, owner: &g.owner, created_ms: s.created_ms, expires_ms: s.expires_ms, viewed_at_ms: now };
            let body = story::read_receipts_request(&me, now, &story::request_id(), &[r]).unwrap();
            let answer = super::transport::story_call(&http, &access, story::READ_RECEIPTS_PATH, body).await.unwrap();
            println!("read receipt accepted ({} bytes back)", answer.len());
            let body = story::view_history_request(&me, crate::inbox::now_ms(), &story::request_id()).unwrap();
            let raw = super::transport::story_call(&http, &access, story::VIEW_HISTORY_PATH, body).await.unwrap();
            let watched = story::decode_view_history(&raw).unwrap();
            println!("view history now has the snap: {}", watched.iter().any(|(id, _)| *id == s.id));
        });
    }
}
