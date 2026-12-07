//! Posting a story on the user's own Telegram profile (`stories.sendStory`), as Telegram's apps
//! do: a photo or a video, a caption, shown to everyone or to close friends only, for 24 hours.
//! Telegram decides whether the account may post one now (`stories.canSendStory`): accounts
//! without Premium have a smaller daily limit.

use std::time::Duration;

use grammers_client::tl;

use super::{R, Tg, err, random_id};

/// Who sees a story.
pub(crate) fn privacy(close_friends: bool) -> Vec<tl::enums::InputPrivacyRule> {
    if close_friends {
        vec![tl::types::InputPrivacyValueAllowCloseFriends {}.into()]
    } else {
        vec![tl::types::InputPrivacyValueAllowAll {}.into()]
    }
}

/// The story's ID in Telegram's answer to sendStory.
pub(crate) fn story_id(updates: &tl::enums::Updates, random: i64) -> Option<i32> {
    use tl::enums::{Update as U, Updates as Us};
    let list = match updates {
        Us::Updates(u) => &u.updates,
        Us::Combined(u) => &u.updates,
        Us::UpdateShort(u) => std::slice::from_ref(&u.update),
        _ => return None,
    };
    list.iter().find_map(|u| match u {
        U::StoryId(s) if s.random_id == random => Some(s.id),
        _ => None,
    })
}

/// A readable reason for Telegram's refusals of a story.
fn story_err(e: impl std::fmt::Display) -> crate::engine::EngineError {
    let t = e.to_string();
    if t.contains("PREMIUM_ACCOUNT_REQUIRED") || t.contains("STORIES_TOO_MUCH") || t.contains("STORY_SEND_FLOOD") {
        err("Telegram doesn't allow this account more stories for now")
    } else if t.contains("MEDIA_INVALID") || t.contains("MEDIA_FILE_INVALID") || t.contains("VIDEO") {
        err("Telegram didn't take this photo or video for a story")
    } else {
        err(t)
    }
}

impl Tg {
    /// Posts a photo, or a video ([video], [duration_ms] long, [w]×[h]), as a story with its
    /// caption; returns the story's ID.
    pub async fn post_story(&self, path: &str, video: bool, duration_ms: u64, w: u32, h: u32, caption: &str, close_friends: bool) -> R<String> {
        let client = self.client()?;
        let me: tl::enums::InputPeer = tl::enums::InputPeer::PeerSelf;
        client.invoke(&tl::functions::stories::CanSendStory { peer: me.clone() }).await.map_err(story_err)?;
        let up = client.upload_file(path).await.map_err(err)?;
        let media: tl::enums::InputMedia = if video {
            tl::types::InputMediaUploadedDocument {
                nosound_video: false, force_file: false, spoiler: false, file: up.raw.clone(), thumb: None,
                mime_type: crate::engine_send::mime_of(path),
                attributes: vec![
                    tl::types::DocumentAttributeVideo {
                        round_message: false, supports_streaming: true, nosound: false,
                        duration: Duration::from_millis(duration_ms).as_secs_f64(), w: w as i32, h: h as i32,
                        preload_prefix_size: None, video_start_ts: None, video_codec: None,
                    }
                    .into(),
                ],
                stickers: None, video_cover: None, video_timestamp: None, ttl_seconds: None,
            }
            .into()
        } else {
            tl::types::InputMediaUploadedPhoto { spoiler: false, live_photo: false, file: up.raw.clone(), stickers: None, ttl_seconds: None, video: None }.into()
        };
        let random = random_id();
        let caption = caption.trim();
        let updates = client
            .invoke(&tl::functions::stories::SendStory {
                pinned: false, noforwards: false, fwd_modified: false, peer: me, media, media_areas: None,
                caption: (!caption.is_empty()).then(|| caption.to_string()), entities: None,
                privacy_rules: privacy(close_friends), random_id: random, period: None, fwd_from_id: None, fwd_from_story: None,
                albums: None, music: None,
            })
            .await
            .map_err(story_err)?;
        Ok(story_id(&updates, random).map(|id| id.to_string()).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audience_and_answer() {
        assert!(matches!(privacy(true)[0], tl::enums::InputPrivacyRule::InputPrivacyValueAllowCloseFriends));
        assert!(matches!(privacy(false)[0], tl::enums::InputPrivacyRule::InputPrivacyValueAllowAll));
        let up: tl::enums::Updates = tl::types::Updates {
            updates: vec![tl::types::UpdateStoryId { id: 7, random_id: 42 }.into()], users: vec![], chats: vec![], date: 0, seq: 0,
        }
        .into();
        assert_eq!(story_id(&up, 42), Some(7));
        assert_eq!(story_id(&up, 1), None);
    }
}
