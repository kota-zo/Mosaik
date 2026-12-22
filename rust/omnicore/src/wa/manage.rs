// WhatsApp: own profile, finding people, groups, blocking, disappearing messages and polls.
//
// The status audience (`status_audience`, `status_recipients`) is adapted from zapfast
// (src/backend/worker/statuses.rs), MIT, Copyright (c) 2026 Carmine Paolino,
// https://github.com/crmne/zapfast.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use whatsapp_rust::prelude::{Jid, SendRequest, wa};
use whatsapp_rust::{GroupCreateOptions, GroupDescription, GroupParticipantOptions, GroupSubject, MessageRef, MessageSecret, PollRef, PreviousDescription};

use super::{NET, Wa, err};
use crate::engine::EngineError;
use crate::inbox::{Inbox, NewMessage, now_ms};

type R<T> = Result<T, EngineError>;

impl Wa {
    pub(crate) fn init_polls(&self) {
        if let Err(e) = init_poll_tables(&mut self.inbox.db()) {
            log::warn!("whatsapp: making the poll tables failed: {e}");
        }
    }

    /// This account's copy of a poll (two accounts in one group each keep theirs, "from me" for
    /// one only): the one in this chat first.
    fn poll_row<T>(&self, room: &str, poll_id: &str, columns: &str, f: impl FnOnce(&rusqlite::Row) -> rusqlite::Result<T>) -> Option<T> {
        let login = self.login(); // before the database is locked
        self.inbox
            .db()
            .query_row(
                &format!(
                    "SELECT {columns} FROM wa_poll WHERE remote_id=?1
                     AND room_id IN (SELECT room_id FROM room WHERE network=?2 AND login_id=?3) ORDER BY room_id=?4 DESC LIMIT 1"
                ),
                params![poll_id, NET, login, room],
                f,
            )
            .optional()
            .ok()
            .flatten()
    }

    // ---- Own profile ----

    pub async fn about(&self) -> String {
        let (Ok(client), Some(me)) = (self.client(), self.me()) else { return String::new() };
        let Ok(jid) = me.parse::<Jid>() else { return String::new() };
        let jid = jid.to_non_ad();
        client.contacts().get_user_info(std::slice::from_ref(&jid)).await.ok().and_then(|m| m.get(&jid).and_then(|u| u.status.clone())).unwrap_or_default()
    }

    pub async fn set_name(&self, name: &str) -> R<()> {
        let _ = self.client()?.profile().set_push_name(name).await.map_err(err)?;
        Ok(())
    }

    pub async fn set_about(&self, about: &str) -> R<()> {
        self.client()?.profile().set_status_text(about).await.map_err(err)
    }

    pub async fn set_avatar(&self, jpeg: Vec<u8>) -> R<()> {
        self.client()?.profile().set_profile_picture(jpeg).await.map_err(err)?;
        Ok(())
    }

    // ---- People and chats ----

    /// The WhatsApp account of a phone number (digits, with country code), if it has one.
    pub async fn lookup(&self, phone: &str) -> R<Option<String>> {
        let digits: String = phone.chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.len() < 6 {
            return Ok(None);
        }
        let jid: Jid = format!("{digits}@s.whatsapp.net").parse().map_err(|e| err(format!("{e:?}")))?;
        let found = self.client()?.contacts().is_on_whatsapp(&[jid]).await.map_err(err)?;
        Ok(found.into_iter().find(|r| r.is_registered).map(|r| r.pn_jid.unwrap_or(r.jid).to_non_ad().to_string()))
    }

    /// Which of these phone numbers have WhatsApp: (number as given, its account or None).
    pub async fn check_numbers(&self, phones: &[String]) -> R<Vec<(String, Option<String>)>> {
        let mut asked = vec![];
        for p in phones {
            let digits: String = p.chars().filter(|c| c.is_ascii_digit()).collect();
            if digits.len() >= 6 {
                let jid: Jid = format!("{digits}@s.whatsapp.net").parse().map_err(|e| err(format!("{e:?}")))?;
                asked.push((p.clone(), digits, jid));
            }
        }
        let found = if asked.is_empty() { vec![] } else { self.client()?.contacts().is_on_whatsapp(&asked.iter().map(|a| a.2.clone()).collect::<Vec<_>>()).await.map_err(err)? };
        let user_of = |j: &Jid| j.to_non_ad().to_string().split('@').next().unwrap_or("").to_string();
        Ok(phones
            .iter()
            .map(|p| {
                let hit = asked.iter().find(|a| &a.0 == p).and_then(|a| found.iter().find(|r| r.is_registered && (user_of(&r.jid) == a.1 || r.pn_jid.as_ref().is_some_and(|j| user_of(j) == a.1))));
                (p.clone(), hit.map(|r| r.pn_jid.clone().unwrap_or(r.jid.clone()).to_non_ad().to_string()))
            })
            .collect())
    }

