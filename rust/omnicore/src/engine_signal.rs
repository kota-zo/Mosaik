// Signal's part of a group chat's settings: name, description, picture, timer, adding and
// removing people, leaving (signal/groups.rs). engine_wa.rs and engine.rs call in here with one
// line each (`sg_*`); each returns None for a chat that isn't a Signal group.

use serde_json::Value;

use crate::engine::{Engine, EngineError};
use crate::inbox::ME;

type R<T> = Result<T, EngineError>;

impl Engine {
    /// The portal of a Signal group's chat ("group:…"), or None.
    pub(crate) fn sg_group(&self, room: &str) -> Option<String> {
        self.inbox.portal(room).filter(|p| p.0 == crate::signal::NET && p.2.starts_with("group:")).map(|p| p.2)
    }

    /// Runs `f` with the Signal account the chat is filed under.
    fn sg_wait<F, Fut>(&self, room: &str, f: F) -> R<()>
    where
        F: FnOnce(crate::signal::Signal) -> Fut,
        Fut: std::future::Future<Output = Result<(), String>>,
    {
        let sg = self.sg_of(room);
        self.rt.block_on(f(sg)).map_err(EngineError::msg)
    }

    pub(crate) fn sg_set_room_name(&self, room: &str, name: &str) -> Option<R<()>> {
        let portal = self.sg_group(room)?;
        let name = name.to_string();
        Some(self.sg_wait(room, |sg| async move { sg.rename_group(&portal, &name).await }))
    }

    pub(crate) fn sg_set_room_topic(&self, room: &str, topic: &str) -> Option<R<()>> {
        let portal = self.sg_group(room)?;
        let topic = topic.to_string();
        Some(self.sg_wait(room, |sg| async move { sg.set_group_description(&portal, &topic).await }))
    }

    pub(crate) fn sg_set_room_avatar(&self, room: &str, path: &str) -> Option<R<()>> {
        let portal = self.sg_group(room)?;
        let data = match std::fs::read(path) {
            Ok(d) => d,
            Err(e) => return Some(Err(EngineError::msg(e.to_string()))),
        };
        Some(self.sg_wait(room, |sg| async move { sg.set_group_avatar(&portal, data).await }))
    }

    pub(crate) fn sg_group_set_disappearing(&self, room: &str, ms: i64) -> Option<R<()>> {
        let portal = self.sg_group(room)?;
        let secs = (ms / 1000).clamp(0, i64::from(u32::MAX)) as u32;
        Some(self.sg_wait(room, |sg| async move { sg.set_group_timer(&portal, secs).await }))
    }

    /// Adds ("invite"/"join") or removes ("leave"/"ban") someone; leaves the group for us.
    pub(crate) fn sg_set_membership(&self, room: &str, user_id: &str, membership: &str) -> Option<R<()>> {
        let portal = self.sg_group(room)?;
        let own = user_id.is_empty() || user_id == ME;
        let r = if own {
            if membership != "leave" {
                return Some(Ok(()));
            }
            self.sg_wait(room, |sg| async move { sg.leave_group(&portal).await }).and_then(|_| self.set_archived(room.to_string(), true))
        } else {
            let who = sg_remote(user_id);
            match membership {
                "invite" | "join" => self.sg_wait(room, |sg| async move { sg.add_group_member(&portal, &who).await }),
                _ => self.sg_wait(room, |sg| async move { sg.remove_group_member(&portal, &who).await }),
            }
        };
        Some(r)
    }

    /// A Signal group's chat info: what it allows from our role; its state fetched again when
    /// old.
    pub(crate) fn sg_group_room_info(&self, room: &str, o: &mut Value) {
        let Some(portal) = self.sg_group(room) else { return };
        crate::engine::merge_caps(&mut o["caps"], self.sg_of(room).group_caps(&portal));
        if o["disappear_ms"].as_i64().unwrap_or(0) == 0 {
            o["disappear_ms"] = self.inbox.setting(&format!("disappear:{room}")).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0).into();
        }
        let _rt = self.rt.enter();
        self.sg_of(room).group_opened(&portal);
    }
}

/// A Signal user's ID ("uuid", "PNI:uuid") from the app's user ID ("@signal_<id>:server") or
/// a bare one.
fn sg_remote(user_id: &str) -> String {
    let id = user_id.strip_prefix("@signal_").and_then(|r| r.split(':').next()).unwrap_or(user_id);
    match id.strip_prefix("PNI_") {
        Some(u) => format!("PNI:{u}"),
        None => id.to_string(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn remote_ids() {
        assert_eq!(super::sg_remote("@signal_4fb4b4b8-5d0b-4c2d-9c1e-0a6b1c9b7d11:omni.local"), "4fb4b4b8-5d0b-4c2d-9c1e-0a6b1c9b7d11");
        assert_eq!(super::sg_remote("@signal_PNI_4fb4b4b8-5d0b-4c2d-9c1e-0a6b1c9b7d11:omni.local"), "PNI:4fb4b4b8-5d0b-4c2d-9c1e-0a6b1c9b7d11");
        assert_eq!(super::sg_remote("4fb4b4b8-5d0b-4c2d-9c1e-0a6b1c9b7d11"), "4fb4b4b8-5d0b-4c2d-9c1e-0a6b1c9b7d11");
    }
}
