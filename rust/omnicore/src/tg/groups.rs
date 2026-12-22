//! Telegram chats managed from the app: groups (create, rename, picture, description, invite
//! link, add and remove people), forum topics, blocking, deleting a chat, the timer of
//! disappearing messages, polls and view-once media. Raw MTProto calls (grammers' TL types)
//! where grammers has no helper.

use grammers_client::message::InputMessage;
use grammers_client::session::types::{PeerId, PeerInfo, PeerKind, PeerRef};
use grammers_client::tl;
use serde_json::json;

use super::{NET, R, Tg, chats_of, err, random_id, sent_id, split_portal};
use crate::inbox::{Inbox, ME};

/// What kind of Telegram chat a Bot API ID is.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum ChatKind {
    User,
    /// A small group (its own numbering, `messages.*` calls with its bare ID).
    Basic(i64),
    /// A supergroup or a channel (`channels.*` calls).
    Channel,
}

/// By the ID's value, as https://core.telegram.org/api/bots/ids lays them out (users above
/// zero, small groups -1 to -999999999999, channels and supergroups -(10^12 + their ID)): never
/// by the digits it starts with ("-1005" is a small group).
pub(crate) fn kind_of(remote: &str) -> ChatKind {
    let (chat, _) = split_portal(remote);
    match chat.parse::<i64>().ok().and_then(PeerId::from_bot_api_dialog_id) {
        Some(p) => match p.kind() {
            PeerKind::Chat => ChatKind::Basic(p.bare_id_unchecked()),
            PeerKind::Channel => ChatKind::Channel,
            PeerKind::User => ChatKind::User,
        },
        None => ChatKind::User,
    }
}

/// A channel's (or supergroup's) chat ID here, from its bare MTProto ID: -(10^12 + id), for
/// any length of ID (gluing "-100" in front only works for ten digits).
pub(crate) fn channel_remote(id: i64) -> String {
    (-(1_000_000_000_000_i64.saturating_add(id))).to_string()
}

/// A peer's chat ID here (its Bot API dialog ID).
pub(crate) fn peer_remote(p: &tl::enums::Peer) -> String {
    match p {
        tl::enums::Peer::User(u) => u.user_id.to_string(),
        tl::enums::Peer::Chat(c) => (-c.chat_id).to_string(),
        tl::enums::Peer::Channel(c) => channel_remote(c.channel_id),
    }
}

/// A person's Telegram ID from the app's ("@telegram_123:omni.local", "telegram:123" or "123").
pub(crate) fn user_remote(user: &str) -> Option<String> {
    let s = user.trim();
    let s = s.strip_prefix("@telegram_").map(|r| r.split(':').next().unwrap_or_default()).or_else(|| s.strip_prefix("telegram:")).unwrap_or(s);
    s.parse::<i64>().ok().filter(|id| *id > 0).map(|id| id.to_string())
}

/// A sentence for the refusals people meet when managing a group.
fn manage_err(e: impl std::fmt::Display) -> crate::engine::EngineError {
    let s = e.to_string();
    if s.contains("CHAT_ADMIN_REQUIRED") || s.contains("RIGHT_FORBIDDEN") {
        err("Only the group's admins can do this.")
    } else if s.contains("CHAT_NOT_MODIFIED") || s.contains("CHAT_ABOUT_NOT_MODIFIED") {
        err("Nothing changed.")
    } else if s.contains("USER_PRIVACY_RESTRICTED") {
        err("This person's privacy settings don't let you add them.")
    } else if s.contains("USERS_TOO_FEW") {
        err("Add at least one person.")
    } else if s.contains("TTL_PERIOD_INVALID") {
        err("Telegram doesn't take this timer.")
    } else if s.contains("POLL_ANSWERS_INVALID") || s.contains("POLL_OPTION_INVALID") {
        err("A poll needs 2 to 12 different answers.")
    } else if s.contains("MESSAGE_POLL_CLOSED") {
        err("This poll is closed.")
    } else {
        err(s)
    }
}

