//! A chat's sound, pin and "unread" mark, both ways, as instagram.com does them (captured from
//! the site on 9 Dec. 2026 with the lab accounts):
//! - from Instagram: the thread list's `is_muted`, `is_pinned` (and `marked_as_unread`,
//!   read_sync.rs), and at once the sync socket's deltas `SlideUQPPChangeMuteSettings`
//!   (`is_muted_now`) and `SlideUQPPPinnedThread` (`is_pinned`). Instagram gives no end to a
//!   mute: one set there with an end shows here as muted until it says otherwise.
//! - to Instagram: `IGDInboxInfoMuteToggleOffMsysMutation` (`mute_seconds`: a length, -1 for
//!   good, 0 to unmute), `useIGDPinThreadMutation` and `useIGDUnpinThreadMutation`,
//!   `IGDThreadListActionsMarkUnreadOptionOffMsysMutation` (`marked`).
//!
//! Logged in as the app, the same go out on its private API (ig/native/threads.rs: `mute/`,
//! `unmute/`, `mark_unread/`, the GraphQL `IGPinThreadMutation`) and come back with its inbox
//! (`muted`, `is_pin`, `marked_as_unread`, native_sync.rs).
//!
//! Instagram has no archive for chats: an archived chat stays archived here only.

use serde_json::{Value, json};

use super::{Ig, R};
use crate::inbox::NetChatState;

pub const DOC_MUTE: (&str, &str) = ("IGDInboxInfoMuteToggleOffMsysMutation", "26360506043651125");
pub const DOC_PIN_THREAD: (&str, &str) = ("useIGDPinThreadMutation", "26491513390471063");
pub const DOC_UNPIN_THREAD: (&str, &str) = ("useIGDUnpinThreadMutation", "26719492947719993");
pub const DOC_MARK_UNREAD: (&str, &str) = ("IGDThreadListActionsMarkUnreadOptionOffMsysMutation", "25709394752070378");

/// What the thread list says of a thread's sound and pin (`muted_now`: whether the chat is
/// muted here, so a mute with an end set here is kept while Instagram says "muted").
pub(super) fn list_state(thread: &Value, muted_here: bool) -> NetChatState {
    let muted = thread.get("is_muted").and_then(Value::as_bool);
    NetChatState {
        pinned: thread.get("is_pinned").and_then(Value::as_bool),
        muted_until: match muted {
            Some(true) if muted_here => None,
            Some(true) => Some(-1),
            Some(false) => Some(0),
            None => None,
        },
        ..Default::default()
    }
}

/// The sync socket's deltas of sound and pin: (thread_fbid, muted now?, pinned?), in a list
/// of payloads or alone (read_sync.rs reads the same envelope).
pub(super) fn state_deltas(text: &str) -> Vec<(String, Option<bool>, Option<bool>)> {
    super::read_sync::delta_items(text)
        .iter()
        .filter_map(|d| {
            let thread = super::read_sync::delta_id(d.get("thread_fbid"))?;
            match d.get("__typename").and_then(Value::as_str)? {
                "SlideUQPPChangeMuteSettings" => Some((thread, d.get("is_muted_now").and_then(Value::as_bool), None)),
                "SlideUQPPPinnedThread" => Some((thread, None, d.get("is_pinned").and_then(Value::as_bool))),
                _ => None,
            }
        })
        .collect()
}

/// The app's mute (0, -1 or its end in ms) as Instagram's `mute_seconds`.
pub(super) fn mute_seconds(until_ms: i64, now_ms: i64) -> i64 {
    match until_ms {
        0 => 0,
        u if u < 0 => -1,
        u => ((u - now_ms) / 1000).max(60),
    }
}

impl Ig {
    fn muted_here(&self, room: &str) -> bool {
        self.inbox.db().query_row("SELECT muted_until FROM room WHERE room_id=?", [room], |r| r.get::<_, i64>(0)).map(|m| m != 0).unwrap_or(false)
    }

    /// The thread list's sound and pin of a thread.
    pub(super) fn apply_list_state(&self, room: &str, thread: &Value) {
        self.inbox.chat_state_from_network(room, &list_state(thread, self.muted_here(room)), false);
    }

    /// Muted or pinned in Instagram on another device, as the sync socket says it.
    pub(super) fn apply_state_deltas(&self, text: &str) {
        for (thread, muted, pinned) in state_deltas(text) {
            let Some(room) = self.room_of_thread_id(&thread) else { continue };
            let muted_until = match muted {
                Some(true) if self.muted_here(&room) => None,
                Some(true) => Some(-1),
                Some(false) => Some(0),
                None => None,
            };
            self.inbox.chat_state_from_network(&room, &NetChatState { muted_until, pinned, ..Default::default() }, true);
        }
    }

