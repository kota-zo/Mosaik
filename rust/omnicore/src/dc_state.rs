//! A chat's sound and "unread" mark, both ways, as discord.com does them:
//! - from Discord: the user's notification settings (READY's `user_guild_settings`, then each
//!   USER_GUILD_SETTINGS_UPDATE): a channel's own override `muted` with `mute_config.end_time`
//!   (null for good). Direct messages sit in the entry whose `guild_id` is null. A "Mark unread"
//!   made there comes as a MESSAGE_ACK (dc_read.rs).
//! - to Discord: PATCH /users/@me/guilds/{server or @me}/settings with that channel's override,
//!   and "Mark unread" as an ack of the message before the last one with `manual: true`.
//!
//! Discord has no pin and no archive for chats: those stay here only. A server or a category
//! muted as a whole mutes its channels' notifications (dc_guild.rs), not the chats here.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{Dc, NET, R};
use crate::inbox::NetChatState;

/// The server an entry of `user_guild_settings` is for ("@me": direct messages).
fn entry_guild(e: &Value) -> String {
    e["guild_id"].as_str().unwrap_or("@me").to_string()
}

/// An entry's channel overrides: channel → until when it is muted (0 not, -1 for good).
pub(crate) fn override_mutes(e: &Value) -> HashMap<String, i64> {
    let list: Vec<&Value> = match &e["channel_overrides"] {
        Value::Array(a) => a.iter().collect(),
        Value::Object(o) => o.values().collect(),
        _ => vec![],
    };
    list.into_iter()
        .filter_map(|o| {
            let until = if o["muted"].as_bool() == Some(true) {
                match o.pointer("/mute_config/end_time").and_then(Value::as_str) {
                    Some(t) => super::parse_time(t).unwrap_or(-1),
                    None => -1,
                }
            } else {
                0
            };
            Some((o["channel_id"].as_str()?.to_string(), until))
        })
        .collect()
}

/// Milliseconds to ISO 8601 ("2026-12-10T09:30:00.000000+00:00"), as Discord writes it.
pub(crate) fn iso_time(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let (days, rest) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}000+00:00",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        ms.rem_euclid(1000)
    )
}

/// The override sent for a chat muted until then (0: not muted, -1: for good).
pub(crate) fn mute_override(channel: &str, until: i64, now: i64) -> Value {
    if until == 0 {
        return json!({ "muted": false });
    }
    let (window, end) = if until < 0 { (json!(-1), Value::Null) } else { (json!(((until - now) / 1000).max(1)), json!(iso_time(until))) };
    json!({ "muted": true, "mute_config": { "selected_time_window": window, "end_time": end }, "channel_id": channel })
}

impl Dc {
    /// The user's notification settings as Discord gives them (READY's list, or one update):
    /// each chat's own mute here, where it changed there.
    pub(crate) fn mutes_from_settings(&self, v: &Value) {
        let entries: Vec<&Value> = match v.get("entries").unwrap_or(v) {
            Value::Array(a) => a.iter().collect(),
            o @ Value::Object(_) => vec![o],
            _ => return,
        };
        let me = self.me().unwrap_or_default();
        let rooms: Vec<(String, String)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare("SELECT room_id, portal_id FROM room WHERE network=? AND login_id=?") else { return };
            st.query_map(rusqlite::params![NET, me], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()).unwrap_or_default()
        };
        for e in entries {
            let guild = entry_guild(e);
            let mutes = override_mutes(e);
            for (room, channel) in &rooms {
                if self.guild_of_channel(channel) != guild {
                    continue;
                }
                let until = mutes.get(channel).copied().unwrap_or(0);
                self.inbox.chat_state_from_network(room, &NetChatState { muted_until: Some(until), ..Default::default() }, false);
            }
        }
    }

    /// The server a chat's channel is in ("@me" for direct messages).
    fn guild_of_channel(&self, channel: &str) -> String {
        let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
        g.chans.get(channel).map(|c| c.guild.clone()).filter(|x| !x.is_empty()).unwrap_or_else(|| "@me".into())
    }

    /// Muted here: on Discord too (that channel's own override).
    pub async fn push_mute(&self, channel: &str, until: i64) -> R<()> {
        let guild = self.guild_of_channel(channel);
        let body = json!({ "channel_overrides": { channel: mute_override(channel, until, crate::inbox::now_ms()) } });
        self.call(wreq::Method::PATCH, &format!("/users/@me/guilds/{guild}/settings"), Some(body)).await?;
        Ok(())
    }

    /// Marked unread here: on Discord too, from the chat's last message on (its read state
    /// moved back to the message before it, as the app's "Mark unread").
    pub async fn push_unread(&self, channel: &str) -> R<()> {
        let Some(room) = self.room_of_channel(channel) else { return Ok(()) };
        // Messages only (a file sent with a text is a part, "id/key", of the same message).
        let ids: Vec<u64> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare("SELECT m.remote_id FROM rs_message m JOIN event e ON e.event_id=m.event_id
                 WHERE m.room_id=? AND m.remote_id GLOB '[0-9]*' AND m.remote_id NOT GLOB '*[^0-9]*'
                 ORDER BY e.ts DESC, CAST(m.remote_id AS INTEGER) DESC LIMIT 2") else { return Ok(()) };
            st.query_map([&room], |r| r.get::<_, String>(0)).map(|it| it.flatten().filter_map(|s| s.parse().ok()).collect()).unwrap_or_default()
        };
        let before = match ids.as_slice() {
            [_, prev, ..] => *prev,
            [last] => last.saturating_sub(1),
            [] => return Ok(()),
        };
        {
            let mut g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(r) = g.read.get_mut(channel) {
                *r = before;
            }
        }
        self.call(wreq::Method::POST, &format!("/channels/{channel}/messages/{before}/ack"), Some(json!({ "manual": true, "mention_count": 0 }))).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutes_of_an_entry() {
        let e = json!({ "guild_id": null, "channel_overrides": [
            { "channel_id": "1", "muted": true, "mute_config": { "end_time": null, "selected_time_window": -1 } },
            { "channel_id": "2", "muted": true, "mute_config": { "end_time": "2026-12-10T09:30:00.000000+00:00" } },
            { "channel_id": "3", "muted": false, "message_notifications": 1 },
        ]});
        assert_eq!(entry_guild(&e), "@me");
        let m = override_mutes(&e);
        assert_eq!(m["1"], -1);
        assert_eq!(m["2"], crate::dc::parse_time("2026-12-10T09:30:00+00:00").unwrap());
        assert_eq!(m["3"], 0);
    }

    #[test]
    fn times_and_overrides_sent() {
        let t = crate::dc::parse_time("2026-12-10T09:30:12.345000+00:00").unwrap();
        assert_eq!(iso_time(t), "2026-12-10T09:30:12.345000+00:00");
        assert_eq!(crate::dc::parse_time(&iso_time(951_782_400_000)), Some(951_782_400_000)); // 29 Feb. 2000
        assert_eq!(mute_override("9", 0, 0), json!({ "muted": false }));
        let forever = mute_override("9", -1, 0);
        assert_eq!(forever["mute_config"]["selected_time_window"], -1);
        assert!(forever["mute_config"]["end_time"].is_null());
        let hour = mute_override("9", t + 3_600_000, t);
        assert_eq!(hour["mute_config"]["selected_time_window"], 3600);
        assert_eq!(hour["mute_config"]["end_time"], "2026-12-10T10:30:12.345000+00:00");
    }
}
