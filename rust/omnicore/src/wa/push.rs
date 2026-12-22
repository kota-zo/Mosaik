//! What the app changes on a WhatsApp chat, sent to the account's app state (as WhatsApp
//! Web does) so the phone and the other linked devices show it too: mute, archive, pin,
//! read or unread, and starred messages. The reverse direction is chat_state.rs.

use rusqlite::{OptionalExtension, params};
use whatsapp_rust::prelude::wa;
use whatsapp_rust::{MessageId, MessageRef, SyncActionMessageRange};

use super::{Wa, err};
use crate::engine::EngineError;
use crate::inbox::now_ms;

/// A chat setting to send.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChatSetting {
    Pin(bool),
    Archive(bool),
    /// When the mute ends (ms; -1: always, 0: not muted).
    Mute(i64),
    /// Marked unread (true) or read.
    Unread(bool),
}

/// How a mute is sent: (muted, its end in ms or -1 for always); None when the end has passed.
pub(super) fn mute_value(until: i64, now: i64) -> Option<(bool, i64)> {
    match until {
        0 => Some((false, 0)),
        u if u < 0 => Some((true, -1)),
        u if u > now => Some((true, u)),
        _ => None,
    }
}

/// The range of messages an archive or read mark covers: up to the chat's last message.
pub(super) fn message_range(last: Option<(i64, String, bool, String)>, chat: &str) -> SyncActionMessageRange {
    let mut range = SyncActionMessageRange::default();
    let Some((ts, id, mine, sender)) = last else {
        range.last_message_timestamp = Some(now_ms() / 1000);
        return range;
    };
    range.last_message_timestamp = Some(ts / 1000);
    let mut key = wa::MessageKey::default();
    key.remote_jid = Some(chat.to_string());
    key.from_me = Some(mine);
    key.id = Some(id);
    if chat.ends_with("@g.us") && !mine && !sender.is_empty() {
        key.participant = Some(sender);
    }
    let mut m = wa::sync_action_value::SyncActionMessage::default();
    m.key = key.into();
    m.timestamp = Some(ts / 1000);
    range.messages = vec![m];
    range
}

impl Wa {
    /// The chat's last message from the network: (ms, its ID, ours, its sender).
    fn last_message(&self, room: &str) -> Option<(i64, String, bool, String)> {
        self.inbox
            .db()
            .query_row(
                "SELECT e.ts, m.remote_id, m.remote_sender FROM event e JOIN rs_message m ON m.event_id=e.event_id
                 WHERE e.room_id=? AND e.state_key IS NULL AND m.remote_id NOT LIKE 'pending-%' ORDER BY e.ts DESC LIMIT 1",
                params![room],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
            )
            .optional()
            .ok()
            .flatten()
            .map(|(ts, id, sender)| (ts, id, sender.is_empty(), sender))
    }

    /// Sends a chat setting changed here to WhatsApp.
    pub async fn push_setting(&self, room: &str, chat: &str, setting: ChatSetting) -> Result<(), EngineError> {
        if chat.ends_with("@broadcast") || chat.ends_with("@newsletter") {
            return Ok(()); // statuses and channels have no such settings
        }
        let client = self.client()?;
        let jid = Self::jid(chat)?;
        let actions = client.chat_actions();
        match setting {
            ChatSetting::Pin(true) => actions.pin_chat(&jid).await,
            ChatSetting::Pin(false) => actions.unpin_chat(&jid).await,
            ChatSetting::Archive(on) => {
                let range = message_range(self.last_message(room), chat);
                if on {
                    // Archiving unpins, as on the phone.
                    let _ = actions.unpin_chat(&jid).await;
                    actions.archive_chat(&jid, Some(range)).await
                } else {
                    actions.unarchive_chat(&jid, Some(range)).await
                }
            }
            ChatSetting::Mute(until) => match mute_value(until, now_ms()) {
                Some((false, _)) => actions.unmute_chat(&jid).await,
                Some((true, -1)) => actions.mute_chat(&jid).await,
                Some((true, end)) => actions.mute_chat_until(&jid, end).await,
                None => return Ok(()),
            },
            ChatSetting::Unread(unread) => actions.mark_chat_as_read(&jid, !unread, Some(message_range(self.last_message(room), chat))).await,
        }
        .map_err(err)
    }

    /// Stars or unstars a message on WhatsApp (`sender`: its author, "" for ours).
    pub async fn push_star(&self, chat: &str, id: &str, sender: &str, on: bool) -> Result<(), EngineError> {
        // Kept with its time first: an older star replayed by the phone must not undo it.
        self.note_star(id, on, crate::inbox::now_ms());
        let client = self.client()?;
        let jid = Self::jid(chat)?;
        let mine = sender.is_empty();
        let author = if mine { None } else { Some(Self::jid(sender)?) };
        let target = MessageRef::new(&jid, MessageId::new(id).map_err(err)?, author.as_ref(), mine).map_err(err)?;
        let actions = client.chat_actions();
        if on { actions.star_message(&target).await } else { actions.unstar_message(&target).await }.map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutes() {
        assert_eq!(mute_value(0, 1_000), Some((false, 0)));
        assert_eq!(mute_value(-1, 1_000), Some((true, -1)));
        assert_eq!(mute_value(5_000, 1_000), Some((true, 5_000)));
        assert_eq!(mute_value(500, 1_000), None);
    }

    #[test]
    fn ranges() {
        let r = message_range(Some((1_700_000_000_500, "3EB0AA".into(), false, "41790000001@s.whatsapp.net".into())), "120363000000000000@g.us");
        assert_eq!(r.last_message_timestamp, Some(1_700_000_000));
        let k = r.messages[0].key.as_option().unwrap();
        assert_eq!((k.id.as_deref(), k.from_me, k.participant.as_deref()), (Some("3EB0AA"), Some(false), Some("41790000001@s.whatsapp.net")));
        assert_eq!(r.messages[0].timestamp, Some(1_700_000_000));
        // Ours in a one-to-one chat: no participant.
        let r = message_range(Some((2_000, "X".into(), true, String::new())), "41790000001@s.whatsapp.net");
        assert_eq!(r.messages[0].key.as_option().unwrap().participant, None);
        assert!(message_range(None, "a@s.whatsapp.net").messages.is_empty());
    }
}