    /// The room of a chat (a person or a group), created when needed.
    pub fn room_for_chat(&self, chat: &str, name: &str) -> Option<String> {
        self.room(chat, chat.ends_with("@g.us"), name)
    }

    pub async fn create_group(&self, name: &str, members: &[String]) -> R<String> {
        let client = self.client()?;
        let mut opts = GroupCreateOptions::new(name);
        for m in members {
            let jid: Jid = m.parse().map_err(|e| err(format!("{e:?}")))?;
            opts.participants.push(GroupParticipantOptions::new(jid));
        }
        let res = client.groups().create_group(opts).await.map_err(err)?;
        let chat = res.metadata.id.to_string();
        let room = self.room(&chat, true, name).ok_or_else(|| err("couldn't open the group"))?;
        self.inbox.set_room_field(&room, "name", name);
        Ok(room)
    }

    pub async fn set_group_name(&self, chat: &str, name: &str) -> R<()> {
        let subject = GroupSubject::new(name).map_err(err)?;
        self.client()?.groups().set_subject(Self::jid(chat)?, subject).await.map_err(err)
    }

    pub async fn set_group_topic(&self, chat: &str, topic: &str) -> R<()> {
        let desc = if topic.is_empty() { None } else { Some(GroupDescription::new(topic).map_err(err)?) };
        self.client()?.groups().set_description(Self::jid(chat)?, desc, PreviousDescription::Resolve).await.map_err(err)
    }

    pub async fn set_group_avatar(&self, chat: &str, jpeg: Vec<u8>) -> R<()> {
        self.client()?.groups().set_profile_picture(Self::jid(chat)?, jpeg).await.map_err(err)?;
        Ok(())
    }

    /// membership: "invite" adds, "kick"/"ban" removes, "leave" (own) leaves the group,
    /// "promote"/"demote" make a member an admin or no longer one.
    pub async fn set_member(&self, chat: &str, user: &str, membership: &str) -> R<()> {
        let groups = self.client()?;
        let groups = groups.groups();
        let group = Self::jid(chat)?;
        match membership {
            "leave" => groups.leave(group).await.map_err(err),
            // Each person's answer is read: one whose settings refuse being added gets an
            // invitation instead, and a refusal is no longer taken for success.
            "invite" | "join" => self.add_member(chat, user).await,
            "promote" => self.set_group_admin(chat, user, true).await,
            "demote" => self.set_group_admin(chat, user, false).await,
            "kick" | "ban" => super::group_admin::first_failure(&groups.remove_participants(group, &[Self::jid(user)?]).await.map_err(err)?),
            other => Err(err(format!("unknown membership {other}"))),
        }
    }

    pub async fn set_blocked(&self, chat: &str, block: bool) -> R<()> {
        let client = self.client()?;
        let jid = Self::jid(chat)?;
        if block { client.blocking().block(&jid).await.map_err(err) } else { client.blocking().unblock(&jid).await.map_err(err) }
    }

    /// Disappearing messages: seconds (0 turns them off).
    pub async fn set_disappearing(&self, chat: &str, secs: u32) -> R<()> {
        let client = self.client()?;
        let jid = Self::jid(chat)?;
        if chat.ends_with("@g.us") {
            return client.groups().set_ephemeral(jid, secs).await.map_err(err);
        }
        let mut p = wa::message::ProtocolMessage::default();
        p.r#type = Some(wa::message::protocol_message::Type::EphemeralSetting);
        p.ephemeral_expiration = Some(secs);
        let mut proto = wa::Message::default();
        proto.protocol_message = p.into();
        client.send(SendRequest::new(&jid, proto)).await.map_err(err)?;
        Ok(())
    }

    /// Deletes the chat on the phone and the other linked devices too.
    pub async fn delete_chat(&self, chat: &str) -> R<()> {
        self.client()?.chat_actions().delete_chat(&chat.parse::<Jid>().map_err(|e| err(format!("{e:?}")))?, true, None).await.map_err(err)
    }

    // ---- Own status ----

