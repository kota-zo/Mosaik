// Snapchat friends' stories in Mosaik's story viewer: the row (friends with a story now,
// unwatched first), each snap's photo or video (downloaded and decrypted when shown), and
// "watched" told to Snapchat only when a snap is shown, unless ghost mode or the seen
// receipts setting say not to. Behind `snap::stories_enabled()` (off until tested live).
// Posting a story from Mosaik is not there ("post_story": false). Snapchat Web's camera posts
// to one destination only, "My Story", with the same request as a Snap (docs/dev/
// snapchat-duplex.md, "Posting a story"), whose audience is the account's story setting (the
// request can only narrow it to "friends" or the account's own custom list, never name people).
// A private story is a custom story group made with GroupManagementService/CreateCustomStoryGroup,
// which the web client never calls, and the web client has no way to delete a story snap. So a
// story for exactly one chosen friend, deleted right after, cannot be done the way Snapchat Web does things; nothing was posted.

use rusqlite::params;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::accounts::Account as _;
use crate::engine::{Engine, EngineError};
use crate::inbox::Inbox;

type R<T> = Result<T, EngineError>;

/// The pseudo room that story media are registered under (no chat holds them).
pub(crate) const STORY_ROOM: &str = "snapchat:stories";

/// The `status_seen` key of a story snap watched here with the account in `slot`: each account
/// its own, so a snap seen with one is still new for another. The first account keeps the key
/// it had before several accounts ("snap:<id>"); slot 2 uses "snap#2:<id>"…
fn seen_key(slot: u32, snap_id: &str) -> String {
    if slot == 0 { format!("snap:{snap_id}") } else { format!("snap#{slot}:{snap_id}") }
}

/// Whether the account in `slot` watched this story snap here.
fn seen_here(inbox: &Inbox, slot: u32, snap_id: &str) -> bool {
    inbox.db().query_row("SELECT 1 FROM status_seen WHERE event_id=?", [seen_key(slot, snap_id)], |_| Ok(())).is_ok()
}

/// Remembers that the account in `slot` watched this story snap here.
fn mark_seen_here(inbox: &Inbox, slot: u32, snap_id: &str) -> rusqlite::Result<()> {
    inbox.db().execute("INSERT OR IGNORE INTO status_seen (event_id) VALUES (?)", [seen_key(slot, snap_id)]).map(|_| ())
}

impl Engine {
    /// A stable media URI for one story snap, its download data kept for `media_path` (with the
    /// slot of the account that listed it, whose browser fetches it).
    fn snap_story_media(&self, snap: &crate::snap::StorySnap, slot: u32) -> String {
        let digest = Sha256::digest(snap.id.as_bytes());
        let uri = format!("mxc://snapchat.stories/{}", digest[..16].iter().map(|b| format!("{b:02x}")).collect::<String>());
        let (mime, name) = match snap.kind {
            crate::snap::StoryKind::Video => ("video/mp4", "story.mp4"),
            crate::snap::StoryKind::Gif => ("image/gif", "story.gif"),
            crate::snap::StoryKind::Image => ("image/jpeg", "story.jpg"),
        };
        let source = json!({ "snap_bolt": snap.media_url, "key": snap.key, "iv": snap.iv, "mime": mime, "name": name, "story_slot": slot });
        let _ = self.inbox.db().execute(
            "INSERT INTO rs_media (uri, room_id, source) VALUES (?1, ?2, ?3) ON CONFLICT (uri) DO UPDATE SET source=excluded.source",
            params![uri, STORY_ROOM, source.to_string()],
        );
        uri
    }
}

