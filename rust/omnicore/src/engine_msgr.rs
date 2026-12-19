// Messenger's answers to the chat settings the app asks of a network (engine_wa.rs and
// engine_local.rs call these first for Messenger rooms): group name and picture, members,
// blocking, message requests, polls and deleting a chat. The work is in messenger.rs.

use rusqlite::{OptionalExtension, params};
use serde_json::Value;

use crate::engine::{Engine, EngineError};
use crate::inbox::ME;

type R<T> = Result<T, EngineError>;

impl Engine {
    /// The Messenger chat (its portal) of a room, None for other networks.
    pub(crate) fn msgr_portal(&self, room_id: &str) -> Option<String> {
        self.inbox.portal(room_id).filter(|p| p.0 == crate::messenger::NET).map(|p| p.2)
    }

    pub(crate) fn msgr_set_room_name(&self, room_id: &str, portal: String, name: &str) -> R<()> {
        let (msgr, n) = (self.msgr_of(room_id), name.to_string());
        self.rt.block_on(async move { msgr.rename(&portal, &n).await })?;
        self.inbox.set_room_field(room_id, "name", name);
        Ok(())
    }

    pub(crate) fn msgr_set_room_avatar(&self, room_id: &str, portal: String, path: &str) -> R<()> {
        let data = std::fs::read(path).map_err(|e| EngineError::msg(e.to_string()))?;
        let (msgr, d) = (self.msgr_of(room_id), data.clone());
        self.rt.block_on(async move { msgr.set_picture(&portal, &d).await })?;
        if let Ok((uri, _)) = self.inbox.save_media("", &data, "image/jpeg", "avatar.jpg") {
            self.inbox.set_room_field(room_id, "avatar", &uri);
        }
        Ok(())
    }

    /// Adds, removes, or (own user) leaves.
    pub(crate) fn msgr_set_membership(&self, room_id: &str, portal: String, user_id: &str, membership: &str) -> R<()> {
        let own = user_id.is_empty() || user_id == ME;
        let fbid = if own { None } else { Some(fbid_of(user_id).ok_or_else(|| EngineError::msg("not a Messenger user"))?) };
        let (msgr, m) = (self.msgr_of(room_id), membership.to_string());
        self.rt.block_on(async move { msgr.set_member(&portal, fbid, &m).await })?;
        let state = if matches!(membership, "invite" | "join") { "join" } else { "leave" };
        let uid = if own { ME.to_string() } else { user_id.to_string() };
        let _ = self.inbox.db().execute("UPDATE member SET membership=? WHERE room_id=? AND user_id=?", params![state, room_id, uid]);
        if own && membership == "leave" {
            self.set_archived(room_id.to_string(), true)?;
        }
        self.inbox.emit("room", room_id, "", "", None);
        Ok(())
    }

    pub(crate) fn msgr_set_blocked(&self, room_id: &str, portal: String, block: bool) -> R<()> {
        let msgr = self.msgr_of(room_id);
        self.rt.block_on(async move { msgr.set_blocked(&portal, block).await })
    }

    pub(crate) fn msgr_accept_request(&self, room_id: &str, portal: String) -> R<()> {
        let msgr = self.msgr_of(room_id);
        self.rt.block_on(async move { msgr.accept_request(&portal).await })
    }

    /// Deletes the chat on Messenger too (in the background: the chat goes from here anyway).
    pub(crate) fn msgr_delete_chat(&self, room_id: &str, portal: String) {
        let msgr = self.msgr_of(room_id);
        self.rt.spawn(async move {
            if let Err(e) = msgr.delete_thread(&portal).await {
                log::warn!("messenger: chat not deleted there: {e}");
            }
        });
    }

    /// Starts a poll; it shows when Messenger sends it back.
    pub(crate) fn msgr_send_poll(&self, room_id: &str, portal: String, question: &str, answers: Vec<String>) -> R<String> {
        if answers.len() < 2 {
            return Err(EngineError::msg("a poll needs at least two answers"));
        }
        let (msgr, q) = (self.msgr_of(room_id), question.to_string());
        self.rt.block_on(async move { msgr.create_poll(&portal, &q, &answers).await })?;
        Ok(String::new())
    }

    /// Our answers to a poll: the poll's Messenger ID is in its message.
    pub(crate) fn msgr_vote_poll(&self, room_id: &str, portal: String, poll_event_id: &str, answers: Vec<String>) -> R<()> {
        let content: Option<String> = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [poll_event_id], |r| r.get(0)).optional()?;
        let poll_id = content
            .and_then(|c| serde_json::from_str::<Value>(&c).ok())
            .and_then(|c| c["com.omnichat.msgr_poll"].as_i64())
            .ok_or_else(|| EngineError::msg("unknown poll"))?;
        let msgr = self.msgr_of(room_id);
        self.rt.block_on(async move { msgr.vote_poll(&portal, poll_id, &answers).await })
    }

    /// A text whose "@Name" parts mention people of the chat (`[{user_id, name}]`): shown with
    /// the names here (`com.omnichat.mentions`), sent with Messenger's mentions.
    pub(crate) fn msgr_send_text_mentions(&self, room_id: String, text: String, reply_to: String, list: &[Value]) -> R<String> {
        let mut map = serde_json::Map::new();
        let mut picks = vec![];
        for m in list {
            let (Some(uid), Some(name)) = (m["user_id"].as_str(), m["name"].as_str()) else { continue };
            if name.is_empty() || !text.contains(&format!("@{name}")) || !uid.starts_with("@messenger_") || fbid_of(uid).is_none() {
                continue;
            }
            map.insert(name.to_string(), Value::from(uid));
            picks.push(format!("{name}\t{uid}"));
        }
        let map = if map.is_empty() { Value::Null } else { Value::Object(map) };
        self.send_text_with(room_id, text, reply_to, picks, map)
    }
}

/// The fbid of an app user ID (`@messenger_<fbid>:…`), or of a bare fbid.
fn fbid_of(user_id: &str) -> Option<i64> {
    let rest = user_id.strip_prefix("@messenger_").map(|r| r.split(':').next().unwrap_or(r)).unwrap_or(user_id);
    rest.parse().ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn user_ids() {
        assert_eq!(super::fbid_of("@messenger_1234:omni.local"), Some(1234));
        assert_eq!(super::fbid_of("1234"), Some(1234));
        assert_eq!(super::fbid_of("@whatsapp_1_s.whatsapp.net:omni.local"), None);
    }
}