    /// The people a status goes to and the privacy mode that names them, from the audience the
    /// phone set ("My contacts", "My contacts except…", "Only share with…", close friends or
    /// a list), as WhatsApp's own apps send it. An audience not synced here yet, unknown, or
    /// that comes to nobody is an error: never a reason to send to everyone stored here.
    async fn status_recipients(&self, client: &whatsapp_rust::Client) -> R<(Vec<Jid>, whatsapp_rust::StatusPrivacySetting, &'static str)> {
        use whatsapp_rust::StatusPrivacySetting;
        use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
        let Some(audience) = client.status().audience() else {
            return Err(err(NoAudience::Unsynced.message()));
        };
        let mode = audience.mode.as_ref().and_then(|m| m.as_known());
        let canonical = |j: &str| self.status_canonical(j);
        let listed: Vec<String> = audience.user_jid.iter().map(|j| canonical(j)).collect();
        let selected: Vec<String> =
            audience.custom_lists.iter().filter(|l| l.is_selected == Some(true)).flat_map(|l| l.user_jid.iter()).map(|j| canonical(j)).collect();
        let saved: Vec<String> = {
            let ids: Vec<String> = {
                let db = self.inbox.db();
                let mut st = db.prepare("SELECT jid FROM wa_contact WHERE slot=? AND name<>''")?;
                st.query_map(params![self.slot], |r| r.get::<_, String>(0))?.flatten().collect()
            };
            ids.iter().map(|j| canonical(j)).collect()
        };
        let people = status_audience(mode, &saved, &listed, &selected).map_err(|why| err(why.message()))?;
        let (privacy, name) = match mode {
            Some(Mode::CONTACTS) => (StatusPrivacySetting::Contacts, "contacts"),
            Some(Mode::DENY_LIST) => (StatusPrivacySetting::DenyList, "contacts_except"),
            Some(Mode::ALLOW_LIST) => (StatusPrivacySetting::AllowList, "only_share_with"),
            Some(Mode::CLOSE_FRIENDS) => (StatusPrivacySetting::AllowList, "close_friends"),
            _ => (StatusPrivacySetting::AllowList, "list"),
        };
        Ok((people.iter().filter_map(|p| p.parse::<Jid>().ok()).collect(), privacy, name))
    }

    /// A person as this account files them for the audience: the phone number when the LID's
    /// is known, so both forms of one person count once.
    fn status_canonical(&self, jid: &str) -> String {
        let j = super::identity::bare_jid(jid);
        if j.ends_with("@lid")
            && let Some(pn) = self.alias(&j).filter(|p| p.ends_with("@s.whatsapp.net"))
        {
            return pn;
        }
        j
    }

    /// Who a status would reach now, for the app to show before posting: `{known, mode,
    /// count}` (mode: contacts, contacts_except, only_share_with, close_friends or list), or
    /// `{known: false, reason}` when it can't be told (then nothing is posted).
    pub async fn status_audience_info(&self) -> Value {
        let client = match self.client() {
            Ok(c) => c,
            Err(e) => return json!({ "known": false, "reason": e.to_string() }),
        };
        match self.status_recipients(&client).await {
            Ok((people, _, mode)) => json!({ "known": true, "mode": mode, "count": people.len() }),
            Err(e) => json!({ "known": false, "reason": e.to_string() }),
        }
    }

    /// Posts a status to the audience the phone set (see `status_recipients`), as text on a
    /// colour, or a photo or video with an optional caption.
    pub async fn post_status(&self, text: &str, bg_argb: u32, media: Option<(Vec<u8>, String, u32)>) -> R<String> {
        use whatsapp_rust::StatusSendOptions;
        use whatsapp_rust::download::MediaType;
        let client = self.client()?;
        let (recipients, privacy, _) = self.status_recipients(&client).await?;
        let options = || StatusSendOptions::default().with_privacy(privacy);
        let caption = (!text.is_empty()).then_some(text);
        let sent = match media {
            None => {
                let font = wa::message::extended_text_message::FontType::default();
                client.status().send_text(text, bg_argb, font, &recipients, options()).await.map_err(err)?
            }
            Some((data, mime, secs)) => {
                let video = mime.starts_with("video/");
                let up = client
                    .upload(data, if video { MediaType::Video } else { MediaType::Image }, whatsapp_rust::UploadOptions::default())
                    .await
                    .map_err(err)?;
                if video {
                    client.status().send_video(up, vec![], secs, caption, &recipients, options()).await.map_err(err)?
                } else {
                    client.status().send_image(up, vec![], caption, &recipients, options()).await.map_err(err)?
                }
            }
        };
        Ok(sent.message_id.to_string())
    }

    // ---- Polls ----
    // Votes are encrypted with a secret that comes with the poll; it is kept for each poll so
    // votes can be read and cast later.

    pub async fn send_poll(&self, room: &str, chat: &str, question: &str, options: &[String], max: u32) -> R<String> {
        let client = self.client()?;
        let created = client.polls().create(Self::jid(chat)?, question, options, max.max(1)).await.map_err(err)?;
        let id = created.send_result().message_id.to_string();
        self.inbox.db().execute(
            "INSERT OR REPLACE INTO wa_poll (remote_id, room_id, chat, creator, sender, from_me, secret, options) VALUES (?,?,?,?,'',1,?,?)",
            params![id, room, chat, created.creator().to_string(), created.secret().as_bytes().to_vec(), json!(options).to_string()],
        )?;
        Ok(id)
    }