#[uniffi::export]
impl Engine {
    /// Snapchat friends' stories as story groups (the shape of `statuses`), unwatched first, as
    /// the account `login_id` sees them ("" or an account no longer here: the first one).
    /// "[]" while stories are off or Snapchat is not connected.
    pub fn snapchat_stories(&self, login_id: String) -> R<String> {
        if !crate::snap::stories_enabled() {
            return Ok("[]".into());
        }
        let snap = self.snap.of(&login_id);
        let slot = snap.slot();
        let (_, feed) = self.rt.block_on(async move { snap.stories().await }).map_err(EngineError::msg)?;
        let ghost = self.ghost_flag("stories");
        let now = crate::inbox::now_ms();
        let mut groups = vec![];
        for g in feed.groups.iter().filter(|g| !g.mine) {
            let sender = Inbox::user_id(crate::snap::NET, &g.owner);
            let mut items = vec![];
            let (mut all_seen, mut here_only, mut latest) = (true, false, 0i64);
            for s in g.snaps.iter().filter(|s| s.expires_ms == 0 || s.expires_ms > now) {
                let on_snapchat = feed.watched.contains(&s.id);
                let here = seen_here(&self.inbox, slot, &s.id);
                let seen = on_snapchat || (here && !ghost);
                here_only |= here && !on_snapchat;
                all_seen &= seen;
                latest = latest.max(s.created_ms);
                let available = !s.media_url.is_empty() && s.key.len() == 44 && s.iv.len() == 24;
                let mut content = if !available {
                    json!({ "msgtype": "m.notice", "body": "This story can't be shown here yet." })
                } else {
                    let uri = self.snap_story_media(s, slot);
                    match s.kind {
                        crate::snap::StoryKind::Video => {
                            json!({ "msgtype": "m.video", "body": "", "url": uri, "info": { "mimetype": "video/mp4", "duration": (s.duration_s * 1000.0) as i64 } })
                        }
                        _ => json!({ "msgtype": "m.image", "body": "", "url": uri, "info": { "mimetype": "image/jpeg" } }),
                    }
                };
                content["snap_owner"] = json!(g.owner);
                content["created_ms"] = json!(s.created_ms);
                content["expires_ms"] = json!(s.expires_ms);
                if s.infinite {
                    content["no_timer"] = json!(true);
                }
                items.push(json!({ "id": s.id, "ts": s.created_ms, "content": content, "seen": seen }));
            }
            if items.is_empty() {
                continue;
            }
            let (name, avatar): (String, String) = self
                .inbox
                .db()
                .query_row("SELECT displayname, avatar FROM profile WHERE user_id=?", [&sender], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap_or_default();
            let name = [name, g.display_name.clone(), g.username.clone()].into_iter().find(|n| !n.is_empty()).unwrap_or_default();
            groups.push(json!({
                "room_id": "", "sender": sender, "sender_name": name, "avatar": avatar, "network": crate::snap::NET,
                "all_seen": all_seen, "latest_ts": latest, "items": items, "seen_here_only": here_only && ghost,
            }));
        }
        groups.sort_by(|a, b| {
            let (sa, sb) = (a["all_seen"].as_bool().unwrap_or(false), b["all_seen"].as_bool().unwrap_or(false));
            sa.cmp(&sb).then(b["latest_ts"].as_i64().cmp(&a["latest_ts"].as_i64()))
        });
        Ok(Value::Array(groups).to_string())
    }

    /// One snap of a friend's story was shown with the account `login_id` ("": the first one).
    /// Remembered here for that account only; Snapchat is told only with `tell` (seen receipts
    /// on) and ghost mode off for stories.
    pub fn snapchat_story_seen(&self, login_id: String, snap_id: String, owner_id: String, created_ms: i64, expires_ms: i64, tell: bool) -> R<()> {
        if !crate::snap::stories_enabled() {
            return Err(EngineError::msg("Snapchat stories are not available yet."));
        }
        let snap = self.snap.of(&login_id);
        mark_seen_here(&self.inbox, snap.slot(), &snap_id)?;
        // Watching unseen is ghost mode's (Premium): without it Snapchat is told.
        let tell = tell || !crate::premium::premium(&self.dir);
        if !tell || self.ghost_flag("stories") {
            return Ok(());
        }
        let owner = owner_id.strip_prefix("snapchat:").unwrap_or(&owner_id).to_string();
        let viewed_at = crate::inbox::now_ms();
        self.rt.spawn(async move {
            if let Err(e) = snap.story_watched(&snap_id, &owner, created_ms, expires_ms, viewed_at).await {
                log::warn!("snapchat story seen: {e}");
            }
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Silent;
    impl crate::inbox::ChangeListener for Silent {
        fn on_change(&self, _: String) {}
    }

    #[test]
    fn the_first_account_keeps_the_old_seen_key() {
        assert_eq!(seen_key(0, "abc"), "snap:abc");
        assert_eq!(seen_key(2, "abc"), "snap#2:abc");
    }

    /// A snap watched with one account is still new for another; the first account reads
    /// what was watched before several accounts.
    #[test]
    fn seen_here_is_kept_per_account() {
        let inbox = Inbox::in_memory(std::sync::Arc::new(Silent)).unwrap();
        inbox.db().execute("INSERT INTO status_seen (event_id) VALUES ('snap:old')", []).unwrap();
        assert!(seen_here(&inbox, 0, "old"));
        assert!(!seen_here(&inbox, 1, "old"));
        mark_seen_here(&inbox, 1, "s1").unwrap();
        assert!(seen_here(&inbox, 1, "s1"));
        assert!(!seen_here(&inbox, 0, "s1"));
        assert!(!seen_here(&inbox, 2, "s1"));
        mark_seen_here(&inbox, 0, "s2").unwrap();
        assert!(seen_here(&inbox, 0, "s2"));
        assert!(!seen_here(&inbox, 1, "s2"));
        // Twice is fine.
        mark_seen_here(&inbox, 1, "s1").unwrap();
    }
}