impl Tg {
    /// A known person's reference (their access hash), for the calls that name them.
    async fn user_ref(&self, user: &str) -> R<PeerRef> {
        let id = user_remote(user).ok_or_else(|| err("not a Telegram person"))?;
        self.peer(&id).await.map_err(|_| err("Telegram doesn't know this person here yet: open a chat with them first"))
    }

    /// The chats Telegram's answer names, kept in the session (to send to them at once).
    async fn cache_chats(&self, updates: &tl::enums::Updates) {
        let chats = match updates {
            tl::enums::Updates::Updates(u) => &u.chats,
            tl::enums::Updates::Combined(u) => &u.chats,
            _ => return,
        };
        let Some(session) = self.lock().session.clone() else { return };
        for c in chats {
            let _ = grammers_client::session::Session::cache_peer(&*session, PeerInfo::from(c)).await;
        }
    }

    /// Creates a small group with these people; returns its chat.
    pub async fn create_group(&self, title: &str, users: &[String]) -> R<String> {
        let client = self.client()?;
        let mut refs = vec![];
        for u in users {
            refs.push(tl::enums::InputUser::from(&self.user_ref(u).await?));
        }
        let tl::enums::messages::InvitedUsers::Users(res) = client
            .invoke(&tl::functions::messages::CreateChat { users: refs, title: title.to_string(), ttl_period: None })
            .await
            .map_err(manage_err)?;
        self.cache_chats(&res.updates).await;
        let chat = chats_of(&res.updates).into_iter().next().ok_or_else(|| err("the group was made, but Telegram didn't say which"))?;
        let login = self.me().unwrap_or_default();
        let (room, _) = self.inbox.room_for(NET, &login, &chat, false, title);
        self.inbox.set_room_field(&room, "name", title);
        for u in users {
            if let Some(id) = user_remote(u) {
                let _ = self.inbox.db().execute(
                    "INSERT INTO member (room_id, user_id, membership) VALUES (?, ?, 'join') ON CONFLICT DO NOTHING",
                    rusqlite::params![room, Inbox::user_id(NET, &id)],
                );
            }
        }
        Ok(room)
    }