    /// A poll received or sent from another device: shown, and its secret kept.
    pub(super) fn poll_in(&self, room: &str, m: &super::Incoming, p: &wa::message::PollCreationMessage) -> Option<Value> {
        let options: Vec<String> = p.options.iter().map(|o| o.option_name.clone().unwrap_or_default()).collect();
        let secret = m.message.message_context_info.as_option().and_then(|c| c.message_secret.clone()).unwrap_or_default();
        if secret.len() == 32 {
            let creator = if m.from_me { self.me().unwrap_or_default() } else { m.sender.to_string() };
            // The first poll under an ID stays: another message reusing it (anyone in the group
            // sees the ID) would change the secret, creator and options of a poll already voted on.
            let _ = self.inbox.db().execute(
                "INSERT OR IGNORE INTO wa_poll (remote_id, room_id, chat, creator, sender, from_me, secret, options) VALUES (?,?,?,?,?,?,?,?)",
                params![m.id, room, m.chat, creator, m.sender, m.from_me, secret, json!(options).to_string()],
            );
            self.votes_waiting_for(m.id);
        }
        Some(poll_content(p.name.as_deref().unwrap_or_default(), &options, selectable(p.selectable_options_count, options.len())))
    }

    /// A vote: decrypted with the poll's secret and kept as that person's answer. A vote that
    /// comes before its poll (history is not in order) waits for it.
    pub(super) async fn vote_in(&self, room: &str, voter: &str, from_me: bool, u: &wa::message::PollUpdateMessage, ts: i64) {
        let Some(key) = u.poll_creation_message_key.as_option() else { return };
        let poll_id = key.id.clone().unwrap_or_default();
        let Some(v) = u.vote.as_option() else { return };
        let (payload, iv) = (v.enc_payload.clone().unwrap_or_default(), v.enc_iv.clone().unwrap_or_default());
        if !self.open_vote(room, voter, from_me, &poll_id, &payload, &iv, ts).await {
            // Votes for polls that never come don't pile up: a month at most, 500 per chat.
            let db = self.inbox.db();
            let _ = db.execute("DELETE FROM wa_poll_vote_wait WHERE ts < ?", [crate::inbox::now_ms() - 30 * 86_400_000]);
            let waiting: i64 = db.query_row("SELECT COUNT(*) FROM wa_poll_vote_wait WHERE room_id=?", [room], |r| r.get(0)).unwrap_or(0);
            if waiting < 500 {
                let _ = db.execute(
                    "INSERT OR IGNORE INTO wa_poll_vote_wait (poll_id, room_id, voter, from_me, payload, iv, ts) VALUES (?,?,?,?,?,?,?)",
                    params![poll_id, room, voter, from_me, payload, iv, ts],
                );
            }
        }
    }

    /// A poll shown here without its secret (read from the phone's history before this app
    /// kept history polls' secrets): the WhatsApp library keeps the secret of every message of
    /// the history it received, under the chat, the sender and the message ID. Found there,
    /// it is kept here as a poll received now would be, so its votes open and the user can vote.
    pub(super) async fn poll_from_store(&self, room: &str, poll_id: &str) -> bool {
        let Some(poll_event) = self.inbox.event_of(room, poll_id) else { return false };
        let (sender, content): (String, String) =
            match self.inbox.db().query_row("SELECT sender, content FROM event WHERE event_id=?", [&poll_event], |r| Ok((r.get(0)?, r.get(1)?))) {
                Ok(x) => x,
                Err(_) => return false,
            };
        let options = poll_options(&serde_json::from_str::<Value>(&content).unwrap_or(Value::Null));
        let Some((_, _, chat)) = self.inbox.portal(room) else { return false };
        if options.is_empty() || chat.is_empty() {
            return false;
        }
        let remote_sender = self.inbox.remote_of(&poll_event).map(|r| r.2).unwrap_or_default();
        let from_me = sender == crate::inbox::ME;
        let creator = if from_me { self.me().unwrap_or_default() } else { remote_sender.clone() };
        let Ok(client) = self.client() else { return false };
        if creator.is_empty() {
            return false;
        }
        let backend = client.persistence_manager().backend();
        let chats: Vec<String> = Self::address_forms(&client, &chat).await.iter().map(|j| j.to_non_ad_string()).collect();
        for c in Self::address_forms(&client, &creator).await {
            for ch in &chats {
                let Ok(Some(secret)) = backend.get_msg_secret(ch, &c.to_non_ad_string(), poll_id).await else { continue };
                if secret.len() != 32 {
                    continue;
                }
                let _ = self.inbox.db().execute(
                    "INSERT OR IGNORE INTO wa_poll (remote_id, room_id, chat, creator, sender, from_me, secret, options) VALUES (?,?,?,?,?,?,?,?)",
                    params![poll_id, room, chat, creator, if from_me { creator.clone() } else { remote_sender.clone() }, from_me, secret, json!(options).to_string()],
                );
                log::info!("whatsapp poll {poll_id}: its secret found in the library's store");
                return true;
            }
        }
        log::info!("whatsapp poll {poll_id}: no secret for it, here or in the library's store");
        false
    }

