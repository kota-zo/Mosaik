// Signal's part of what the app asks beyond messages: a chat's state written to the account's
// storage service (pinned, archived, muted, marked unread), blocking, message requests, the
// timer of disappearing messages, polls, view once media and deleting for the user only.
// engine.rs and the other shared files call in here with one line each (`sg_*`), so Signal's
// code stays in one place.

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::signal::storage::Change;

type R<T> = Result<T, EngineError>;

/// A chat setting changed in the app, for the storage service.
#[derive(Debug, Clone, Copy)]
pub(crate) enum SgSetting {
    Pin(bool),
    Archive(bool),
    /// Until when (ms; -1 always, 0 not muted).
    Mute(i64),
    Unread(bool),
}

impl Engine {
    /// The Signal chat of a room, or None for another network's.
    pub(crate) fn sg_portal(&self, room: &str) -> Option<String> {
        self.inbox.portal(room).filter(|p| p.0 == crate::signal::NET).map(|p| p.2)
    }

    /// Writes a chat's setting to Signal's storage service too (other networks: nothing).
    pub(crate) fn sg_push(&self, room: &str, setting: SgSetting) {
        let Some(portal) = self.sg_portal(room) else { return };
        let sg = self.sg_of(room);
        self.rt.spawn(async move {
            let r = match setting {
                SgSetting::Pin(on) => sg.storage_pin(&portal, on).await,
                SgSetting::Archive(on) => sg.storage_change(&portal, &[Change::Archived(on)]).await,
                SgSetting::Mute(until) => sg.storage_change(&portal, &[Change::Muted(crate::signal::chats::muted_to(until))]).await,
                SgSetting::Unread(on) => sg.storage_change(&portal, &[Change::MarkedUnread(on)]).await,
            };
            if let Err(e) = r {
                log::warn!("signal: chat setting {setting:?} not written: {e}");
            }
        });
    }

    /// A Signal chat's page: what the app may offer there, its timer, whether it is blocked.
    pub(crate) fn sg_room_info(&self, room: &str, is_dm: bool, o: &mut Value) {
        let Some(portal) = self.sg_portal(room) else { return };
        crate::engine::merge_caps(&mut o["caps"], crate::signal::room_caps(is_dm));
        let (secs, _) = self.sg_of(room).timer_of(&portal);
        o["disappear_ms"] = json!(i64::from(secs) * 1000);
    }

    pub(crate) fn sg_set_blocked(&self, room: &str, block: bool) -> Option<R<()>> {
        let portal = self.sg_portal(room)?;
        let sg = self.sg_of(room);
        Some(self.rt.block_on(async move { sg.set_blocked(&portal, block).await }).map_err(EngineError::msg))
    }

    pub(crate) fn sg_set_disappearing(&self, room: &str, ms: i64) -> Option<R<()>> {
        let portal = self.sg_portal(room)?;
        let sg = self.sg_of(room);
        let secs = (ms / 1000).clamp(0, u32::MAX as i64) as u32;
        Some(self.rt.block_on(async move { sg.set_timer(&portal, secs).await }).map_err(EngineError::msg))
    }

    pub(crate) fn sg_accept_request(&self, room: &str) -> Option<R<()>> {
        let portal = self.sg_portal(room)?;
        let sg = self.sg_of(room);
        Some(self.rt.block_on(async move { sg.accept_request(&portal).await }).map_err(EngineError::msg))
    }

    /// A chat deleted here: a message request declined, or the chat deleted on the phone too
    /// (for the user only). Done in the background.
    pub(crate) fn sg_delete_chat(&self, room: &str) {
        let Some(portal) = self.sg_portal(room) else { return };
        let sg = self.sg_of(room);
        // Before the chat is hidden: whether it was a request, its newest messages.
        let (request, newest) = (self.inbox.is_request(room), sg.newest_of(room));
        self.rt.spawn(async move {
            if let Err(e) = sg.delete_chat(&portal, request, &newest).await {
                log::info!("signal: chat deletion not told to the phone: {e}");
            }
        });
    }

    /// A message deleted here for the user only: on the phone too.
    pub(crate) fn sg_hide_message(&self, room: &str, event: &str) {
        let Some(portal) = self.sg_portal(room) else { return };
        let Some((_, remote, _)) = self.inbox.remote_of(event) else { return };
        if remote.starts_with("pending-") {
            return;
        }
        let sg = self.sg_of(room);
        self.rt.spawn(async move {
            let _ = sg.delete_for_me(&portal, &[remote]).await;
        });
    }