    /// Renames a group (or a forum topic).
    pub async fn set_title(&self, remote: &str, title: &str) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let title = title.trim().to_string();
        if let (_, Some(topic)) = split_portal(remote) {
            client
                .invoke(&tl::functions::messages::EditForumTopic { peer: (&peer).into(), topic_id: topic, title: Some(title), icon_emoji_id: None, closed: None, hidden: None })
                .await
                .map_err(manage_err)?;
            return Ok(());
        }
        match kind_of(remote) {
            ChatKind::Basic(id) => client.invoke(&tl::functions::messages::EditChatTitle { chat_id: id, title }).await.map(|_| ()),
            ChatKind::Channel => client.invoke(&tl::functions::channels::EditTitle { channel: (&peer).into(), title }).await.map(|_| ()),
            ChatKind::User => return Err(err("a private chat has no name of its own")),
        }
        .map_err(manage_err)
    }

    /// The group's description.
    pub async fn set_about(&self, remote: &str, about: &str) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        client.invoke(&tl::functions::messages::EditChatAbout { peer: (&peer).into(), about: about.to_string() }).await.map(|_| ()).map_err(manage_err)
    }

    /// The group's picture, from a file.
    pub async fn set_photo(&self, remote: &str, path: &str) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let up = client.upload_file(path).await.map_err(err)?;
        let photo: tl::enums::InputChatPhoto =
            tl::types::InputChatUploadedPhoto { file: Some(up.raw.clone()), video: None, video_start_ts: None, video_emoji_markup: None }.into();
        match kind_of(remote) {
            ChatKind::Basic(id) => client.invoke(&tl::functions::messages::EditChatPhoto { chat_id: id, photo }).await.map(|_| ()),
            ChatKind::Channel => client.invoke(&tl::functions::channels::EditPhoto { channel: (&peer).into(), photo }).await.map(|_| ()),
            ChatKind::User => return Err(err("a private chat has no picture of its own")),
        }
        .map_err(manage_err)
    }

    /// A link that lets people join the group (a new one, as "Create a new link" does).
    pub async fn invite_link(&self, remote: &str) -> R<String> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let res = client
            .invoke(&tl::functions::messages::ExportChatInvite {
                legacy_revoke_permanent: false, request_needed: false, peer: (&peer).into(), expire_date: None, usage_limit: None, title: None, subscription_pricing: None,
            })
            .await
            .map_err(manage_err)?;
        match res {
            tl::enums::ExportedChatInvite::ChatInviteExported(x) => Ok(x.link),
            _ => Err(err("Telegram gave no link")),
        }
    }

    /// Adds someone to the group.
    pub async fn add_member(&self, remote: &str, user: &str) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let who = tl::enums::InputUser::from(&self.user_ref(user).await?);
        match kind_of(remote) {
            ChatKind::Basic(id) => client.invoke(&tl::functions::messages::AddChatUser { chat_id: id, user_id: who, fwd_limit: 0 }).await.map(|_| ()),
            ChatKind::Channel => client.invoke(&tl::functions::channels::InviteToChannel { channel: (&peer).into(), users: vec![who] }).await.map(|_| ()),
            ChatKind::User => return Err(err("not a group")),
        }
        .map_err(manage_err)
    }

    /// Removes someone from the group (they may come back with a link, as Telegram's "Remove").
    pub async fn remove_member(&self, remote: &str, user: &str) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let who = self.user_ref(user).await?;
        client.kick_participant(peer, who).await.map_err(manage_err)
    }

    /// Blocks or unblocks the person of a private chat.
    pub async fn set_blocked(&self, remote: &str, block: bool) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let id: tl::enums::InputPeer = (&peer).into();
        if block {
            client.invoke(&tl::functions::contacts::Block { my_stories_from: false, id }).await
        } else {
            client.invoke(&tl::functions::contacts::Unblock { my_stories_from: false, id }).await
        }
        .map(|_| ())
        .map_err(manage_err)
    }

    /// Deletes a chat's history from the account (`revoke`: for the other person too, in a
    /// private chat or a small group). A supergroup's history is cleared for the user only.
    pub async fn delete_history(&self, remote: &str, revoke: bool) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        if kind_of(remote) == ChatKind::Channel {
            return client
                .invoke(&tl::functions::channels::DeleteHistory { for_everyone: false, channel: (&peer).into(), max_id: 0 })
                .await
                .map(|_| ())
                .map_err(manage_err);
        }
        // Telegram deletes a page at a time: again until nothing is left.
        for _ in 0..50 {
            let tl::enums::messages::AffectedHistory::History(h) = client
                .invoke(&tl::functions::messages::DeleteHistory { just_clear: false, revoke, peer: (&peer).into(), max_id: 0, min_date: None, max_date: None })
                .await
                .map_err(manage_err)?;
            if h.offset <= 0 {
                break;
            }
        }
        Ok(())
    }

    /// The chat's timer of disappearing messages (0: off).
    pub async fn set_ttl(&self, remote: &str, secs: i32) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        client.invoke(&tl::functions::messages::SetHistoryTtl { peer: (&peer).into(), period: secs.max(0) }).await.map(|_| ()).map_err(manage_err)
    }

    /// Sends a poll (in a forum topic, to the topic); returns its message ID. A quiz has its
    /// right answer; a public poll shows who voted for what.
    pub async fn send_poll(&self, remote: &str, p: &crate::polls::NewPoll) -> R<String> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let text = |t: &str| tl::enums::TextWithEntities::from(tl::types::TextWithEntities { text: t.to_string(), entities: vec![] });
        let poll = tl::types::Poll {
            id: random_id(),
            closed: false, public_voters: p.public, multiple_choice: p.multiple && p.quiz.is_none(), quiz: p.quiz.is_some(),
            open_answers: false, revoting_disabled: false, shuffle_answers: false, hide_results_until_close: false, creator: false,
            subscribers_only: false,
            question: text(&p.question),
            answers: p.answers.iter().map(|a| tl::types::InputPollAnswer { text: text(a), media: None }.into()).collect(),
            close_period: None, close_date: None, countries_iso2: None, hash: 0,
        };
        let media = tl::types::InputMediaPoll {
            poll: poll.into(), correct_answers: p.quiz.map(|i| vec![i as i32]), attached_media: None, solution: None,
            solution_entities: None, solution_media: None,
        };
        let m = client.send_message(peer, InputMessage::new().reply_to(split_portal(remote).1).media(media)).await.map_err(manage_err)?;
        if m.id() == 0 {
            return Err(err("sent, but Telegram gave no message ID"));
        }
        self.read_back(remote, m.id()).await;
        Ok(m.id().to_string())
    }

    /// A message read back as Telegram keeps it (a poll's answers' option bytes, to vote on it
    /// here; a closed poll).
    async fn read_back(&self, remote: &str, id: i32) {
        let Ok(client) = self.client() else { return };
        if let (Ok(peer), Some(group)) = (self.peer(remote).await, self.room_of_remote(split_portal(remote).0))
            && let Ok(found) = client.get_messages_by_id(peer, &[id]).await {
                for sent in found.into_iter().flatten() {
                    self.store(&group, &sent, false);
                }
            }
    }

    /// Votes in a poll (`options`: Telegram's option bytes; none takes the vote back).
    pub async fn vote(&self, remote: &str, msg: i32, options: Vec<Vec<u8>>) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let updates = client.invoke(&tl::functions::messages::SendVote { peer: (&peer).into(), msg_id: msg, options }).await.map_err(manage_err)?;
        // The new tally comes in the answer: shown at once.
        self.poll_updates(&updates);
        Ok(())
    }

    fn poll_updates(&self, updates: &tl::enums::Updates) {
        if let tl::enums::Updates::Updates(u) = updates {
            for up in &u.updates {
                if let tl::enums::Update::MessagePoll(p) = up {
                    self.on_poll(p);
                }
            }
        }
    }

    /// A poll's latest results (`messages.getPollResults`): asked when the poll is shown, as
    /// Telegram's apps do, so a tally missed while away is right again.
    pub async fn poll_results(&self, remote: &str, msg: i32) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let updates = client.invoke(&tl::functions::messages::GetPollResults { peer: (&peer).into(), msg_id: msg, poll_hash: 0 }).await.map_err(manage_err)?;
        self.poll_updates(&updates);
        Ok(())
    }

    /// Closes a poll the user made (`messages.editMessage` with the poll, closed).
    pub async fn close_poll(&self, remote: &str, msg: i32, c: &serde_json::Value) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let p = &c[crate::polls::TG];
        let id: i64 = p["id"].as_str().and_then(|s| s.parse().ok()).ok_or_else(|| err("unknown poll"))?;
        let start = &c[crate::polls::START];
        let text = |t: &str| tl::enums::TextWithEntities::from(tl::types::TextWithEntities { text: t.to_string(), entities: vec![] });
        let options: Vec<Vec<u8>> = p["options"].as_array().into_iter().flatten().filter_map(|h| crate::engine_tg::unhex(h.as_str()?)).collect();
        let texts: Vec<String> = start["answers"].as_array().into_iter().flatten().map(|a| a["org.matrix.msc1767.text"].as_str().unwrap_or_default().to_string()).collect();
        if options.len() != texts.len() || options.is_empty() {
            return Err(err("unknown poll"));
        }
        let poll = tl::types::Poll {
            id,
            closed: true, public_voters: p["public"] == true, multiple_choice: start["max_selections"].as_u64().unwrap_or(1) > 1, quiz: p["quiz"] == true,
            open_answers: false, revoting_disabled: false, shuffle_answers: false, hide_results_until_close: false, creator: false,
            subscribers_only: false,
            question: text(start["question"]["org.matrix.msc1767.text"].as_str().unwrap_or_default()),
            answers: texts
                .iter()
                .zip(options)
                .map(|(t, o)| tl::types::PollAnswer { text: text(t), option: o, media: None, added_by: None, date: None }.into())
                .collect(),
            close_period: None, close_date: None, countries_iso2: None, hash: 0,
        };
        let media = tl::types::InputMediaPoll { poll: poll.into(), correct_answers: None, attached_media: None, solution: None, solution_entities: None, solution_media: None };
        let updates = client
            .invoke(&tl::functions::messages::EditMessage {
                no_webpage: false, invert_media: false, peer: (&peer).into(), id: msg, message: None, media: Some(media.into()),
                reply_markup: None, entities: None, schedule_date: None, schedule_repeat_period: None, quick_reply_shortcut_id: None,
                rich_message: None,
            })
            .await
            .map_err(manage_err)?;
        self.poll_updates(&updates);
        self.read_back(remote, msg).await;
        Ok(())
    }

    /// Who chose an answer of a public poll (`messages.getPollVotes`, page after page of 100, up
    /// to [`crate::polls::MAX_VOTERS`]): the app's IDs, their names kept for the list.
    pub async fn poll_voters(&self, remote: &str, msg: i32, option: Vec<u8>) -> R<Vec<String>> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let me = self.me().unwrap_or_default();
        let mut ids = vec![];
        let mut offset = None;
        loop {
            let tl::enums::messages::VotesList::List(list) = client
                .invoke(&tl::functions::messages::GetPollVotes { peer: (&peer).into(), id: msg, option: Some(option.clone()), offset: offset.clone(), limit: 100 })
                .await
                .map_err(manage_err)?;
            let got = list.votes.len();
            ids.extend(self.poll_voter_ids(&list, &me));
            match list.next_offset {
                Some(next) if got > 0 && !next.is_empty() && ids.len() < crate::polls::MAX_VOTERS => offset = Some(next),
                _ => break,
            }
        }
        ids.truncate(crate::polls::MAX_VOTERS);
        Ok(ids)
    }

    /// One page of a poll's voters: their names kept, their IDs as the app's.
    fn poll_voter_ids(&self, list: &tl::types::messages::VotesList, me: &str) -> Vec<String> {
        for u in &list.users {
            if let tl::enums::User::User(u) = u {
                let name = format!("{} {}", u.first_name.as_deref().unwrap_or_default(), u.last_name.as_deref().unwrap_or_default()).trim().to_string();
                if !name.is_empty() && u.id.to_string() != me {
                    self.inbox.set_profile(&Inbox::user_id(NET, &u.id.to_string()), &name, "");
                }
            }
        }
        list
            .votes
            .iter()
            .map(|v| {
                let p = match v {
                    tl::enums::MessagePeerVote::Vote(v) => &v.peer,
                    tl::enums::MessagePeerVote::InputOption(v) => &v.peer,
                    tl::enums::MessagePeerVote::Multiple(v) => &v.peer,
                };
                let id = peer_remote(p);
                if id == me { ME.to_string() } else { Inbox::user_id(NET, &id) }
            })
            .collect()
    }

    /// A view-once media was opened: Telegram is told (the sender sees it was).
    pub async fn read_contents(&self, remote: &str, msg: i32) -> R<()> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        if kind_of(remote) == ChatKind::Channel {
            client.invoke(&tl::functions::channels::ReadMessageContents { channel: (&peer).into(), id: vec![msg] }).await.map(|_| ())
        } else {
            client.invoke(&tl::functions::messages::ReadMessageContents { id: vec![msg] }).await.map(|_| ())
        }
        .map_err(err)
    }

    /// Starts a topic in a forum; returns its chat.
    pub async fn create_topic(&self, remote: &str, title: &str) -> R<String> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        let rid = random_id();
        let updates = client
            .invoke(&tl::functions::messages::CreateForumTopic {
                title_missing: false, peer: (&peer).into(), title: title.to_string(), icon_color: None, icon_emoji_id: None, random_id: rid, send_as: None,
            })
            .await
            .map_err(manage_err)?;
        let topic = sent_id(&updates, rid).ok_or_else(|| err("the topic was made, but Telegram didn't say which"))?;
        let (chat, _) = split_portal(remote);
        let group = self.room_of_remote(chat).ok_or_else(|| err("unknown chat"))?;
        Ok(self.topic_room(&group, topic, Some(title)))
    }

    /// A chat opened: a group's description, timer and members, a private chat's timer and
    /// whether the person is blocked, from Telegram (once a run, once connected).
    pub async fn opened(&self, room: &str, remote: &str) {
        static DONE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);
        if split_portal(remote).1.is_some() {
            return;
        }
        let (Ok(client), Ok(peer)) = (self.client(), self.peer(remote).await) else { return };
        if !DONE.lock().unwrap_or_else(|e| e.into_inner()).insert(room.to_string()) {
            return;
        }
        // Counted as done only once Telegram answered: a failed load is tried again when the
        // chat is opened again.
        let retry_later = || {
            DONE.lock().unwrap_or_else(|e| e.into_inner()).remove(room);
        };
        let full = match kind_of(remote) {
            ChatKind::Basic(id) => client.invoke(&tl::functions::messages::GetFullChat { chat_id: id }).await.ok(),
            ChatKind::Channel => client.invoke(&tl::functions::channels::GetFullChannel { channel: (&peer).into() }).await.ok(),
            ChatKind::User => {
                // A private chat: whether the person is blocked, and the chat's timer.
                if let Ok(tl::enums::users::UserFull::Full(u)) = client.invoke(&tl::functions::users::GetFullUser { id: (&peer).into() }).await {
                    let tl::enums::UserFull::Full(f) = &u.full_user;
                    self.inbox.set_setting(&format!("tg.blocked.{room}"), if f.blocked { "1" } else { "0" });
                    self.inbox.set_setting(&format!("disappear:{room}"), &(f.ttl_period.unwrap_or(0) as i64 * 1000).to_string());
                    self.inbox.emit("room", room, "", NET, None);
                } else {
                    retry_later();
                }
                None
            }
        };
        if full.is_none() && kind_of(remote) != ChatKind::User {
            retry_later();
            return;
        }
        if let Some(tl::enums::messages::ChatFull::Full(f)) = full {
            let (about, ttl) = match &f.full_chat {
                tl::enums::ChatFull::Full(c) => (c.about.clone(), c.ttl_period),
                tl::enums::ChatFull::ChannelFull(c) => (c.about.clone(), c.ttl_period),
                _ => (String::new(), None),
            };
            self.inbox.set_room_field(room, "topic", &about);
            self.inbox.set_setting(&format!("disappear:{room}"), &(ttl.unwrap_or(0) as i64 * 1000).to_string());
        }
        if kind_of(remote) == ChatKind::User {
            return;
        }
        // Who is in it (the first 200; Telegram lists more only to admins of big groups).
        let mut it = client.iter_participants(peer);
        let mut n = 0;
        while let Ok(Some(p)) = it.next().await {
            let id = p.user.id();
            if id.kind() != PeerKind::User {
                continue;
            }
            let remote_user = id.bare_id().map(|b| b.to_string()).unwrap_or_default();
            let me = self.me().unwrap_or_default();
            let uid = if remote_user == me { ME.to_string() } else { Inbox::user_id(NET, &remote_user) };
            let name = p.user.full_name();
            if uid != ME {
                self.inbox.set_profile(&uid, &name, "");
            }
            self.inbox.set_member(room, &uid, if uid == ME { "" } else { &name }, "");
            n += 1;
            if n >= 200 {
                break;
            }
        }
        self.inbox.emit("room", room, "", NET, None);
    }
}