    /// Votes kept waiting for their poll's secret, tried again (at each connection): those
    /// whose poll's secret is now found open.
    pub(super) fn retry_waiting_votes(&self) {
        let login = self.login();
        let polls: Vec<String> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT DISTINCT poll_id FROM wa_poll_vote_wait WHERE room_id IN (SELECT room_id FROM room WHERE network=?1 AND login_id=?2) LIMIT 300",
            ) else {
                return;
            };
            st.query_map(params![NET, login], |r| r.get(0)).map(|r| r.flatten().collect()).unwrap_or_default()
        };
        if !polls.is_empty() {
            log::info!("whatsapp poll votes: {} poll(s) with votes waiting, tried again", polls.len());
        }
        for p in polls {
            self.votes_waiting_for(&p);
        }
    }

    /// The votes that came before this poll, now that it is here.
    pub(super) fn votes_waiting_for(&self, poll_id: &str) {
        let wa = self.clone();
        let poll_id = poll_id.to_string();
        tokio::spawn(async move {
            // The poll's own message is stored just after it is read.
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let login = wa.login(); // before the database is locked
            let rows: Vec<(String, String, bool, Vec<u8>, Vec<u8>, i64)> = {
                let db = wa.inbox.db();
                // This account's votes only: another one's wait for its own copy of the poll.
                let Ok(mut st) = db.prepare(
                    "SELECT room_id, voter, from_me, payload, iv, ts FROM wa_poll_vote_wait WHERE poll_id=?1
                     AND room_id IN (SELECT room_id FROM room WHERE network=?2 AND login_id=?3) ORDER BY ts",
                ) else {
                    return;
                };
                st.query_map(params![poll_id, NET, login], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
                    .map(|r| r.flatten().collect())
                    .unwrap_or_default()
            };
            for (room, voter, from_me, payload, iv, ts) in rows {
                if wa.open_vote(&room, &voter, from_me, &poll_id, &payload, &iv, ts).await {
                    let _ = wa
                        .inbox
                        .db()
                        .execute("DELETE FROM wa_poll_vote_wait WHERE room_id=? AND poll_id=? AND voter=? AND ts=?", params![room, poll_id, voter, ts]);
                }
            }
        });
    }

    /// The votes a poll read from the phone's history comes with (`pollUpdates`): opened by the
    /// phone already, each the hashes of the answers chosen. Each person's latest one is kept,
    /// and only when it changed (history is read again and again).
    pub(super) fn history_votes(&self, room: &str, chat: &str, poll_id: &str, updates: &[wa::PollUpdate]) {
        let Some(poll_event) = self.inbox.event_of(room, poll_id) else { return };
        let content: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&poll_event], |r| r.get(0)).unwrap_or_default();
        let options = poll_options(&serde_json::from_str::<Value>(&content).unwrap_or(Value::Null));
        let mut latest: std::collections::HashMap<String, (i64, Vec<String>)> = Default::default();
        for u in updates {
            let Some(v) = u.vote.as_option() else { continue };
            let key = u.poll_update_message_key.as_option();
            let from_me = key.and_then(|k| k.from_me).unwrap_or(false);
            let sender = if from_me {
                crate::inbox::ME.to_string()
            } else {
                let who = key.and_then(|k| k.participant.clone().or_else(|| k.remote_jid.clone())).unwrap_or_else(|| chat.to_string());
                Inbox::user_id(NET, &who)
            };
            let ts = u.sender_timestamp_ms.or(u.server_timestamp_ms).unwrap_or(0);
            let answers = answers_of_hashes(&options, &v.selected_options);
            if latest.get(&sender).is_none_or(|(t, _)| ts >= *t) {
                latest.insert(sender, (ts, answers));
            }
        }
        for (sender, (ts, answers)) in latest {
            if self.latest_answers(&poll_event, &sender).as_ref() != Some(&answers) {
                self.inbox.poll_response(room, &poll_event, &sender, &answers, ts);
            }
        }
    }

    /// Someone's latest answers to a poll kept here (None: none yet).
    fn latest_answers(&self, poll_event: &str, sender: &str) -> Option<Vec<String>> {
        let content: String = self
            .inbox
            .db()
            .query_row(
                "SELECT content FROM event WHERE type='org.matrix.msc3381.poll.response' AND sender=?
                   AND json_extract(content, '$.\"m.relates_to\".event_id')=? ORDER BY ts DESC, rowid DESC LIMIT 1",
                params![sender, poll_event],
                |r| r.get(0),
            )
            .ok()?;
        let c: Value = serde_json::from_str(&content).ok()?;
        Some(c["org.matrix.msc3381.poll.response"]["answers"].as_array()?.iter().filter_map(|a| a.as_str().map(str::to_string)).collect())
    }

    /// Opens one vote and keeps it as the voter's answer; false when it can't be yet.
    #[allow(clippy::too_many_arguments)]
    async fn open_vote(&self, room: &str, voter: &str, from_me: bool, poll_id: &str, payload: &[u8], iv: &[u8], ts: i64) -> bool {
        let mut row: Option<(String, Vec<u8>, String)> = self.poll_row(room, poll_id, "creator, secret, options", |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
        if row.is_none() && self.poll_from_store(room, poll_id).await {
            row = self.poll_row(room, poll_id, "creator, secret, options", |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
        }
        let Some((creator, secret, options)) = row else {
            log::info!("whatsapp poll vote: poll {poll_id} not here yet, the vote waits");
            return false;
        };
        let Ok(client) = self.client() else { return false };
        // The vote is sealed with the creator's and the voter's addresses, in the form the chat
        // used (phone number or LID): every form is tried, without the device part too.
        let creators = Self::address_forms(&client, &creator).await;
        let voters = Self::address_forms(&client, voter).await;
        let mut hashes = None;
        'found: for c in &creators {
            for vj in &voters {
                let ct = wacore::poll::PollVoteCiphertext { enc_payload: payload, enc_iv: iv };
                if let Ok(h) = client.polls().decrypt_vote_raw(ct, &secret, poll_id, c, vj).await {
                    hashes = Some(h);
                    break 'found;
                }
            }
        }
        let Some(hashes) = hashes else {
            log::warn!("whatsapp poll vote: can't open a vote on {poll_id} ({} creator and {} voter forms tried)", creators.len(), voters.len());
            return true; // trying again won't help
        };
        let options: Vec<String> = serde_json::from_str(&options).unwrap_or_default();
        let answers: Vec<String> = options
            .iter()
            .enumerate()
            .filter(|(_, o)| hashes.iter().any(|h| h.as_slice() == wacore::poll::compute_option_hash(o).as_slice()))
            .map(|(i, _)| i.to_string())
            .collect();
        let Some(poll_event) = self.inbox.event_of(room, poll_id) else {
            log::info!("whatsapp poll vote: poll {poll_id}'s message not here yet, the vote waits");
            return false;
        };
        let sender = if from_me { crate::inbox::ME.to_string() } else { Inbox::user_id(NET, voter) };
        self.inbox.poll_response(room, &poll_event, &sender, &answers, ts);
        true
    }

    /// A person's address in every form a vote may be sealed with: as given, without the
    /// device ("123:4@…" → "123@…"), and the other form (phone number ↔ LID) when known.
    pub(super) async fn address_forms(client: &whatsapp_rust::Client, jid: &str) -> Vec<Jid> {
        let mut out: Vec<String> = vec![jid.to_string()];
        let bare = match jid.split_once('@') {
            Some((user, server)) => format!("{}@{server}", user.split(':').next().unwrap_or(user)),
            None => jid.to_string(),
        };
        out.push(bare.clone());
        if let Ok(j) = bare.parse::<Jid>()
            && let Ok(Some(e)) = client.get_lid_pn_entry(&j).await
        {
            out.push(format!("{}@lid", e.lid));
            out.push(format!("{}@s.whatsapp.net", e.phone_number));
        }
        out.dedup();
        let mut seen = std::collections::HashSet::new();
        out.into_iter().filter(|s| seen.insert(s.clone())).filter_map(|s| s.parse::<Jid>().ok()).collect()
    }

    pub async fn vote(&self, room: &str, poll_remote: &str, answers: &[String]) -> R<()> {
        if self.poll_row(room, poll_remote, "1", |r| r.get::<_, i64>(0)).is_none() {
            self.poll_from_store(room, poll_remote).await;
        }
        let row: Option<(String, String, String, bool, Vec<u8>, String)> =
            self.poll_row(room, poll_remote, "chat, creator, sender, from_me, secret, options", |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            });
        let Some((chat, creator, sender, from_me, secret, options)) = row else { return Err(err("this poll can't be answered here")) };
        let options: Vec<String> = serde_json::from_str(&options).unwrap_or_default();
        let names: Vec<String> = answers.iter().filter_map(|a| a.parse::<usize>().ok().and_then(|i| options.get(i).cloned())).collect();
        if names.len() != answers.len() {
            return Err(err("unknown answer"));
        }
        let chat_jid = Self::jid(&chat)?;
        let creator = Self::jid(&creator)?;
        let sender_jid = if sender.is_empty() { None } else { sender.parse::<Jid>().ok() };
        let secret: [u8; 32] = secret.try_into().map_err(|_| err("bad poll secret"))?;
        let secret = MessageSecret::from_bytes(secret);
        let id = whatsapp_rust::MessageId::new(poll_remote).map_err(err)?;
        let msg = MessageRef::new(&chat_jid, id, sender_jid.as_ref(), from_me).map_err(err)?;
        let target = PollRef::new(msg, &creator, &secret).map_err(err)?;
        self.client()?.polls().vote(&target, &names).await.map_err(err)?;
        if let Some(ev) = self.inbox.event_of(room, poll_remote) {
            self.inbox.poll_response(room, &ev, crate::inbox::ME, answers, now_ms());
        }
        Ok(())
    }

    pub fn sent_poll_message(&self, room: &str, id: &str, question: &str, options: &[String], max: u32) -> Option<String> {
        self.inbox.add_message(NET, NewMessage {
            room,
            remote_id: id,
            remote_sender: "",
            mine: true,
            ts: now_ms(),
            content: poll_content(question, options, max),
            status: "sent",
            live: false,
        })
    }
}

