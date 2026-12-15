// Google Messages (RCS)'s part of what the app asks beyond texts: reactions, deleting for the
// user, typing, files sent and opened, older history. engine.rs and the other shared files call
// in here with one line each (`gm_*`), so the network's code stays in one place.

use serde_json::Value;

use crate::engine::{Engine, EngineError};
use crate::inbox::now_ms;

type R<T> = Result<T, EngineError>;

impl Engine {
    fn gm_portal(&self, room: &str) -> Option<String> {
        self.inbox.portal(room).filter(|p| p.0 == crate::gm::NET).map(|p| p.2)
    }

    /// A reaction already shown here (`key` empty: taken back), sent to the phone; shown as
    /// before when the phone refuses it.
    pub(crate) fn gm_react(&self, room: &str, remote: String, key: String, old: String) {
        let Some(portal) = self.gm_portal(room) else { return };
        let (gm, inbox, room) = (self.gm.clone(), self.inbox.clone(), room.to_string());
        self.rt.spawn(async move {
            if let Err(e) = gm.react(&portal, &remote, &key, &old).await {
                log::warn!("google messages reaction failed: {e}");
                inbox.react(crate::gm::NET, &room, &remote, "", true, &old, now_ms());
            }
        });
    }

    /// A message hidden here: deleted on the phone too (Google Messages deletes for the user).
    pub(crate) fn gm_hide_message(&self, room: &str, event: &str) {
        if self.gm_portal(room).is_none() {
            return;
        }
        let Some((_, remote, _)) = self.inbox.remote_of(event) else { return };
        if remote.starts_with("pending-") {
            return;
        }
        // A second file of a message goes with the message (the phone deletes it whole).
        let id = remote.split('/').next().unwrap_or_default().to_string();
        let gm = self.gm.clone();
        self.rt.spawn(async move {
            if let Err(e) = gm.delete_message(&id).await {
                log::info!("google messages delete: {e}");
            }
        });
    }

    pub(crate) fn gm_typing(&self, room: &str, typing: bool) {
        let Some(portal) = self.gm_portal(room) else { return };
        let gm = self.gm.clone();
        self.rt.spawn(async move { gm.typing(&portal, typing).await });
    }

    /// A file of a message, downloaded from Google and opened with its key.
    pub(crate) fn gm_download(&self, source: &Value) -> R<Vec<u8>> {
        let (gm, s) = (self.gm.clone(), source.clone());
        self.rt.block_on(async move { gm.download(&s).await })
    }

    /// A photo, video or file already shown pending (`event`): put up, then sent by the phone.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn gm_send_media(&self, room: &str, event: &str, data: Vec<u8>, name: String, mime: String, caption: String, reply_to: Option<String>) {
        let Some(portal) = self.gm_portal(room) else { return };
        let (gm, inbox, ev) = (self.gm.clone(), self.inbox.clone(), event.to_string());
        self.rt.spawn(async move {
            if let Err(e) = gm.send_media(&ev, &portal, data, &name, &mime, &caption, reply_to).await {
                log::warn!("google messages media send failed: {e}");
                inbox.sent(&ev, None, Some(&e.to_string()));
            }
        });
    }

    /// Archived or muted here: on the phone too (a mute with an end stays here only: Google
    /// Messages mutes for good or not at all).
    pub(crate) fn gm_push_state(&self, room: &str, s: crate::inbox::NetChatState) {
        let Some(portal) = self.gm_portal(room) else { return };
        let gm = self.gm.clone();
        self.rt.spawn(async move {
            if let Some(on) = s.archived
                && let Err(e) = gm.set_archived(&portal, on).await {
                    log::info!("google messages archive: {e}");
                }
            if let Some(on) = s.muted_until.and_then(crate::gm::mute_for_phone)
                && let Err(e) = gm.set_muted(&portal, on).await {
                    log::info!("google messages mute: {e}");
                }
        });
    }

    pub(crate) fn gm_want_older(&self, room: &str) {
        let Some(portal) = self.gm_portal(room) else { return };
        self.gm.want_older(room, &portal);
    }
}
