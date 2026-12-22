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

    /// A WhatsApp group's admin actions (desktop and paired computer, through `dispatch`):
    /// `action` "announce" | "locked" | "approval" (`on`: the setting), "invite_link" (`on`:
    /// make a new one), "join_requests" (the IDs asking to join, as JSON), "approve" |
    /// "reject" (`user_id` asking to join). Answers the link or the list, else "".
    pub(crate) fn whatsapp_group_admin(&self, room_id: &str, action: &str, user_id: &str, on: bool) -> R<String> {
        let (network, _, group) = self.portal(room_id)?;
        if network != "whatsapp" || !group.ends_with("@g.us") {
            return Err(EngineError::msg("Not available on this network."));
        }
        let wa = self.wa_of(room_id);
        let user = crate::engine_wa::wa_jid(user_id);
        let action = action.to_string();
        self.rt.block_on(async move {
            match action.as_str() {
                "announce" | "locked" | "approval" => wa.set_group_setting(&group, &action, on).await.map(|_| String::new()),
                "invite_link" => wa.group_invite_link(&group, on).await,
                "join_requests" => wa.join_requests(&group).await.map(|ids| json!(ids).to_string()),
                "approve" | "reject" => wa.answer_join_request(&group, &user, action == "approve").await.map(|_| String::new()),
                other => Err(EngineError::msg(format!("unknown group action {other}"))),
            }
        })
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
        let event = self.pending(&network, &room_id, content)?;
        let (wa, inbox, ev) = (self.wa_of(&room_id), self.inbox.clone(), event.clone());
        self.rt.spawn(async move {
            match wa.send_contact(&portal, &name, &vcard).await {
                Ok(id) => inbox.sent(&ev, Some(&id), None),
                Err(e) => inbox.sent(&ev, None, Some(&e.to_string())),
            }
        });
        Ok(event)
    }

    // ---- Events, answers to business messages, group invites (wa/events.rs) ----

    /// Creates a WhatsApp event in a chat (times in ms, 0 for none; `as_call`: a call event).
    /// Returns the message's event ID at once; it is sent in the background.
    #[allow(clippy::too_many_arguments)]
    pub fn whatsapp_send_event(&self, room_id: String, name: String, description: String, start_ms: i64, end_ms: i64, place: String, as_call: bool) -> R<String> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network != "whatsapp" {
            return Err(EngineError::msg("Not available on this network."));
        }
        if name.trim().is_empty() {
            return Err(EngineError::msg("Give the event a name."));
        }
        if end_ms > 0 && end_ms < start_ms {
            return Err(EngineError::msg("The event ends before it starts."));
        }
        let content = crate::wa::event_content(&name, &description, start_ms, end_ms, &place, as_call);
        let event = self.pending(&network, &room_id, content)?;
        let (wa, inbox, ev, room) = (self.wa_of(&room_id), self.inbox.clone(), event.clone(), room_id.clone());
        self.rt.spawn(async move {
            match wa.send_event(&room, &portal, &name, &description, start_ms, end_ms, &place, as_call).await {
                Ok(id) => inbox.sent(&ev, Some(&id), None),
                Err(e) => inbox.sent(&ev, None, Some(&e.to_string())),
            }
        });
        Ok(event)
    }

    /// Which phone numbers (with their country code, any spelling) have WhatsApp, 50 at most at
    /// a time: [{phone, on_whatsapp, jid}]. [phones_json] a JSON list. Nothing is sent to them.
    pub fn whatsapp_check_numbers(&self, login_id: String, phones_json: String) -> R<String> {
        let phones: Vec<String> = serde_json::from_str(&phones_json).map_err(|_| EngineError::msg("phones: a JSON list of phone numbers"))?;
        if phones.is_empty() || phones.len() > 50 {
            return Err(EngineError::msg("phones: 1 to 50 numbers at a time"));
        }
        let wa = self.wa.of(&login_id);
        let found = self.rt.block_on(async move { wa.check_numbers(&phones).await })?;
        Ok(json!(found.into_iter().map(|(p, j)| json!({ "phone": p, "on_whatsapp": j.is_some(), "jid": j })).collect::<Vec<_>>()).to_string())
    }

    /// Answers a WhatsApp event: "going", "not_going" or "maybe".
    pub fn whatsapp_answer_event(&self, room_id: String, event_id: String, answer: String) -> R<()> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network != "whatsapp" {
            return Err(EngineError::msg("Not available on this network."));
        }
        let (_, remote, _) = self.inbox.remote_of(&event_id).ok_or_else(|| EngineError::msg("message not found"))?;
        let wa = self.wa_of(&room_id);
        self.rt.block_on(async move { wa.answer_event(&room_id, &portal, &remote, &answer).await })
    }

    /// Answers a WhatsApp business message with its answer number `index` (of its
    /// "com.omnichat.wa_answers"). Returns the answer's event ID.
    pub fn whatsapp_answer_business(&self, room_id: String, event_id: String, index: u32) -> R<String> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network != "whatsapp" {
            return Err(EngineError::msg("Not available on this network."));
        }
        let (_, remote, sender) = self.inbox.remote_of(&event_id).ok_or_else(|| EngineError::msg("message not found"))?;
        let content: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&event_id], |r| r.get(0))?;
        let c: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
        let answer = c["com.omnichat.wa_answers"].get(index as usize).cloned().ok_or_else(|| EngineError::msg("This answer isn't there."))?;
        let label = answer["label"].as_str().unwrap_or_default().to_string();
        let shown = json!({ "msgtype": "m.text", "body": label, "com.omnichat.wa_business": true,
                            "m.relates_to": { "m.in_reply_to": { "event_id": event_id } } });
        let ev = self.pending(&network, &room_id, shown)?;
        let (wa, inbox, ev2) = (self.wa_of(&room_id), self.inbox.clone(), ev.clone());
        self.rt.spawn(async move {
            match wa.answer_business(&portal, &remote, &sender, &answer).await {
                Ok(id) => inbox.sent(&ev2, Some(&id), None),
                Err(e) => inbox.sent(&ev2, None, Some(&e.to_string())),
            }
        });
        Ok(ev)
    }

    /// Sends a chat an invite card to a WhatsApp group (`group_room_id`) the user can invite to.
    pub fn whatsapp_send_group_invite(&self, room_id: String, group_room_id: String) -> R<String> {
        let (network, _, portal) = self.portal(&room_id)?;
        let (gnet, _, group) = self.portal(&group_room_id)?;
        if network != "whatsapp" || gnet != "whatsapp" || !group.ends_with("@g.us") {
            return Err(EngineError::msg("Not available on this network."));
        }
        let name: String = self.inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [&group_room_id], |r| r.get(0)).unwrap_or_default();
        let content = json!({ "msgtype": "m.text", "com.omnichat.wa_invite": { "group": group, "code": "", "name": name, "admin": "" } });
        let mut content = content;
        crate::said::mark_then(&mut content, "Invitation to join the WhatsApp group %1$s", &[if name.is_empty() { "?" } else { name.as_str() }], "");
        let event = self.pending(&network, &room_id, content)?;
        let (wa, inbox, ev) = (self.wa_of(&room_id), self.inbox.clone(), event.clone());
        self.rt.spawn(async move {
            match wa.send_group_invite(&portal, &group, &name).await {
                Ok(id) => inbox.sent(&ev, Some(&id), None),
                Err(e) => inbox.sent(&ev, None, Some(&e.to_string())),
            }
        });
        Ok(event)
    }

    /// The favourite chats of a WhatsApp account's phone (its "Favourites" filter, which is not
    /// its pinned chats), in its order: {known, rooms}. Not known until the phone sent its list.
    pub fn whatsapp_favorites(&self, login_id: String) -> String {
        let list = self.wa.of(&login_id).favorites();
        let known = list.is_some();
        let rooms: Vec<String> = list.unwrap_or_default().into_iter().filter(|r| !self.inbox.private.has(r)).collect();
        json!({ "known": known, "rooms": rooms }).to_string()
    }
}
