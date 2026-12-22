// Telegram's part of what the app asks beyond messages: groups (create, rename, picture,
// description, invite link, add and remove people), forum topics, blocking, deleting a chat,
// the timer of disappearing messages, polls and view once media. engine_wa.rs and the other
// shared files call in here with one line each (`tg_*`), so Telegram's code stays in one place.

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::inbox::Inbox;
use crate::tg::groups;

type R<T> = Result<T, EngineError>;

fn msg(e: impl std::fmt::Display) -> EngineError {
    EngineError::msg(e.to_string())
}

/// Only look up a member of this room, never an arbitrary Telegram ID.
fn photo_member(db: &rusqlite::Connection, room: &str, user: &str) -> Option<String> {
    let id = groups::user_remote(user)?;
    let joined: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM member WHERE room_id=? AND user_id=? AND membership='join')",
        [room, user], |r| r.get(0),
    ).ok()?;
    joined.then_some(id)
}

impl Engine {
    /// The Telegram chat of a room, or None for another network's.
    pub(crate) fn tg_portal(&self, room: &str) -> Option<String> {
        self.inbox.portal(room).filter(|p| p.0 == crate::tg::NET).map(|p| p.2)
    }

    /// Runs one of the Telegram account's calls for this room and waits for it.
    fn tg_call<T, F, Fut>(&self, room: &str, f: F) -> R<T>
    where
        F: FnOnce(crate::tg::Tg, String) -> Fut,
        Fut: std::future::Future<Output = R<T>>,
    {
        let portal = self.tg_portal(room).ok_or_else(|| msg("not a Telegram chat"))?;
        let tg = self.tg_of(room);
        self.rt.block_on(f(tg, portal))
    }

    /// A viewer requests the large version explicitly. Keep the thumbnail on failure.
    pub(crate) fn tg_profile_photo(&self, room_id: &str, user_id: &str) -> R<String> {
        let member = if user_id.is_empty() {
            None
        } else {
            let Some(id) = photo_member(&self.inbox.db(), room_id, user_id) else { return Ok(String::new()) };
            Some(id)
        };
        let photo = self.tg_call(room_id, |tg, portal| async move {
            let load = tg.large_picture(member.as_deref().unwrap_or(&portal));
            let uri = tokio::time::timeout(std::time::Duration::from_secs(10), load).await;
            Ok(uri.ok().and_then(Result::ok).unwrap_or_default())
        })?;
        self.private_guard(room_id)?;
        Ok(photo)
    }

    /// "Mark as unread" (or read) here goes to Telegram too, so its apps show the same.
    /// A chat's state set here, sent to the networks whose own module takes it (Telegram,
    /// Instagram, Messenger, Google Messages…; WhatsApp, Signal and LinkedIn above have their own way).
    pub(crate) fn push_chat_state(&self, room: &str, s: crate::inbox::NetChatState) {
        let Some((network, ..)) = self.inbox.portal(room) else { return };
        match network.as_str() {
            crate::tg::NET => self.tg_push_state(room, s),
            crate::ig::NET => self.ig_push_state(room, s),
            crate::gm::NET => self.gm_push_state(room, s),
            crate::linkedin::NET => {
                let Some((_, _, portal)) = self.inbox.portal(room) else { return };
                let li = self.li_of(room);
                self.rt.spawn(async move {
                    if let Some(on) = s.pinned
                        && let Err(e) = li.set_category(&portal, "STARRED", on).await {
                            log::info!("linkedin star: {e}");
                        }
                    if let Some(on) = s.archived
                        && let Err(e) = li.set_category(&portal, "ARCHIVE", on).await {
                            log::info!("linkedin archive: {e}");
                        }
                });
            }
            crate::slack::NET => self.sk_push_state(room, s),
            crate::dc::NET => {
                let Some((_, _, portal)) = self.inbox.portal(room) else { return };
                let dc = self.dc_of(room);
                self.rt.spawn(async move {
                    if let Some(until) = s.muted_until
                        && let Err(e) = dc.push_mute(&portal, until).await {
                            log::info!("discord mute: {e}");
                        }
                    if s.unread_mark == Some(true)
                        && let Err(e) = dc.push_unread(&portal).await {
                            log::info!("discord unread mark: {e}");
                        }
                });
            }
            crate::tt::NET => {
                let Some((_, _, portal)) = self.inbox.portal(room) else { return };
                let tt = self.tt_of(room);
                self.rt.spawn(async move {
                    if let Err(e) = tt.push_state(&portal, s).await {
                        log::info!("tiktok chat state: {e}");
                    }
                });
            }
            crate::messenger::NET => {
                let Some((_, login, portal)) = self.inbox.portal(room) else { return };
                let m = self.msgr.of(&login);
                self.rt.spawn(async move { m.push_state(&portal, s).await });
            }
            _ => {}
        }
    }

