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

    /// A login of an account already here (`slot` holds the new login): the account takes the
    /// new session and keeps its sync state, the copy goes. None when no other slot has it.
    pub(crate) fn li_login_again(&self, slot: u32) -> Option<R<String>> {
        let copy = self.li.slot(slot)?;
        let me = copy.me()?;
        let existing = self.li.paired().into_iter().find(|a| crate::accounts::Account::slot(a) != slot && a.me().as_deref() == Some(me.as_str()))?;
        existing.adopt_session(&copy);
        copy.forget_here();
        self.li.drop_unpaired(slot);
        let li = existing.clone();
        let res = self.rt.block_on(async move { li.connect(None, None).await });
        self.inbox.emit("accounts", "", "", NET, None);
        Some(res.map(|_| me))
    }

    // ---- New chats, groups, members ----

    /// People for the new-chat screen: LinkedIn's messaging search, else (offline, limited)
    /// the people of the one-to-one chats here.
    pub(crate) fn li_search_users(&self, login_id: &str, q: &str) -> R<String> {
        let li = self.li.of(login_id);
        let q2 = q.to_string();
        let found = if q.trim().is_empty() { Ok(vec![]) } else { self.rt.block_on(async move { li.search(&q2).await }) };
        let out: Vec<Value> = match found {
            Ok(found) if !found.is_empty() => found
                .iter()
                .map(|f| json!({ "id": f.id, "name": f.name, "avatar_url": f.picture.clone().unwrap_or_default(),
                                 "identifiers": [format!("{NET}:{}", f.id)], "mxid": crate::inbox::Inbox::user_id(NET, &f.id) }))
                .collect(),
            other => {
                if let Err(e) = other {
                    log::info!("linkedin search: {e}");
                }
                self.li_known_people(login_id, q.trim())
            }
        };
        Ok(Value::Array(out).to_string())
    }

    /// The people of this account's one-to-one chats matching a text.
    fn li_known_people(&self, login_id: &str, q: &str) -> Vec<Value> {
        let login = self.li.of(login_id).me().unwrap_or_default();
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare(
            "SELECT m.user_id, m.displayname, m.avatar, r.room_id FROM room r JOIN member m ON m.room_id=r.room_id
             WHERE r.network=?1 AND r.is_dm=1 AND r.login_id=?2 AND m.user_id<>?3 AND (?4='' OR m.displayname LIKE '%'||?4||'%')
             ORDER BY r.last_ts DESC LIMIT 200",
        ) else { return vec![] };
        let rows = st.query_map(rusqlite::params![NET, login, crate::inbox::ME, q], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)));
        let mut seen = std::collections::HashSet::new();
        rows.map(|rows| {
            rows.flatten()
                // The private space's people are not suggested (whatever the session).
                .filter(|(_, _, _, room)| !self.inbox.private.has(room))
                .filter_map(|(user, name, avatar, room)| {
                    let id = li_person(&user)?;
                    seen.insert(id.clone()).then(|| json!({ "id": id, "name": name, "avatar_url": avatar, "identifiers": [format!("{NET}:{id}")], "mxid": user, "dm_room_mxid": room }))
                })
                .collect()
        })
        .unwrap_or_default()
    }

    /// Opens the one-to-one chat with someone ("linkedin:<profile ID>", their user ID, or the
    /// ID itself): LinkedIn's own if there is one, else a new one made by its first message.
    pub(crate) fn li_start_chat(&self, login_id: &str, identifier: &str) -> R<String> {
        let id = li_person(identifier).ok_or_else(|| EngineError::msg("Not available on this network yet."))?;
        let li = self.li.of(login_id);
        let login = li.me().unwrap_or_default();
        if let Ok(room) = self.inbox.db().query_row(
            "SELECT r.room_id FROM room r JOIN member m ON m.room_id=r.room_id WHERE r.network=?1 AND r.is_dm=1 AND r.login_id=?2 AND m.user_id=?3 LIMIT 1",
            rusqlite::params![NET, login, crate::inbox::Inbox::user_id(NET, &id)],
            |r| r.get::<_, String>(0),
        ) {
            return Ok(room);
        }
        Ok(self.rt.block_on(async move { li.open_dm(&id).await })?)
    }

    /// A new group: it shows at once, and its first message creates it on LinkedIn with its
    /// name and people. One person only is a one-to-one chat.
    pub(crate) fn li_create_group(&self, login_id: &str, name: &str, participants_json: &str) -> R<String> {
        let people: Vec<String> = serde_json::from_str::<Vec<String>>(participants_json).map_err(|e| EngineError::msg(e.to_string()))?;
        let mut ids: Vec<String> = people.iter().filter_map(|p| li_person(p)).collect();
        ids.sort();
        ids.dedup();
        if ids.len() == 1 {
            return self.li_start_chat(login_id, &ids[0]);
        }
        if ids.is_empty() {
            return Err(EngineError::msg("Not available on this network yet."));
        }
        // LinkedIn's limit for a group's name.
        let name: String = name.trim().chars().take(300).collect();
        self.li.of(login_id).draft_room(&ids, &name, false).ok_or_else(|| EngineError::msg("not logged in to LinkedIn"))
    }

    /// Renames a LinkedIn group; None for another network's chat.
    pub(crate) fn li_set_room_name(&self, room_id: &str, name: &str) -> Option<R<()>> {
        let (network, _, portal) = self.inbox.portal(room_id)?;
        if network != NET {
            return None;
        }
        let li = self.li_of(room_id);
        let n = name.trim().to_string();
        let res = self.rt.block_on(async move { li.rename(&portal, &n).await });
        Some(res.map_err(EngineError::from).map(|_| self.inbox.set_room_field(room_id, "name", name.trim())))
    }

    /// Adds someone to a LinkedIn group, removes them, or leaves it; None for another network's
    /// chat. In a group not on LinkedIn yet, only its list of people changes.
    pub(crate) fn li_set_membership(&self, room_id: &str, user_id: &str, membership: &str) -> Option<R<()>> {
        let (network, _, portal) = self.inbox.portal(room_id)?;
        if network != NET {
            return None;
        }
        let li = self.li_of(room_id);
        let own = user_id.is_empty() || user_id == crate::inbox::ME;
        let id = if own { li.me().unwrap_or_default() } else { li_person(user_id).unwrap_or_default() };
        if id.is_empty() {
            return Some(Err(EngineError::msg("Not available on this network yet.")));
        }
        let add = matches!(membership, "invite" | "join");
        if let Some(mut ids) = crate::linkedin::draft_ids(&portal) {
            if own {
                // Leaving a group that doesn't exist yet: it goes.
                self.inbox.forget_room(room_id);
                self.inbox.emit("room", room_id, "", NET, None);
                return Some(Ok(()));
            }
            ids.retain(|i| *i != id);
            if add {
                ids.push(id.clone());
            }
            let _ = self.inbox.db().execute("UPDATE room SET portal_id=? WHERE room_id=?", rusqlite::params![crate::linkedin::draft_portal(&ids), room_id]);
        } else {
            let (li2, p, one) = (li.clone(), portal.clone(), vec![id.clone()]);
            let res = self.rt.block_on(async move { if add { li2.add_people(&p, &one).await } else { li2.remove_people(&p, &one).await } });
            if let Err(e) = res {
                return Some(Err(e.into()));
            }
        }
        let user = if own { crate::inbox::ME.to_string() } else { crate::inbox::Inbox::user_id(NET, &id) };
        if add {
            let (n, pic): (String, String) =
                self.inbox.db().query_row("SELECT displayname, avatar FROM profile WHERE user_id=?", [&user], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or_default();
            self.inbox.set_member(room_id, &user, &n, &pic);
        }
        let _ = self.inbox.db().execute("UPDATE member SET membership=? WHERE room_id=? AND user_id=?", rusqlite::params![if add { "join" } else { "leave" }, room_id, user]);
        if own && !add {
            let _ = self.set_archived(room_id.to_string(), true);
        }
        self.inbox.emit("room", room_id, "", NET, None);
        Some(Ok(()))
    }

    /// Blocks the other person of a LinkedIn one-to-one chat; None for another network's chat.
    /// LinkedIn unblocks only in its own settings.
    pub(crate) fn li_set_blocked(&self, room_id: &str, block: bool) -> Option<R<()>> {
        let (network, _, _) = self.inbox.portal(room_id)?;
        if network != NET {
            return None;
        }
        if !block {
            return Some(Err(EngineError::msg("Unblock this person in LinkedIn's settings.")));
        }
        let (user, name): (String, String) = match self.inbox.db().query_row(
            "SELECT user_id, displayname FROM member WHERE room_id=? AND user_id<>? LIMIT 1",
            rusqlite::params![room_id, crate::inbox::ME],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ) {
            Ok(x) => x,
            Err(_) => return Some(Err(EngineError::msg("Not available on this network yet."))),
        };
        let Some(id) = li_person(&user) else { return Some(Err(EngineError::msg("Not available on this network yet."))) };
        let li = self.li_of(room_id);
        Some(self.rt.block_on(async move { li.block(&id, &name).await }).map_err(EngineError::from))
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
        let (inbox, room) = (self.inbox.clone(), room_id.to_string());
        self.rt.spawn(async move {
            match li.set_muted(&portal, muted).await {
                // What LinkedIn now says, so its next list brings nothing back (a mute with an
                // end here keeps it).
                Ok(()) => inbox.note_network_state(&room, &crate::inbox::NetChatState { muted_until: Some(if muted { -1 } else { 0 }), ..Default::default() }),
                Err(e) => log::info!("linkedin mute: {e}"),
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

/// A LinkedIn profile ID from what the app names a person with: "linkedin:<ID>", their user
/// ID here, or the ID itself (letters, digits, `-` and `_`).
fn li_person(identifier: &str) -> Option<String> {
    let s = identifier.trim();
    let id = if let Some(id) = s.strip_prefix("linkedin:") {
        id
    } else if s.starts_with('@') {
        match crate::names::split_user(s) {
            Some((net, id)) if net == NET => id,
            _ => return None,
        }
    } else {
        s
    };
    (!id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')).then(|| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::li_person;

    #[test]
    fn people_are_named_by_their_profile_id() {
        assert_eq!(li_person("linkedin:ACoAAada-_1").as_deref(), Some("ACoAAada-_1"));
        assert_eq!(li_person(&crate::inbox::Inbox::user_id("linkedin", "ACoAAada")).as_deref(), Some("ACoAAada"));
        assert_eq!(li_person(" ACoAAbob ").as_deref(), Some("ACoAAbob"));
        assert_eq!(li_person(&crate::inbox::Inbox::user_id("whatsapp", "33611@s.whatsapp.net")), None);
        assert_eq!(li_person("https://www.linkedin.com/in/ada"), None);
        assert_eq!(li_person(""), None);
    }
}