/// A poll's answers in order, as shown here (their names are what WhatsApp hashes).
fn poll_options(c: &Value) -> Vec<String> {
    c["org.matrix.msc3381.poll.start"]["answers"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| a["org.matrix.msc1767.text"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The app's answer IDs (places, from "0") of the answers whose name hashes were chosen.
fn answers_of_hashes(options: &[String], hashes: &[Vec<u8>]) -> Vec<String> {
    options
        .iter()
        .enumerate()
        .filter(|(_, o)| hashes.iter().any(|h| h.as_slice() == wacore::poll::compute_option_hash(o).as_slice()))
        .map(|(i, _)| i.to_string())
        .collect()
}

/// How many answers a WhatsApp poll lets one choose: 0 (or none said) means any number of them,
/// as WhatsApp's own apps read it; never more than there are answers.
pub fn selectable(count: Option<u32>, answers: usize) -> u32 {
    match count {
        Some(n) if n >= 1 => n.min(answers.max(1) as u32),
        _ => answers.max(1) as u32,
    }
}

/// A poll as the app reads it (Matrix's poll format, answers numbered from 0).
pub fn poll_content(question: &str, options: &[String], max: u32) -> Value {
    let answers: Vec<Value> = options.iter().enumerate().map(|(i, o)| json!({ "id": i.to_string(), "org.matrix.msc1767.text": o })).collect();
    json!({
        "org.matrix.msc3381.poll.start": {
            "kind": "org.matrix.msc3381.poll.disclosed",
            "max_selections": max.max(1),
            "question": { "org.matrix.msc1767.text": question },
            "answers": answers,
        },
        "org.matrix.msc1767.text": question,
    })
}

/// The polls' secrets and the votes waiting for their poll, one copy per chat: two accounts in
/// the same group each keep their own (the same message is "from me" for one of them only).
/// Older versions kept one per poll: their rows stay, in the chat they were in.
pub(crate) fn init_poll_tables(db: &mut rusqlite::Connection) -> rusqlite::Result<()> {
    const POLL: &str = "remote_id TEXT NOT NULL, room_id TEXT NOT NULL, chat TEXT NOT NULL, creator TEXT NOT NULL,
        sender TEXT NOT NULL DEFAULT '', from_me INTEGER NOT NULL, secret BLOB NOT NULL, options TEXT NOT NULL,
        PRIMARY KEY (room_id, remote_id)";
    const WAIT: &str = "poll_id TEXT NOT NULL, room_id TEXT NOT NULL, voter TEXT NOT NULL, from_me INTEGER NOT NULL,
        payload BLOB NOT NULL, iv BLOB NOT NULL, ts INTEGER NOT NULL, PRIMARY KEY (room_id, poll_id, voter, ts)";
    let tx = db.transaction()?;
    for (table, columns) in [("wa_poll", POLL), ("wa_poll_vote_wait", WAIT)] {
        // Keyed by poll alone: the room's column is not part of the key yet.
        let old: bool = tx.query_row(&format!("SELECT EXISTS (SELECT 1 FROM pragma_table_info('{table}') WHERE name='room_id' AND pk=0)"), [], |r| r.get(0))?;
        if old {
            super::identity::rebuild_table(&tx, table, columns)?;
        } else {
            tx.execute_batch(&format!("CREATE TABLE IF NOT EXISTS {table} ({columns});"))?;
        }
    }
    tx.commit()
}

/// Why a status has nobody to go to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoAudience {
    /// The phone's audience setting has not reached this device yet, or its mode is unknown.
    Unsynced,
    /// The audience comes to nobody.
    Nobody,
    /// "My contacts except…" names someone by a LID whose number isn't known here: the saved
    /// contact they are could not be left out.
    Unmatched,
}

impl NoAudience {
    fn message(&self) -> &'static str {
        match self {
            NoAudience::Unsynced => "Your WhatsApp status audience hasn't reached Mosaik yet: save your Status privacy again on your phone, then try again",
            NoAudience::Nobody => "Your WhatsApp status audience has nobody in it",
            NoAudience::Unmatched => "Your WhatsApp status audience leaves out someone Mosaik doesn't know yet",
        }
    }
}

/// The people a status goes to for one audience mode, every ID already as the account files
/// it (`status_canonical`): saved contacts, the listed people (allowed, or left out for a
/// deny list) and the people of the selected lists. A restricted audience that names nobody
/// is never widened to everyone (adapted from zapfast, MIT).
pub(crate) fn status_audience(
    mode: Option<wa::sync_action_value::status_privacy_action::StatusDistributionMode>,
    saved: &[String],
    listed: &[String],
    selected: &[String],
) -> Result<Vec<String>, NoAudience> {
    use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
    let Some(mode) = mode else { return Err(NoAudience::Unsynced) };
    let mut people: Vec<String> = match mode {
        Mode::CONTACTS => saved.to_vec(),
        Mode::ALLOW_LIST => listed.to_vec(),
        Mode::DENY_LIST => {
            if listed.iter().any(|j| j.ends_with("@lid")) {
                return Err(NoAudience::Unmatched);
            }
            saved.iter().filter(|j| !listed.contains(j)).cloned().collect()
        }
        Mode::CLOSE_FRIENDS | Mode::CUSTOM_LIST => selected.to_vec(),
        #[allow(unreachable_patterns)]
        _ => return Err(NoAudience::Unsynced),
    };
    people.retain(|j| j.ends_with("@s.whatsapp.net") || j.ends_with("@lid"));
    people.sort();
    people.dedup();
    if people.is_empty() { Err(NoAudience::Nobody) } else { Ok(people) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A status goes to the audience the phone set, never wider: saved contacts, all but those
    /// left out, only those listed, or the selected list; nobody, an unknown mode, or a deny
    /// list naming an unknown LID stop the post.
    #[test]
    fn a_status_goes_to_the_phones_audience_only() {
        use wa::sync_action_value::status_privacy_action::StatusDistributionMode as Mode;
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let saved = v(&["1@s.whatsapp.net", "2@s.whatsapp.net", "3@s.whatsapp.net", "2@s.whatsapp.net"]);
        assert_eq!(status_audience(None, &saved, &[], &[]), Err(NoAudience::Unsynced));
        assert_eq!(status_audience(Some(Mode::CONTACTS), &saved, &[], &[]).unwrap(), v(&["1@s.whatsapp.net", "2@s.whatsapp.net", "3@s.whatsapp.net"]));
        assert_eq!(status_audience(Some(Mode::DENY_LIST), &saved, &v(&["2@s.whatsapp.net"]), &[]).unwrap(), v(&["1@s.whatsapp.net", "3@s.whatsapp.net"]));
        assert_eq!(status_audience(Some(Mode::DENY_LIST), &saved, &v(&["9@lid"]), &[]), Err(NoAudience::Unmatched));
        assert_eq!(status_audience(Some(Mode::ALLOW_LIST), &saved, &v(&["3@s.whatsapp.net"]), &[]).unwrap(), v(&["3@s.whatsapp.net"]));
        // "Only share with" nobody is nobody, not every contact.
        assert_eq!(status_audience(Some(Mode::ALLOW_LIST), &saved, &[], &[]), Err(NoAudience::Nobody));
        assert_eq!(status_audience(Some(Mode::CLOSE_FRIENDS), &saved, &[], &v(&["4@lid"])).unwrap(), v(&["4@lid"]));
        assert_eq!(status_audience(Some(Mode::CUSTOM_LIST), &saved, &saved, &[]), Err(NoAudience::Nobody));
        assert_eq!(status_audience(Some(Mode::CONTACTS), &[], &[], &[]), Err(NoAudience::Nobody));
        // A group or a broadcast is no one to send a status to.
        assert_eq!(status_audience(Some(Mode::ALLOW_LIST), &[], &v(&["1@g.us"]), &[]), Err(NoAudience::Nobody));
    }

    /// A poll from the phone's history comes with its votes as the hashes of the answers'
    /// names: each one finds its answer, whatever the order.
    #[test]
    fn history_votes_find_their_answers() {
        let c = poll_content("Lunch?", &["Pizza".into(), "Sushi".into(), "Salad".into()], 3);
        let options = poll_options(&c);
        assert_eq!(options, vec!["Pizza", "Sushi", "Salad"]);
        let hash = |s: &str| wacore::poll::compute_option_hash(s).to_vec();
        assert_eq!(answers_of_hashes(&options, &[hash("Salad"), hash("Pizza")]), vec!["0", "2"]);
        assert!(answers_of_hashes(&options, &[hash("Pasta")]).is_empty());
        assert_eq!(selectable(Some(0), 3), 3);
        assert_eq!(selectable(Some(1), 3), 1);
    }
}