    /// Muted, pinned or marked unread here: in Instagram too (ig/chat_state.rs; Instagram has
    /// no archive).
    pub(crate) fn ig_push_state(&self, room: &str, s: crate::inbox::NetChatState) {
        let Some((_, login, portal)) = self.inbox.portal(room) else { return };
        let ig = self.ig.of(&login);
        self.rt.spawn(async move {
            if let Some(until) = s.muted_until
                && let Err(e) = ig.push_mute(&portal, until).await {
                    log::info!("instagram mute: {e}");
                }
            if let Some(on) = s.pinned
                && let Err(e) = ig.push_pin(&portal, on).await {
                    log::info!("instagram pin: {e}");
                }
            if let Some(on) = s.unread_mark
                && let Err(e) = ig.push_unread_mark(&portal, on).await {
                    log::info!("instagram unread mark: {e}");
                }
        });
    }

    /// Muted, pinned or archived here: in Telegram too (tg/chat_state.rs).
    pub(crate) fn tg_push_state(&self, room: &str, s: crate::inbox::NetChatState) {
        let Some(portal) = self.tg_portal(room) else { return };
        let tg = self.tg_of(room);
        self.rt.spawn(async move {
            if let Some(until) = s.muted_until {
                tg.push_mute(&portal, until).await;
            }
            if let Some(on) = s.pinned {
                tg.push_pin(&portal, on).await;
            }
            if let Some(on) = s.archived {
                tg.push_archive(&portal, on).await;
            }
        });
    }

    pub(crate) fn tg_push_unread_mark(&self, room: &str, unread: bool) {
        let Some(portal) = self.tg_portal(room) else { return };
        let tg = self.tg_of(room);
        self.rt.spawn(async move { tg.set_unread_mark(&portal, unread).await });
    }

