// WhatsApp for the app, beyond messages: group invites joined from a card or a link,
// contact cards sent, and chat settings changed here sent to WhatsApp's app state (pin,
// archive, mute, read or unread, starred messages) so the phone shows them too.

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::wa::ChatSetting;

type R<T> = Result<T, EngineError>;

impl Engine {
    /// Sends a chat setting changed here to WhatsApp, in the background (other networks:
    /// nothing; failures are logged, the change stays here).
    pub(crate) fn wa_push(&self, room_id: &str, setting: ChatSetting) {
        let Ok((network, _, chat)) = self.portal(room_id) else { return };
        if network != "whatsapp" {
            return;
        }
        let wa = self.wa_of(room_id);
        let room = room_id.to_string();
        self.rt.spawn(async move {
            match wa.push_setting(&room, &chat, setting).await {
                // Archiving unpins on the phone: here too.
                Ok(()) if setting == ChatSetting::Archive(true) => wa.on_pin(&chat, false),
                Ok(()) => {}
                Err(e) => log::warn!("whatsapp: chat setting {setting:?} not sent: {e}"),
            }
        });
    }

    /// Stars or unstars a WhatsApp message there too (other networks: nothing).
    pub(crate) fn wa_push_star(&self, room_id: &str, event_id: &str, on: bool) {
        let Ok((network, _, chat)) = self.portal(room_id) else { return };
        if network != "whatsapp" {
            return;
        }
        let Some((_, remote, sender)) = self.inbox.remote_of(event_id) else { return };
        if remote.starts_with("pending-") {
            return;
        }
        let wa = self.wa_of(room_id);
        self.rt.spawn(async move {
            if let Err(e) = wa.push_star(&chat, &remote, &sender, on).await {
                log::warn!("whatsapp: star not sent: {e}");
            }
        });
    }
}

#[uniffi::export]
impl Engine {
    /// Joins the WhatsApp group of an invite card (a message with "com.omnichat.wa_invite"):
    /// {"room_id": the group's room ("" while pending), "pending": an admin has to approve}.
    pub fn wa_join_invite(&self, room_id: String, event_id: String) -> R<String> {
        let (network, _, _) = self.portal(&room_id)?;
        if network != "whatsapp" {
            return Err(EngineError::msg("Not available on this network."));
        }
        let c: Option<String> = self
            .inbox
            .db()
            .query_row("SELECT content FROM event WHERE event_id=? AND room_id=?", [&event_id, &room_id], |r| r.get(0))
            .ok();
        let invite = c.and_then(|c| serde_json::from_str::<Value>(&c).ok()).map(|c| c["com.omnichat.wa_invite"].clone()).filter(|i| i.is_object());
        let invite = invite.ok_or_else(|| EngineError::msg("not a group invite"))?;
        let wa = self.wa_of(&room_id);
        let (room, pending) = self.rt.block_on(async move { wa.join_invite(&invite).await })?;
        Ok(json!({ "room_id": room, "pending": pending }).to_string())
    }

    /// Joins a WhatsApp group from an invite link (https://chat.whatsapp.com/…) seen in a
    /// chat of the account (`room_id`): same answer as wa_join_invite.
    pub fn wa_join_link(&self, room_id: String, link: String) -> R<String> {
        let (network, _, _) = self.portal(&room_id)?;
        if network != "whatsapp" || crate::wa::invite_link_code(&link).is_none() {
            return Err(EngineError::msg("not a WhatsApp group link"));
        }
        let wa = self.wa_of(&room_id);
        let (room, pending) = self.rt.block_on(async move { wa.join_link(&link).await })?;
        Ok(json!({ "room_id": room, "pending": pending }).to_string())
    }

    /// Sends a contact card (`phones_json`: its numbers, ["+33 6 …", …]); WhatsApp only.
    /// Returns the message's event ID at once; it is sent in the background.
    pub fn send_contact(&self, room_id: String, name: String, phones_json: String) -> R<String> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network != "whatsapp" {
            return Err(EngineError::msg("Not available on this network."));
        }
        let phones: Vec<String> = serde_json::from_str(&phones_json).map_err(|e| EngineError::msg(e.to_string()))?;
        if name.trim().is_empty() && phones.iter().all(|p| p.trim().is_empty()) {
            return Err(EngineError::msg("an empty contact"));
        }
        let vcard = crate::wa::build_vcard(&name, &phones);
        let content = crate::wa::contact_content(&name, &vcard);
        let event = self.inbox.clone().add_pending(&network, &room_id, content);
        let (wa, inbox, ev) = (self.wa_of(&room_id), self.inbox.clone(), event.clone());
        self.rt.spawn(async move {
            match wa.send_contact(&portal, &name, &vcard).await {
                Ok(id) => inbox.sent(&ev, Some(&id), None),
                Err(e) => inbox.sent(&ev, None, Some(&e.to_string())),
            }
        });
        Ok(event)
    }
}