    pub(crate) fn sg_send_poll(&self, room: &str, question: &str, answers: &[String], max_selections: i64) -> Option<R<String>> {
        let portal = self.sg_portal(room)?;
        let (sg, q, a) = (self.sg_of(room), question.to_string(), answers.to_vec());
        Some(self.rt.block_on(async move { sg.send_poll(&portal, &q, &a, max_selections > 1).await }).map_err(EngineError::msg))
    }

    pub(crate) fn sg_vote_poll(&self, room: &str, poll_event: &str, answers: &[String]) -> Option<R<()>> {
        let portal = self.sg_portal(room)?;
        let Some((_, remote, _)) = self.inbox.remote_of(poll_event) else { return Some(Err(EngineError::msg("unknown poll"))) };
        let (sg, a) = (self.sg_of(room), answers.to_vec());
        Some(self.rt.block_on(async move { sg.vote_poll(&portal, &remote, &a).await }).map_err(EngineError::msg))
    }

    /// Ends a Signal poll the user made.
    pub(crate) fn sg_close_poll(&self, room: &str, poll_event: &str) -> Option<R<()>> {
        let portal = self.sg_portal(room)?;
        let Some((_, remote, _)) = self.inbox.remote_of(poll_event) else { return Some(Err(EngineError::msg("unknown poll"))) };
        let sg = self.sg_of(room);
        Some(self.rt.block_on(async move { sg.close_poll(&portal, &remote).await }).map_err(EngineError::msg))
    }

    /// View once media opened here: the phone and the sender told.
    pub(crate) fn sg_view_once_opened(&self, room: &str, remote: &str) {
        let Some(portal) = self.sg_portal(room) else { return };
        let (sg, remote) = (self.sg_of(room), remote.to_string());
        self.rt.spawn(async move {
            if let Err(e) = sg.view_once_opened(&portal, &remote).await {
                log::info!("signal: view once not told: {e}");
            }
        });
    }

    /// A text whose "@Name" parts mention people (`[{user_id, name}]`): shown with the names
    /// here (`com.omnichat.mentions`), sent with Signal's mentions.
    pub(crate) fn sg_send_text_mentions(&self, room_id: String, text: String, reply_to: String, list: &[Value]) -> R<String> {
        let mut map = serde_json::Map::new();
        let mut picks = vec![];
        for m in list {
            let (Some(uid), Some(name)) = (m["user_id"].as_str(), m["name"].as_str()) else { continue };
            if name.is_empty() || !text.contains(&format!("@{name}")) || crate::signal::actions::aci_of_user(uid).is_none() {
                continue;
            }
            map.insert(name.to_string(), json!(uid));
            picks.push(format!("{name}\t{uid}"));
        }
        let map = if map.is_empty() { Value::Null } else { Value::Object(map) };
        self.send_text_with(room_id, text, reply_to, picks, map)
    }

    /// Keeps the Signal sticker pack of a sticker message for the picker.
    pub(crate) fn sg_import_sticker_pack(&self, content: &Value) -> R<String> {
        let (id, key) = crate::signal::Signal::pack_of_content(content).ok_or_else(|| EngineError::msg("this sticker isn't from a pack"))?;
        // A pack is the same for every account: the first one fetches it.
        let sg = self.sg.main();
        self.rt.block_on(async move { sg.import_sticker_pack(&id, &key).await }).map_err(EngineError::msg)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::Value;

    use crate::engine::Engine;

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    #[test]
    fn phone_chats_are_listed_before_their_first_message() {
        let dir = std::env::temp_dir().join(format!("omnicore-sg-{}", crate::inbox::now_ms()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Quiet)).unwrap();
        let me = "11111111-1111-1111-1111-111111111111";
        let (a, _) = e.inbox.room_for("signal", me, "22222222-2222-2222-2222-222222222222", true, "Ana");
        let (b, _) = e.inbox.room_for("signal", me, "33333333-3333-3333-3333-333333333333", true, "Bo");
        let ids = |e: &Engine| -> Vec<String> {
            let v: Value = serde_json::from_str(&e.list_rooms("signal".into(), 0, false).unwrap()).unwrap();
            v.as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()).collect()
        };
        assert!(ids(&e).is_empty());
        // In the phone's order: Bo first.
        e.inbox.set_setting(&format!("listed.{a}"), "4");
        e.inbox.set_setting(&format!("listed.{b}"), "1");
        assert_eq!(ids(&e), vec![b.clone(), a.clone()]);
        let info: Value = serde_json::from_str(&e.room_info(a.clone()).unwrap()).unwrap();
        assert_eq!((info["caps"]["block"].as_bool(), info["caps"]["disappear"].as_bool(), info["disappear_ms"].as_i64()), (Some(true), Some(true), Some(0)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