    /// A Telegram chat's page: what the app may offer there (a forum also takes new topics), a
    /// forum's topics, and a topic's forum.
    pub(crate) fn tg_room_info(&self, room: &str, portal: &str, is_dm: bool, o: &mut Value) {
        let forum = self.inbox.setting(&format!("tg.forum.{room}")).as_deref() == Some("1");
        let mut caps = groups::caps(portal, is_dm);
        caps["new_topic"] = json!(forum);
        caps["blocked"] = json!(is_dm && self.inbox.setting(&format!("tg.blocked.{room}")).as_deref() == Some("1"));
        crate::engine::merge_caps(&mut o["caps"], caps);
        // The chat's timer of disappearing messages, as Telegram last said.
        o["disappear_ms"] = json!(self.inbox.setting(&format!("disappear:{room}")).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0));
        let db = self.inbox.db();
        if forum {
            let topics: Vec<Value> = db
                .prepare("SELECT room_id, name, avatar, last_ts FROM room WHERE network=?1 AND parent=?2 AND room_id<>?2 ORDER BY last_ts DESC LIMIT 200")
                .and_then(|mut q| {
                    q.query_map(rusqlite::params![crate::tg::NET, room], |r| {
                        Ok(json!({ "id": r.get::<_, String>(0)?, "network": crate::tg::NET, "name": r.get::<_, String>(1)?,
                                   "avatar": r.get::<_, String>(2)?, "is_dm": false, "last_ts": r.get::<_, i64>(3)? }))
                    })
                    .map(|rows| rows.flatten().collect())
                })
                .unwrap_or_default();
            o["children"] = json!(topics);
        } else if crate::tg::split_portal(portal).1.is_some()
            && let Ok((id, name)) = db.query_row(
                "SELECT g.room_id, g.name FROM room t JOIN room g ON g.room_id = t.parent WHERE t.room_id=?",
                [room],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            ) {
                o["community"] = json!(name);
                o["community_id"] = json!(id);
            }
    }

    /// A chat just opened: its details from Telegram (once a run).
    pub(crate) fn tg_opened(&self, room: &str) {
        let Some(portal) = self.tg_portal(room) else { return };
        let (tg, room) = (self.tg_of(room), room.to_string());
        self.rt.spawn(async move { tg.opened(&room, &portal).await });
    }

    pub(crate) fn tg_create_group(&self, login_id: &str, name: &str, participants_json: &str) -> R<String> {
        let users: Vec<String> = serde_json::from_str(participants_json).map_err(msg)?;
        if users.is_empty() {
            return Err(msg("Add at least one person."));
        }
        let tg = self.tg.of(login_id);
        let name = name.trim().to_string();
        self.rt.block_on(async move { tg.create_group(&name, &users).await })
    }

    pub(crate) fn tg_set_room_name(&self, room: &str, name: &str) -> R<()> {
        let n = name.trim().to_string();
        self.tg_call(room, |tg, p| async move { tg.set_title(&p, &n).await })?;
        self.inbox.set_room_field(room, "name", name.trim());
        Ok(())
    }

    pub(crate) fn tg_set_room_topic(&self, room: &str, topic: &str) -> R<()> {
        let t = topic.to_string();
        self.tg_call(room, |tg, p| async move { tg.set_about(&p, &t).await })?;
        self.inbox.set_room_field(room, "topic", topic);
        Ok(())
    }

    pub(crate) fn tg_set_room_avatar(&self, room: &str, path: &str) -> R<()> {
        let p2 = path.to_string();
        self.tg_call(room, |tg, p| async move { tg.set_photo(&p, &p2).await })?;
        if let Ok(data) = std::fs::read(path)
            && let Ok((uri, _)) = self.inbox.save_media("", &data, "image/jpeg", "avatar.jpg") {
                self.inbox.set_room_field(room, "avatar", &uri);
            }
        Ok(())
    }

    /// Adds ("invite", "join") or removes ("leave", "ban") someone; the user's own leaving is
    /// handled with the other networks'.
    pub(crate) fn tg_set_membership(&self, room: &str, user_id: &str, membership: &str) -> R<()> {
        let add = matches!(membership, "invite" | "join");
        let u = user_id.to_string();
        if add {
            self.tg_call(room, |tg, p| async move { tg.add_member(&p, &u).await })?;
        } else {
            self.tg_call(room, |tg, p| async move { tg.remove_member(&p, &u).await })?;
        }
        let state = if add { "join" } else { "leave" };
        let uid = groups::user_remote(user_id).map(|id| Inbox::user_id(crate::tg::NET, &id)).unwrap_or_else(|| user_id.to_string());
        let _ = self.inbox.db().execute(
            "INSERT INTO member (room_id, user_id, membership) VALUES (?1, ?2, ?3) ON CONFLICT (room_id, user_id) DO UPDATE SET membership=?3",
            rusqlite::params![room, uid, state],
        );
        self.inbox.emit("room", room, "", "", None);
        Ok(())
    }

    pub(crate) fn tg_set_blocked(&self, room: &str, block: bool) -> R<()> {
        self.tg_call(room, |tg, p| async move { tg.set_blocked(&p, block).await })?;
        self.inbox.set_setting(&format!("tg.blocked.{room}"), if block { "1" } else { "0" });
        self.inbox.emit("room", room, "", "", None);
        Ok(())
    }

    pub(crate) fn tg_set_disappearing(&self, room: &str, ms: i64) -> R<()> {
        let secs = (ms / 1000).clamp(0, i32::MAX as i64) as i32;
        self.tg_call(room, |tg, p| async move { tg.set_ttl(&p, secs).await })?;
        self.inbox.set_setting(&format!("disappear:{room}"), &(secs as i64 * 1000).to_string());
        self.inbox.emit("room", room, "", "", None);
        Ok(())
    }

    /// Deletes the chat on Telegram too (for everyone: the other person's copy as well, where
    /// Telegram allows it). A forum topic's chat stays on Telegram (only the group's admins
    /// delete topics).
    pub(crate) fn tg_delete_chat(&self, room: &str, for_everyone: bool) {
        let Some(portal) = self.tg_portal(room) else { return };
        if !for_everyone || crate::tg::split_portal(&portal).1.is_some() {
            return;
        }
        let tg = self.tg_of(room);
        self.rt.spawn(async move {
            if let Err(e) = tg.delete_history(&portal, true).await {
                log::warn!("telegram delete chat: {e}");
            }
        });
    }

    pub(crate) fn tg_send_poll(&self, room: &str, poll: &crate::polls::NewPoll) -> R<String> {
        let p = poll.clone();
        let id = self.tg_call(room, |tg, portal| async move { tg.send_poll(&portal, &p).await })?;
        // Stored by the send (read back from Telegram).
        self.inbox.event_of(room, &id).ok_or_else(|| msg("poll sent, but not shown yet"))
    }

    /// A vote in a Telegram poll: the app's answer IDs ("0", "1"…) as Telegram's options. A
    /// changed vote is taken back first, as Telegram's apps do; a quiz's answer is final.
    pub(crate) fn tg_vote_poll(&self, room: &str, poll_event_id: &str, answers: &[String]) -> R<()> {
        let c = self.tg_event_content(poll_event_id)?;
        let p = &c[crate::polls::TG];
        let options: Vec<String> = p["options"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        if p["closed"] == true {
            return Err(msg("This poll is closed."));
        }
        let before: Vec<String> = p["mine"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        if p["quiz"] == true && !before.is_empty() {
            return Err(msg("A quiz's answer can't be changed."));
        }
        let chosen: Vec<Vec<u8>> = answers
            .iter()
            .filter_map(|a| a.parse::<usize>().ok())
            .filter_map(|i| options.get(i))
            .filter_map(|h| unhex(h))
            .collect();
        if chosen.len() != answers.len() {
            return Err(msg("unknown answer"));
        }
        let (msg_room, remote, _) = self.inbox.remote_of(poll_event_id).ok_or_else(|| msg("unknown poll"))?;
        let id: i32 = remote.parse().map_err(msg)?;
        let retract_first = !before.is_empty() && !chosen.is_empty() && before != answers;
        self.tg_call(room, |tg, p| async move {
            if retract_first {
                tg.vote(&p, id, vec![]).await?;
            }
            tg.vote(&p, id, chosen).await
        })?;
        // The tally Telegram answered with is in the poll already; the user's own choice too.
        let mine = answers.to_vec();
        self.inbox.update_content(&msg_room, &remote, |c| {
            c[crate::polls::TG]["mine"] = json!(mine);
            true
        });
        Ok(())
    }

    /// A Telegram poll's results asked again (when it is shown).
    pub(crate) fn tg_refresh_poll(&self, room: &str, poll_event_id: &str) -> R<()> {
        let (_, remote, _) = self.inbox.remote_of(poll_event_id).ok_or_else(|| msg("unknown poll"))?;
        let id: i32 = remote.parse().map_err(msg)?;
        let Some(portal) = self.tg_portal(room) else { return Ok(()) };
        let tg = self.tg_of(room);
        self.rt.spawn(async move {
            if let Err(e) = tg.poll_results(&portal, id).await {
                log::info!("telegram poll results: {e}");
            }
        });
        Ok(())
    }

    /// Closes a poll the user made.
    pub(crate) fn tg_close_poll(&self, room: &str, poll_event_id: &str) -> R<()> {
        let c = self.tg_event_content(poll_event_id)?;
        let (_, remote, _) = self.inbox.remote_of(poll_event_id).ok_or_else(|| msg("unknown poll"))?;
        let id: i32 = remote.parse().map_err(msg)?;
        self.tg_call(room, |tg, p| async move { tg.close_poll(&p, id, &c).await })
    }

    /// Who chose an answer of a public Telegram poll.
    pub(crate) fn tg_poll_voters(&self, room: &str, poll_event_id: &str, answer: &str) -> R<Vec<String>> {
        let c = self.tg_event_content(poll_event_id)?;
        if c[crate::polls::TG]["public"] != true {
            return Ok(vec![]);
        }
        let option = answer
            .parse::<usize>()
            .ok()
            .and_then(|i| c[crate::polls::TG]["options"].get(i).and_then(Value::as_str).and_then(unhex))
            .ok_or_else(|| msg("unknown answer"))?;
        let (_, remote, _) = self.inbox.remote_of(poll_event_id).ok_or_else(|| msg("unknown poll"))?;
        let id: i32 = remote.parse().map_err(msg)?;
        self.tg_call(room, |tg, p| async move { tg.poll_voters(&p, id, option).await })
    }

    /// A view once media opened for the first time: Telegram is told (it then expires there).
    pub(crate) fn tg_view_once_opened(&self, room: &str, remote: &str) {
        let (Some(portal), Ok(id)) = (self.tg_portal(room), remote.parse::<i32>()) else { return };
        let tg = self.tg_of(room);
        self.rt.spawn(async move {
            if let Err(e) = tg.read_contents(&portal, id).await {
                log::debug!("telegram view once opened: {e}");
            }
        });
    }

    /// Typing in a Telegram chat (or its topic).
    pub(crate) fn tg_typing(&self, room: &str, typing: bool) {
        let Some(portal) = self.tg_portal(room) else { return };
        let tg = self.tg_of(room);
        self.rt.spawn(async move { tg.typing(&portal, typing).await });
    }

    fn tg_event_content(&self, event: &str) -> R<Value> {
        let c: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [event], |r| r.get(0)).map_err(|_| msg("unknown message"))?;
        serde_json::from_str(&c).map_err(msg)
    }
}