    /// Mutes a chat in Instagram too (`until_ms`: 0 not muted, -1 for good, else its end).
    pub async fn push_mute(&self, portal: &str, until_ms: i64) -> R<()> {
        // Logged in as the app: its own calls (ig/native/threads.rs).
        if let Some(n) = self.native_api() {
            return n.mute_thread(Self::thread_long(portal), mute_seconds(until_ms, crate::inbox::now_ms())).await;
        }
        let vars = json!({
            "thread_fbid": self.thread_fbid(portal),
            "mute_seconds": mute_seconds(until_ms, crate::inbox::now_ms()),
            "offline_threading_id": crate::instagram::offline_id(),
        });
        self.graphql(DOC_MUTE, vars).await.map(|_| ())
    }

    /// Pins or unpins a chat in Instagram too.
    pub async fn push_pin(&self, portal: &str, on: bool) -> R<()> {
        if let Some(n) = self.native_api() {
            return n.pin_thread(Self::thread_long(portal), on).await;
        }
        let doc = if on { DOC_PIN_THREAD } else { DOC_UNPIN_THREAD };
        self.graphql(doc, json!({ "thread_fbid": self.thread_fbid(portal), "pin": on })).await.map(|_| ())
    }

    /// "Mark as unread" (or its end) in Instagram too.
    pub async fn push_unread_mark(&self, portal: &str, on: bool) -> R<()> {
        if let Some(n) = self.native_api() {
            return n.mark_thread_unread(Self::thread_long(portal), on).await;
        }
        self.graphql(DOC_MARK_UNREAD, json!({ "thread_fbid": self.thread_fbid(portal), "marked": on })).await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_list_and_the_socket() {
        let t = json!({ "id": "1", "is_muted": true, "is_pinned": false, "marked_as_unread": false });
        assert_eq!(list_state(&t, false), NetChatState { pinned: Some(false), muted_until: Some(-1), ..Default::default() });
        // Muted here until a given time: Instagram's "muted" keeps it.
        assert_eq!(list_state(&t, true).muted_until, None);
        assert_eq!(list_state(&json!({ "is_muted": false }), true).muted_until, Some(0));
        // As captured on 9 Dec. 2026.
        let text = r#"[{"data":{"slide_delta_processor":[{"__typename":"SlideUQPPChangeMuteSettings","uq_seq_id":"12106","thread_fbid":"1477224631188657","is_muted_now":false,"__isSlideUQPPMutationWithThreadKey":"SlideUQPPChangeMuteSettings"}]}}]"#;
        assert_eq!(state_deltas(text), vec![("1477224631188657".to_string(), Some(false), None)]);
        let text = r#"[{"data":{"slide_delta_processor":[{"__typename":"SlideUQPPPinnedThread","uq_seq_id":"12108","thread_fbid":"1477224631188657","is_pinned":true},{"__typename":"SlideUQPPNewMessage","thread_fbid":"2"}]}}]"#;
        assert_eq!(state_deltas(text), vec![("1477224631188657".to_string(), None, Some(true))]);
        // One delta alone, its payload not in a list, or the delta not in a list.
        let text = r#"{"data":{"slide_delta_processor":[{"__typename":"SlideUQPPPinnedThread","thread_fbid":"7","is_pinned":false}]}}"#;
        assert_eq!(state_deltas(text), vec![("7".to_string(), None, Some(false))]);
        let text = r#"[{"data":{"slide_delta_processor":{"__typename":"SlideUQPPChangeMuteSettings","thread_fbid":8,"is_muted_now":true}}}]"#;
        assert_eq!(state_deltas(text), vec![("8".to_string(), Some(true), None)]);
        // No thread: nothing (not a thread "null").
        let text = r#"[{"data":{"slide_delta_processor":[{"__typename":"SlideUQPPPinnedThread","thread_fbid":null,"is_pinned":true}]}}]"#;
        assert!(state_deltas(text).is_empty());
    }

    #[test]
    fn mutes_as_instagram_counts_them() {
        assert_eq!(mute_seconds(0, 1000), 0);
        assert_eq!(mute_seconds(-1, 1000), -1);
        assert_eq!(mute_seconds(3_601_000, 1000), 3600);
        // An end already near: a minute, never 0 (which would unmute).
        assert_eq!(mute_seconds(2000, 1000), 60);
    }
}
