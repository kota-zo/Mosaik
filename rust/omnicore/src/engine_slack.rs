//! Slack in the engine: its login steps (Slack's own page in the app's web view, or a code
//! sent by e-mail), and what the chat screen does in a Slack chat, handed to the chat's
//! account (slack.rs).

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::inbox::{Inbox, NetChatState, now_ms};
use crate::slack::content::KEY;
use crate::slack::{Answer, Login, NET, Outgoing, Sl, split};

type R<T> = Result<T, EngineError>;

fn not_here() -> EngineError {
    EngineError::msg("Not available on this network yet.")
}

impl Engine {
    pub(crate) fn sk_of(&self, room: &str) -> Sl {
        self.sk.of_room(&self.login_of(room))
    }

    /// The chat's account and portal, for a Slack chat.
    fn sk_chat(&self, room: &str) -> Option<(Sl, String)> {
        let (network, _, portal) = self.inbox.portal(room)?;
        (network == NET).then(|| (self.sk_of(room), portal))
    }

    // ---- Login ----

    pub(crate) fn sk_email_step(&self) -> Value {
        json!({ "type": "user_input", "step_id": "email", "instructions": "Slack sends you a code by e-mail.",
                "user_input": { "fields": [{ "type": "email", "id": "email", "name": "E-mail address" }] } })
    }

    /// The next step of a login, with what the user gave.
    pub(crate) fn sk_submit_login(&self, session: &str, slot: u32, input: &HashMap<String, String>) -> R<Value> {
        let sk = self.sk.slot(slot).ok_or_else(|| EngineError::msg("This login has ended: start it again."))?;
        let get = |k: &str| input.get(k).cloned().unwrap_or_default();
        let step = if let Some(email) = input.get("email") {
            let (sk, email) = (sk.clone(), email.trim().to_string());
            self.rt.block_on(async move { sk.email_start(&email).await }).map_err(EngineError::msg)?
        } else if let Some(answer) = input.get("slack.captcha") {
            let (sk, answer) = (sk.clone(), answer.clone());
            self.rt.block_on(async move { sk.email_captcha(&answer).await }).map_err(EngineError::msg)?
        } else if let Some(code) = input.get("code").or(input.get("two_factor")) {
            let (sk, code, second) = (sk.clone(), code.clone(), input.contains_key("two_factor"));
            self.rt.block_on(async move { if second { sk.email_two_factor(&code).await } else { sk.email_code(&code).await } }).map_err(EngineError::msg)?
        } else {
            let login = Login { cookie: get("d"), config: get("config"), page: get("page"), token: get("token") };
            let sk = sk.clone();
            self.rt.block_on(async move { sk.connect(Some(login)).await })?;
            None
        };
        if let Some(step) = step {
            return Ok(step);
        }
        self.sk_end_session(session);
        let id = self.finish_login(NET, slot)?;
        Ok(json!({ "type": "complete", "step_id": "done", "complete": { "user_login_id": id } }))
    }

    /// Whether a login's session is one an account here already has (a workspace in common).
    pub(crate) fn sk_already(&self, slot: u32) -> bool {
        self.sk_same(slot).is_some()
    }

    fn sk_same(&self, slot: u32) -> Option<Sl> {
        let selves = self.sk.slot(slot)?.selves();
        self.sk.paired().into_iter().find(|a| a.slot() != slot && a.selves().iter().any(|s| selves.contains(s)))
    }

    /// A login of an account already here (`slot` holds the new one): the account takes the new
    /// session and its workspaces, the copy goes.
    pub(crate) fn sk_login_again(&self, slot: u32) -> Option<R<String>> {
        let copy = self.sk.slot(slot)?;
        let existing = self.sk_same(slot)?;
        existing.adopt_session(&copy);
        copy.forget_here();
        self.sk.drop_unpaired(slot);
        let me = existing.me().unwrap_or_default();
        let res = self.rt.block_on(async move { existing.connect(None).await });
        self.inbox.emit("accounts", "", "", NET, None);
        Some(res.map(|_| me))
    }

    // ---- People, new chats ----