/// A Telegram forum as the chat list shows it: a community holding its General chat (the
/// group's own) and its topics.
pub(crate) struct Forum {
    room: String,
    name: String,
    avatar: String,
}

impl Forum {
    pub(crate) fn place(&self, o: &mut Value) {
        o["community"] = json!(self.name);
        o["community_id"] = json!(format!("telegram:{}", self.room));
        o["community_avatar"] = json!(self.avatar);
        // The group's own chat is the forum's General topic.
        if o["id"] == self.room.as_str() {
            o["community_role"] = json!("general");
        }
    }
}

/// The Telegram forums known here (by room), for the chat list (`network`: the list's, "" for all).
pub(crate) fn forums(db: &rusqlite::Connection, network: &str) -> std::collections::HashMap<String, Forum> {
    let mut out = std::collections::HashMap::new();
    if !network.is_empty() && network != crate::tg::NET {
        return out;
    }
    let Ok(mut st) = db.prepare(
        "SELECT r.room_id, r.name, r.avatar FROM room r JOIN setting s ON s.key = 'tg.forum.' || r.room_id AND s.value = '1' WHERE r.network = ?",
    ) else {
        return out;
    };
    let rows = st.query_map([crate::tg::NET], |r| Ok(Forum { room: r.get(0)?, name: r.get(1)?, avatar: r.get(2)? }));
    if let Ok(rows) = rows {
        for f in rows.flatten() {
            out.insert(f.room.clone(), f);
        }
    }
    out
}

