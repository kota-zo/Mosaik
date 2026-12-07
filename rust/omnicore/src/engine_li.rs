//! LinkedIn in the engine: its login step (linkedin.com's own page in the app's web view),
//! and what the chat screen does in a LinkedIn chat (send, react, mute…), handed to the
//! chat's account (linkedin.rs).

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::inbox::now_ms;
use crate::linkedin::{Li, NET};

type R<T> = Result<T, EngineError>;

impl Engine {
    pub(crate) fn li_of(&self, room: &str) -> Li {
        self.li.of_room(&self.login_of(room))
    }

    /// The login step: LinkedIn's login page; once it reaches the feed, the session's cookies
    /// (and the X-LI-Track the page sends, when seen) come back to `li_submit_login`.
    pub(crate) fn li_login_step(&self, slot: u32) -> Value {
        let field = |name: &str, required: bool| json!({ "id": name, "required": required, "sources": [{ "type": "cookie", "name": name, "cookie_domain": "linkedin.com" }] });
        let mut fields = vec![field("li_at", true), field("JSESSIONID", true)];
        for f in ["bcookie", "bscookie", "lidc", "li_mc", "liap", "li_theme", "timezone", "lang", "li_rm", "li_gc", "sdui_ver", "li_alerts"] {
            fields.push(field(f, false));
        }
        // The page's own X-LI-Track (its front-end version), from its API calls.
        fields.push(json!({ "id": "x-li-track", "required": false,
            "sources": [{ "type": "request_header", "name": "x-li-track", "request_url_regex": "^https://www\\.linkedin\\.com/(voyager|realtime)/" }] }));
        json!({
            "type": "cookies", "step_id": "cookies",
            "instructions": "Log in to LinkedIn.",
            "cookies": {
                "url": crate::linkedin::LOGIN_URL,
                // The session is made by the browser the account then speaks as (a desktop one:
                // the messaging calls are those of linkedin.com on a computer).
                "user_agent": self.li.slot(slot).unwrap_or_else(|| self.li.main()).browser().user_agent(),
                "wait_for_url_pattern": "^https://www\\.linkedin\\.com/(feed|messaging|mynetwork|notifications|jobs|in/)",
                "fields": fields,
            }
        })
    }

    /// Connects the login's account with what the page gave (cookies, X-LI-Track).
    pub(crate) fn li_connect_login(&self, slot: u32, input: &std::collections::HashMap<String, String>) -> R<()> {
        let track = input.get("x-li-track").cloned().filter(|t| !t.is_empty());
        let cookies = input
            .iter()
            .filter(|(k, v)| !v.is_empty() && k.as_str() != "x-li-track")
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        let li = self.li.slot(slot).ok_or_else(|| EngineError::msg("This login has ended: start it again."))?;
        self.rt.block_on(async move { li.connect(Some(cookies), track).await })
    }

    /// Sends a text already shown as pending. Mentions: "<name>\t<user ID>".
    pub(crate) fn li_dispatch_text(&self, room: &str, event: &str, portal: String, text: String, reply: Option<(String, String, String)>, mentions: Vec<String>) {
        let li = self.li_of(room);
        let (inbox, ev, room) = (self.inbox.clone(), event.to_string(), room.to_string());
        let mentions: Vec<(String, String)> = mentions
            .iter()
            .filter_map(|m| m.split_once('\t'))
            .filter_map(|(n, u)| crate::names::split_user(u).filter(|(net, _)| *net == NET).map(|(_, id)| (n.to_string(), id.to_string())))
            .collect();
        self.rt.spawn(async move {
            match li.send_text(&room, &portal, &text, &mentions, reply.as_ref().map(|r| r.1.as_str())).await {
                Ok(id) => inbox.sent(&ev, Some(&id), None),
                Err(e) => {
                    log::warn!("linkedin send failed: {e}");
                    inbox.sent(&ev, None, Some(&e.to_string()));
                }
            }
        });
    }

    /// Text with "@Name" mentions of the chat's members.
    pub(crate) fn li_send_text_mentions(&self, room_id: String, text: String, reply_to: String, list: &[Value]) -> R<String> {
        let mut picks = vec![];
        for m in list {
            let (Some(uid), Some(name)) = (m["user_id"].as_str(), m["name"].as_str()) else { continue };
            if !name.is_empty() && text.contains(&format!("@{name}")) && crate::names::split_user(uid).is_some_and(|(n, _)| n == NET) {
                picks.push(format!("{name}\t{uid}"));
            }
        }
        self.send_text_with(room_id, text, reply_to, picks, Value::Null)
    }

    /// A photo, file or voice note already shown as pending.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn li_send_media(&self, room: &str, event: &str, portal: String, data: Vec<u8>, name: String, mime: String, voice: bool, duration_ms: i64, caption: String) {
        let li = self.li_of(room);
        let (inbox, ev, room) = (self.inbox.clone(), event.to_string(), room.to_string());
        self.rt.spawn(async move {
            match li.send_media(&room, &portal, data, &name, &mime, voice, duration_ms, &caption).await {
                Ok(id) => inbox.sent(&ev, Some(&id), None),
                Err(e) => {
                    log::warn!("linkedin media send failed: {e}");
                    inbox.sent(&ev, None, Some(&e.to_string()));
                }
            }
        });
    }

    /// Our reaction changed here (`key`, "" for none; `old` the one before): LinkedIn has one
    /// call to add an emoji and one to take it back.
    pub(crate) fn li_react(&self, room_id: &str, remote: String, key: String, old: String) {
        let li = self.li_of(room_id);
        let (inbox, room) = (self.inbox.clone(), room_id.to_string());
        self.rt.spawn(async move {
            let mut res = Ok(());
            if !old.is_empty() && old != key {
                res = li.react(&remote, &old, false).await;
            }
            if res.is_ok() && !key.is_empty() {
                res = li.react(&remote, &key, true).await;
            }
            if let Err(e) = res {
                log::warn!("linkedin reaction failed: {e}");
                // Not sent: the reaction goes back to how it was.
                inbox.react(NET, &room, &remote, "", true, &old, now_ms());
            }
        });
    }

    /// Muted or unmuted here: on LinkedIn too (all or nothing, no end time there).
    pub(crate) fn li_push_mute(&self, room_id: &str, until: i64) {
        let Some((network, _, portal)) = self.inbox.portal(room_id) else { return };
        if network != NET {
            return;
        }
        let li = self.li_of(room_id);
        let muted = until < 0 || until > now_ms();
        self.rt.spawn(async move {
            if let Err(e) = li.set_muted(&portal, muted).await {
                log::info!("linkedin mute: {e}");
            }
        });
    }

    /// Marked unread (or not) here: LinkedIn's read flag follows.
    pub(crate) fn li_push_unread(&self, room_id: &str, unread: bool) {
        let Some((network, _, portal)) = self.inbox.portal(room_id) else { return };
        if network != NET {
            return;
        }
        let li = self.li_of(room_id);
        self.rt.spawn(async move {
            if let Err(e) = li.mark_read(&portal, !unread).await {
                log::info!("linkedin unread mark: {e}");
            }
        });
    }

    /// Deleted for everyone here, or a message request declined: deleted on LinkedIn (for the
    /// user only; LinkedIn has no deletion for the others).
    pub(crate) fn li_delete_chat(&self, room_id: &str, portal: String) {
        let li = self.li_of(room_id);
        self.rt.spawn(async move {
            if let Err(e) = li.delete_conversation(&portal).await {
                log::warn!("linkedin delete chat: {e}");
            }
        });
    }
}