/// What the app may offer in a Telegram chat (a forum topic: what concerns its group stays there).
/// Polls go to groups and channels (Telegram's apps offer none in a private chat).
pub(crate) fn caps(portal: &str, is_dm: bool) -> serde_json::Value {
    let topic = split_portal(portal).1.is_some();
    let group = !is_dm && !topic;
    json!({
        "mute": true, "mark_unread": true, "delete": true, "leave": group, "block": is_dm, "polls": !is_dm,
        // Self-destructing media: private chats only (Telegram refuses them in groups).
        "view_once": is_dm,
        "disappear": !topic, "rename": !is_dm, "topic": group, "avatar": group, "members": group, "invite_link": group,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_kinds_from_ids() {
        assert_eq!(kind_of("12345"), ChatKind::User);
        assert_eq!(kind_of("-4567"), ChatKind::Basic(4567));
        assert_eq!(kind_of("-1001234567890"), ChatKind::Channel);
        assert_eq!(kind_of("-1001234567890/7"), ChatKind::Channel);
        // By value, not by the digits it starts with.
        assert_eq!(kind_of("-1005"), ChatKind::Basic(1005));
        assert_eq!(kind_of("-100123456789"), ChatKind::Basic(100_123_456_789));
        assert_eq!(kind_of("-999999999999"), ChatKind::Basic(999_999_999_999));
        assert_eq!(kind_of("-1000000000001"), ChatKind::Channel);
        assert_eq!(kind_of("-1000000000000"), ChatKind::User);
        assert_eq!(kind_of("1099511627775"), ChatKind::User);
        // Channel IDs of any length.
        assert_eq!(channel_remote(55), "-1000000000055");
        assert_eq!(channel_remote(1_234_567_890), "-1001234567890");
        assert_eq!(channel_remote(12_345_678_901), "-1012345678901");
        assert_eq!(kind_of(&channel_remote(997_852_516_352)), ChatKind::Channel);
        assert_eq!(peer_remote(&tl::enums::Peer::Chat(tl::types::PeerChat { chat_id: 42 })), "-42");
    }

    #[test]
    fn people_ids() {
        assert_eq!(user_remote("@telegram_42:omni.local").as_deref(), Some("42"));
        assert_eq!(user_remote("telegram:42").as_deref(), Some("42"));
        assert_eq!(user_remote("42").as_deref(), Some("42"));
        assert_eq!(user_remote("@whatsapp_33:omni.local"), None);
        assert_eq!(user_remote("-100"), None);
    }

    #[test]
    fn topic_portals() {
        use super::super::topic_portal;
        assert_eq!(topic_portal("-1001", 1), "-1001");
        assert_eq!(topic_portal("-1001", 9), "-1001/9");
        assert_eq!(split_portal("-1001/9"), ("-1001", Some(9)));
        assert_eq!(split_portal("-1001"), ("-1001", None));
    }

    #[test]
    fn topic_caps_leave_group_things_out() {
        let c = caps("-1001/9", false);
        assert_eq!(c["members"], false);
        assert_eq!(c["rename"], true);
        let c = caps("-1001", false);
        assert_eq!(c["members"], true);
        assert_eq!(c["block"], false);
        let c = caps("42", true);
        assert_eq!(c["block"], true);
        assert_eq!(c["rename"], false);
        assert_eq!(c["polls"], false);
        assert_eq!(c["view_once"], true);
        assert_eq!(caps("-1001", false)["view_once"], false);
    }
}