/// The forum a Telegram chat is in: the forum's own (its General topic) or a topic's
/// (`parent`: the forum's room).
pub(crate) fn forum_of<'a>(forums: &'a std::collections::HashMap<String, Forum>, room: &str, parent: &str) -> Option<&'a Forum> {
    forums.get(room).or_else(|| (!parent.is_empty()).then(|| forums.get(parent)).flatten())
}

pub(crate) fn unhex(s: &str) -> Option<Vec<u8>> {
    (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok())).collect()
}

#[uniffi::export]
impl Engine {
    /// Starts a topic in a Telegram forum; returns the topic's chat.
    pub fn create_topic(&self, room_id: String, title: String) -> R<String> {
        let title = title.trim().to_string();
        if title.is_empty() {
            return Err(msg("A topic needs a name."));
        }
        self.tg_call(&room_id, |tg, p| async move { tg.create_topic(&p, &title).await })
    }

    /// A link that lets people join the group (Telegram: a new one each time).
    pub fn invite_link(&self, room_id: String) -> R<String> {
        self.tg_call(&room_id, |tg, p| async move { tg.invite_link(&p).await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photo_member_requires_a_joined_telegram_user_in_this_room() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE member (room_id TEXT, user_id TEXT, membership TEXT);
             INSERT INTO member VALUES ('!a', '@telegram_42:omni.local', 'join'),
                                       ('!a', '@telegram_43:omni.local', 'leave'),
                                       ('!a', '@whatsapp_44:omni.local', 'join');",
        ).unwrap();
        assert_eq!(photo_member(&db, "!a", "@telegram_42:omni.local").as_deref(), Some("42"));
        assert_eq!(photo_member(&db, "!b", "@telegram_42:omni.local"), None);
        assert_eq!(photo_member(&db, "!a", "@telegram_43:omni.local"), None);
        assert_eq!(photo_member(&db, "!a", "@whatsapp_44:omni.local"), None);
    }

    #[test]
    fn forum_topics_listed_under_their_forum() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE room (room_id TEXT, network TEXT, name TEXT, avatar TEXT);
             CREATE TABLE setting (key TEXT, value TEXT);
             INSERT INTO room VALUES ('!g', 'telegram', 'Forum', 'mxc://a'), ('!t', 'telegram', 'Topic', ''), ('!o', 'telegram', 'Other', '');
             INSERT INTO setting VALUES ('tg.forum.!g', '1');",
        )
        .unwrap();
        assert!(forums(&db, "whatsapp").is_empty());
        let forums = forums(&db, "");
        let mut topic = json!({ "id": "!t" });
        forum_of(&forums, "!t", "!g").unwrap().place(&mut topic);
        assert_eq!(topic["community_id"], "telegram:!g");
        assert_eq!(topic["community"], "Forum");
        let mut general = json!({ "id": "!g" });
        forum_of(&forums, "!g", "").unwrap().place(&mut general);
        assert_eq!(general["community_role"], "general");
        assert!(forum_of(&forums, "!o", "").is_none());
    }

    #[test]
    fn option_bytes_from_hex() {
        assert_eq!(unhex("00ff10"), Some(vec![0, 255, 16]));
        assert_eq!(unhex("0g"), None);
        assert_eq!(unhex(""), Some(vec![]));
    }

    #[test]
    fn me_is_kept_apart() {
        // The user's own ID never maps to a Telegram person.
        assert_eq!(crate::tg::groups::user_remote(crate::inbox::ME), None);
    }
}
