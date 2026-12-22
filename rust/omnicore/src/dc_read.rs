//! Read state from the account's other devices: a Discord chat read on the phone (or in the
//! browser) is read here too, up to the message read there; "Mark unread" there makes it
//! unread here from that message on. On READY, Discord's read state is what direct messages
//! count as unread.
//!
//! The gateway's MESSAGE_ACK (user accounts) carries `channel_id`, `message_id` (the last
//! message read), and for a "Mark unread" `manual: true` with the message before the one
//! marked, and `mention_count`, the unread mentions left. A message ID (snowflake) holds its
//! time, so a read reaches the right place even for messages not fetched here.

use serde_json::Value;

use crate::dc_guild::{snowflake, snowflake_ms};

use super::{Dc, NET};

/// A MESSAGE_ACK, as far as reading goes.
#[derive(Debug, PartialEq)]
pub(crate) struct Ack {
    pub channel: String,
    pub message: u64,
    /// "Mark unread": the chat is unread from the message after `message`.
    pub manual: bool,
    pub mentions: Option<i64>,
}

pub(crate) fn ack_of(d: &Value) -> Option<Ack> {
    let channel = d["channel_id"].as_str()?.to_string();
    let message = snowflake(&d["message_id"]);
    if message == 0 {
        return None;
    }
    Some(Ack { channel, message, manual: d["manual"].as_bool().unwrap_or(false), mentions: d["mention_count"].as_i64() })
}

impl Dc {
    /// A MESSAGE_ACK from another device (or the echo of one sent from here).
    pub(crate) fn on_ack(&self, ack: Ack) {
        {
            let mut g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            if g.chans.contains_key(&ack.channel) || g.read.contains_key(&ack.channel) {
                let r = g.read.entry(ack.channel.clone()).or_default();
                // "Mark unread" moves the read state back; a read only forward.
                *r = if ack.manual { ack.message } else { (*r).max(ack.message) };
                if let Some(m) = ack.mentions {
                    g.mention_counts.insert(ack.channel.clone(), m);
                }
            }
        }
        let Some(room) = self.room_of_channel(&ack.channel) else { return };
        let upto = snowflake_ms(ack.message);
        if ack.manual {
            self.unread_after(&room, ack.message, upto, ack.mentions);
        } else {
            self.inbox.read_elsewhere(&room, upto, true);
        }
        // A server channel's unread mark (computed from the read state) follows at once.
        self.inbox.emit("room", &room, "", NET, None);
    }

    /// Unread again from the message after `marker` (Discord's "Mark unread"): those of
    /// others here count (at least one, the one marked), the read marker goes back.
    fn unread_after(&self, room: &str, marker: u64, upto: i64, mentions: Option<i64>) {
        let db = self.inbox.db();
        let after: i64 = db
            .query_row(
                // One per message: a text and its files ("id/key" parts) count once.
                "SELECT COUNT(DISTINCT CAST(m.remote_id AS INTEGER)) FROM rs_message m JOIN event e ON e.event_id=m.event_id
                  WHERE m.room_id=?1 AND e.sender<>?3 AND m.remote_id GLOB '[0-9]*' AND CAST(m.remote_id AS INTEGER)>?2",
                rusqlite::params![room, marker as i64, crate::inbox::ME],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let unread = after.max(1).max(mentions.unwrap_or(0));
        let _ = db.execute(
            "UPDATE room SET unread=?2, mentions=COALESCE(?3, MIN(mentions, ?2)), read_upto_ts=MIN(read_upto_ts, ?4) WHERE room_id=?1",
            rusqlite::params![room, unread, mentions, upto],
        );
    }

    /// A direct message at READY: Discord's read state wins. Every message in a DM counts as
    /// a mention there, so its mention count is its unread count. A message request is left
    /// alone (read here only, its sender isn't told).
    pub(crate) fn dm_unread_from_discord(&self, room: &str, channel: &str, last_message: u64) {
        if self.inbox.is_request(room) {
            return;
        }
        let (marker, mentions) = {
            let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            let Some(marker) = g.read.get(channel).copied() else { return };
            (marker, g.mention_counts.get(channel).copied().unwrap_or(0))
        };
        if marker > 0 {
            self.inbox.read_elsewhere(room, snowflake_ms(marker), false);
        }
        if mentions > 0 {
            self.inbox.unread_from_network(room, mentions, None);
        } else if last_message > 0 && last_message <= marker {
            self.inbox.unread_from_network(room, 0, Some(0));
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn acks_from_other_devices() {
        let a = ack_of(&json!({ "channel_id": "111", "message_id": "1300000000000000000", "version": 12 })).unwrap();
        assert_eq!(a, Ack { channel: "111".into(), message: 1_300_000_000_000_000_000, manual: false, mentions: None });
        let a = ack_of(&json!({ "channel_id": "111", "message_id": "1300000000000000000", "manual": true, "mention_count": 2 })).unwrap();
        assert!(a.manual);
        assert_eq!(a.mentions, Some(2));
        // No message: nothing to place the read at.
        assert_eq!(ack_of(&json!({ "channel_id": "111", "message_id": null })), None);
        assert_eq!(ack_of(&json!({ "message_id": "5" })), None);
        // The time read up to comes from the ID itself.
        assert_eq!(snowflake_ms(5 << 22), 1_420_070_400_005);
    }
}