    /// People for the new-chat screen: the workspaces' directories, else those already
    /// written with.
    pub(crate) fn sk_search_users(&self, login_id: &str, q: &str) -> R<String> {
        let sk = self.sk.of(login_id);
        let q2 = q.trim().to_string();
        let found = if q2.is_empty() { vec![] } else { self.rt.block_on(async move { sk.search(&q2).await }) };
        let mut out: Vec<Value> = found
            .iter()
            .map(|(id, name, pic, place)| {
                let shown = if place.is_empty() { name.clone() } else { format!("{name} · {place}") };
                json!({ "id": id, "name": shown, "avatar_url": pic, "identifiers": [format!("{NET}:{id}")], "mxid": Inbox::user_id(NET, id) })
            })
            .collect();
        if out.is_empty() {
            out = self.sk_known_people(login_id, q.trim());
        }
        Ok(Value::Array(out).to_string())
    }

    fn sk_known_people(&self, login_id: &str, q: &str) -> Vec<Value> {
        let login = self.sk.of(login_id).me().unwrap_or_default();
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare(
            "SELECT m.user_id, r.name, m.avatar, r.room_id FROM room r JOIN member m ON m.room_id=r.room_id
             WHERE r.network=?1 AND r.is_dm=1 AND r.login_id=?2 AND m.user_id<>?3 AND (?4='' OR r.name LIKE '%'||?4||'%')
             ORDER BY r.last_ts DESC LIMIT 200",
        ) else { return vec![] };
        st.query_map(rusqlite::params![NET, login, crate::inbox::ME, q], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))
            .map(|rows| {
                rows.flatten()
                    .filter_map(|(user, name, avatar, room)| {
                        let id = sk_person(&user)?;
                        Some(json!({ "id": id, "name": name, "avatar_url": avatar, "identifiers": [format!("{NET}:{id}")], "mxid": user, "dm_room_mxid": room }))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(crate) fn sk_start_chat(&self, login_id: &str, identifier: &str) -> R<String> {
        let id = sk_person(identifier).ok_or_else(not_here)?;
        let sk = self.sk.of(login_id);
        Ok(self.rt.block_on(async move { sk.open_dm(&[id]).await })?)
    }

    /// A direct message with several people of one workspace (Slack gives it no name).
    pub(crate) fn sk_create_group(&self, login_id: &str, participants_json: &str) -> R<String> {
        let people: Vec<String> = serde_json::from_str::<Vec<String>>(participants_json).map_err(|e| EngineError::msg(e.to_string()))?;
        let mut ids: Vec<String> = people.iter().filter_map(|p| sk_person(p)).collect();
        ids.sort();
        ids.dedup();
        if ids.iter().filter_map(|i| split(i)).any(|(t, _)| Some(t) != ids.first().and_then(|i| split(i)).map(|x| x.0)) {
            return Err(EngineError::msg("These people aren't in the same Slack workspace."));
        }
        let sk = self.sk.of(login_id);
        Ok(self.rt.block_on(async move { sk.open_dm(&ids).await })?)
    }

    /// Renames a Slack channel; None for another network's chat.
    pub(crate) fn sk_set_room_name(&self, room_id: &str, name: &str) -> Option<R<()>> {
        let (sk, portal) = self.sk_chat(room_id)?;
        let n = name.trim().to_string();
        Some(self.rt.block_on(async move { sk.rename(&portal, &n).await }).map_err(EngineError::from))
    }

    /// Adds someone to a Slack channel, removes them, or leaves it; None for another network's
    /// chat.
    pub(crate) fn sk_set_membership(&self, room_id: &str, user_id: &str, membership: &str) -> Option<R<()>> {
        let (sk, portal) = self.sk_chat(room_id)?;
        let add = matches!(membership, "invite" | "join");
        if user_id.is_empty() || user_id == crate::inbox::ME {
            if add {
                return Some(Err(not_here()));
            }
            return Some(self.rt.block_on(async move { sk.leave(&portal).await }).map_err(EngineError::from));
        }
        let Some(id) = sk_person(user_id) else { return Some(Err(not_here())) };
        let id2 = id.clone();
        if let Err(e) = self.rt.block_on(async move { sk.set_member(&portal, &id2, add).await }) {
            return Some(Err(e.into()));
        }
        let user = Inbox::user_id(NET, &id);
        if add {
            let (n, pic): (String, String) =
                self.inbox.db().query_row("SELECT displayname, avatar FROM profile WHERE user_id=?", [&user], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or_default();
            self.inbox.set_member(room_id, &user, &n, &pic);
        }
        let _ = self.inbox.db().execute("UPDATE member SET membership=? WHERE room_id=? AND user_id=?", rusqlite::params![if add { "join" } else { "leave" }, room_id, user]);
        self.inbox.emit("room", room_id, "", NET, None);
        Some(Ok(()))
    }

    /// Changes a Slack channel's topic; None for another network's chat.
    pub(crate) fn sk_set_room_topic(&self, room_id: &str, topic: &str) -> Option<R<()>> {
        let (sk, portal) = self.sk_chat(room_id)?;
        let t = topic.to_string();
        Some(self.rt.block_on(async move { sk.set_topic(&portal, &t).await }).map_err(EngineError::from))
    }

    /// The account in a workspace, and its ID ("slack:<ID>" as the chats' `community_id` too).
    fn sk_workspace(&self, workspace: &str) -> R<(Sl, String)> {
        let id = workspace.trim().trim_start_matches("slack:").to_string();
        let sk = self.sk.paired().into_iter().find(|a| a.selves().iter().any(|s| split(s).is_some_and(|(t, _)| t == id)));
        Ok((sk.ok_or_else(|| EngineError::msg("not logged in to Slack"))?, id))
    }

    // ---- Messages ----

    /// What a message being sent answers, whom it names and whether the channel sees it too, as
    /// fields of its content (`send_file_reply`); Slack only.
    pub(crate) fn sk_answer(&self, room_id: &str, text: &str, reply_to: &str, mentions_json: &str, in_channel: bool) -> R<Value> {
        let list: Vec<Value> = if mentions_json.trim().is_empty() { vec![] } else { serde_json::from_str(mentions_json).map_err(|e| EngineError::msg(e.to_string()))? };
        if reply_to.is_empty() && list.is_empty() {
            return Ok(Value::Null);
        }
        let (sk, portal) = self.sk_chat(room_id).ok_or_else(not_here)?;
        if in_channel && sk.room_caps(&portal)["reply_in_channel"].as_bool() == Some(false) {
            return Err(not_here());
        }
        self.text_reply(NET, room_id, reply_to)?;
        let mut c = json!({});
        if !reply_to.is_empty() {
            c["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": reply_to } });
            if in_channel {
                c[KEY] = json!({ "in_channel": true });
            }
        }
        let named = sk_named(text, &list);
        if named.is_object() {
            c["com.omnichat.mentions"] = named;
        }
        Ok(c)
    }

    /// The message a message being sent answers, as Slack's time, and whether the channel sees
    /// the answer too.
    fn sk_answers(&self, event: &str) -> (Option<String>, bool) {
        let content: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [event], |r| r.get(0)).unwrap_or_default();
        let c: Value = serde_json::from_str(&content).unwrap_or_default();
        let to = c.pointer("/m.relates_to/m.in_reply_to/event_id").and_then(Value::as_str).and_then(|e| self.inbox.remote_of(e)).map(|r| r.1);
        (to, c[KEY]["in_channel"].as_bool() == Some(true))
    }

    /// The people a message's text names: its "com.omnichat.mentions" (name → person).
    fn sk_mentions(&self, event: &str) -> Vec<(String, String)> {
        let content: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [event], |r| r.get(0)).unwrap_or_default();
        let c: Value = serde_json::from_str(&content).unwrap_or_default();
        c["com.omnichat.mentions"].as_object().into_iter().flatten().filter_map(|(n, u)| Some((n.clone(), sk_person(u.as_str()?)?))).collect()
    }

    /// Sends a text already shown as pending. Never tried again by itself: Slack may have it.
    pub(crate) fn sk_dispatch_text(&self, room: &str, event: &str, portal: String, text: String, reply: Option<(String, String, String)>) {
        let sk = self.sk_of(room);
        let mentions = self.sk_mentions(event);
        let in_channel = self.sk_answers(event).1;
        let (inbox, ev, room) = (self.inbox.clone(), event.to_string(), room.to_string());
        self.rt.spawn(async move {
            match sk.send_text(&room, &portal, &ev, &text, &mentions, Answer { to: reply.as_ref().map(|r| r.1.as_str()), in_channel }).await {
                Ok(id) => inbox.sent(&ev, Some(&id), None),
                Err(e) => {
                    log::warn!("slack send failed: {e}");
                    inbox.sent(&ev, None, Some(&e.to_string()));
                }
            }
        });
    }

    /// Text with "@Name" mentions of the chat's members: the names stay in the text here.
    pub(crate) fn sk_send_text_mentions(&self, room_id: String, text: String, reply_to: String, list: &[Value]) -> R<String> {
        let map = sk_named(&text, list);
        self.send_text_with(room_id, text, reply_to, vec![], map)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sk_send_media(&self, room: &str, event: &str, portal: String, data: Vec<u8>, name: String, mime: String, voice: bool, caption: String) {
        let sk = self.sk_of(room);
        let mentions = self.sk_mentions(event);
        let (to, in_channel) = self.sk_answers(event);
        let (inbox, ev, room) = (self.inbox.clone(), event.to_string(), room.to_string());
        self.rt.spawn(async move {
            let file = Outgoing { data, name: &name, mime: &mime, voice, caption: &caption, mentions: &mentions };
            match sk.send_file(&room, &portal, &ev, file, Answer { to: to.as_deref(), in_channel }).await {
                Ok(id) => inbox.sent(&ev, Some(&id), None),
                Err(e) => {
                    log::warn!("slack file failed: {e}");
                    inbox.sent(&ev, None, Some(&e.to_string()));
                }
            }
        });
    }

    /// Adds or takes back one emoji (Slack allows several per person).
    pub(crate) fn sk_react(&self, room_id: &str, event: &str, portal: String, remote: String, key: String) {
        let had: bool = self
            .inbox
            .db()
            .query_row("SELECT EXISTS (SELECT 1 FROM reaction WHERE target=? AND sender=? AND key=?)", rusqlite::params![event, crate::inbox::ME, key], |r| r.get(0))
            .unwrap_or(false);
        self.inbox.react_emoji(NET, room_id, &remote, "", true, &key, !had, now_ms());
        let sk = self.sk_of(room_id);
        let (inbox, room) = (self.inbox.clone(), room_id.to_string());
        self.rt.spawn(async move {
            if let Err(e) = sk.react(&portal, &remote, &key, !had).await {
                log::warn!("slack reaction failed: {e}");
                // Refused: the reaction goes back to how it was.
                inbox.react_emoji(NET, &room, &remote, "", true, &key, had, now_ms());
            }
        });
    }

    pub(crate) fn sk_edit(&self, room_id: &str, event: &str, portal: String, remote: String, text: String) -> R<()> {
        let sk = self.sk_of(room_id);
        let mentions = self.sk_mentions(event);
        Ok(self.rt.block_on(async move { sk.edit(&portal, &remote, &text, &mentions).await })?)
    }

    pub(crate) fn sk_mark_read(&self, room_id: &str, portal: String) {
        let sk = self.sk_of(room_id);
        let last: String = self
            .inbox
            .db()
            .query_row("SELECT COALESCE(MAX(remote_id), '') FROM rs_message WHERE room_id=? AND remote_id GLOB '[0-9]*.[0-9]*'", [room_id], |r| r.get(0))
            .unwrap_or_default();
        self.rt.spawn(async move {
            if let Err(e) = sk.mark_read(&portal, &last).await {
                log::info!("slack read: {e}");
            }
        });
    }

    /// Muted, pinned or marked unread here: on Slack too (it has no archive for a person).
    pub(crate) fn sk_push_state(&self, room: &str, s: NetChatState) {
        let Some((sk, portal)) = self.sk_chat(room) else { return };
        let (inbox, room) = (self.inbox.clone(), room.to_string());
        self.rt.spawn(async move {
            if let Some(until) = s.muted_until {
                let muted = until < 0 || until > now_ms();
                match sk.set_muted(&portal, muted).await {
                    Ok(()) => inbox.note_network_state(&room, &NetChatState { muted_until: Some(if muted { -1 } else { 0 }), ..Default::default() }),
                    Err(e) => log::info!("slack mute: {e}"),
                }
            }
            if let Some(on) = s.pinned {
                match sk.set_starred(&portal, on).await {
                    Ok(()) => inbox.note_network_state(&room, &NetChatState { pinned: Some(on), ..Default::default() }),
                    Err(e) => log::info!("slack star: {e}"),
                }
            }
            if s.unread_mark == Some(true)
                && let Err(e) = sk.mark_unread(&room, &portal).await
            {
                log::info!("slack unread mark: {e}");
            }
        });
    }

    /// A direct message deleted here is closed there (Slack keeps its messages).
    pub(crate) fn sk_close(&self, room_id: &str) {
        let Some((sk, portal)) = self.sk_chat(room_id) else { return };
        self.rt.spawn(async move {
            if let Err(e) = sk.close(&portal).await {
                log::info!("slack close: {e}");
            }
        });
    }
}

#[uniffi::export]
impl Engine {
    /// Answers a message in its Slack thread, the answer also shown in the channel itself
    /// ("Also send to channel"), where the chat's caps say `reply_in_channel`.
    /// `mentions_json`: the members named "@Name" in the text, `[{user_id, name}]` ("" for none).
    pub fn slack_reply_in_channel(&self, room_id: String, text: String, reply_to: String, mentions_json: String) -> R<String> {
        if reply_to.is_empty() {
            return Err(EngineError::msg("message not found"));
        }
        let extra = self.sk_answer(&room_id, &text, &reply_to, &mentions_json, true)?;
        let (_, _, portal) = self.portal(&room_id)?;
        let mut content = json!({ "msgtype": "m.text", "body": text });
        crate::engine::merge_caps(&mut content, extra);
        let reply = self.text_reply(NET, &room_id, &reply_to)?;
        let event = self.pending(NET, &room_id, content)?;
        self.sk_dispatch_text(&room_id, &event, portal, text, reply);
        Ok(event)
    }

    /// The public channels of a Slack workspace (`workspace`: its ID, or a chat's
    /// `community_id`) whose name holds `query`, 200 at most: `[{id, name, topic, members,
    /// joined, room}]` (`room`: the channel's chat once joined).
    pub fn slack_channels(&self, workspace: String, query: String) -> R<String> {
        let (sk, team) = self.sk_workspace(&workspace)?;
        Ok(Value::Array(self.rt.block_on(async move { sk.channels(&team, &query).await })?).to_string())
    }

    /// Joins a public channel of a Slack workspace (`channel`: its ID, from `slack_channels`);
    /// returns its chat.
    pub fn slack_join_channel(&self, workspace: String, channel: String) -> R<String> {
        let (sk, team) = self.sk_workspace(&workspace)?;
        Ok(self.rt.block_on(async move { sk.join(&team, channel.trim()).await })?)
    }

    /// Makes a channel in a Slack workspace, public or private, the user alone in it; returns its
    /// chat. Slack writes the name its own way (lower case, no spaces).
    pub fn slack_create_channel(&self, workspace: String, name: String, private: bool) -> R<String> {
        if name.trim().trim_start_matches('#').is_empty() {
            return Err(EngineError::msg("A channel needs a name."));
        }
        let (sk, team) = self.sk_workspace(&workspace)?;
        Ok(self.rt.block_on(async move { sk.create_channel(&team, &name, private).await })?)
    }
}

/// The people named "@Name" in a text, as its "com.omnichat.mentions"; Null for none.
fn sk_named(text: &str, list: &[Value]) -> Value {
    let map: serde_json::Map<String, Value> = list
        .iter()
        .filter_map(|m| Some((m["name"].as_str()?, m["user_id"].as_str()?)))
        .filter(|(name, uid)| !name.is_empty() && text.contains(&format!("@{name}")) && sk_person(uid).is_some())
        .map(|(name, uid)| (name.to_string(), json!(uid)))
        .collect();
    if map.is_empty() { Value::Null } else { Value::Object(map) }
}

/// "<workspace>-<user>" from what the app names a person with: "slack:<ID>", their user ID
/// here, or the ID itself.
fn sk_person(identifier: &str) -> Option<String> {
    let s = identifier.trim();
    let id = if let Some(id) = s.strip_prefix("slack:") {
        id
    } else if s.starts_with('@') {
        crate::names::split_user(s).filter(|(net, _)| *net == NET)?.1
    } else {
        s
    };
    split(id).filter(|(_, u)| u.starts_with('U') || u.starts_with('W')).map(|_| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_named_by_workspace_and_user() {
        assert_eq!(sk_person("slack:T1-U1").as_deref(), Some("T1-U1"));
        assert_eq!(sk_person(&Inbox::user_id(NET, "T1-W1")).as_deref(), Some("T1-W1"));
        assert_eq!(sk_person("T1-U1").as_deref(), Some("T1-U1"));
        assert_eq!(sk_person("T1-B1"), None, "a bot can't be written to");
        assert_eq!(sk_person("U1"), None);
        assert_eq!(sk_person("@linkedin_T1-U1:omni.local"), None);
    }
}
