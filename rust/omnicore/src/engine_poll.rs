// Polls, the same for every network: what the apps draw (`poll_state`), making one, closing
// it, its latest results and who chose an answer. Each network's own calls are in its file
// (wa/manage.rs, signal/extras.rs, tg/groups.rs, messenger.rs, dc.rs, ig.rs); polls.rs turns
// their copies into one shape. Voting stays `vote_poll` (engine_wa.rs).

use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::inbox::ME;
use crate::polls::{self, NewPoll};

type R<T> = Result<T, EngineError>;

fn msg(e: impl std::fmt::Display) -> EngineError {
    EngineError::msg(e.to_string())
}

/// A poll's message as it is kept: its room, who sent it, its content.
pub(crate) struct Stored {
    pub room: String,
    pub sender: String,
    pub content: Value,
}

impl Engine {
    fn poll_stored(&self, poll_event_id: &str) -> R<Stored> {
        let (room, sender, content): (String, String, String) = self
            .inbox
            .db()
            .query_row("SELECT room_id, sender, content FROM event WHERE event_id=? AND redacted=0", [poll_event_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .map_err(|_| msg("unknown poll"))?;
        let content: Value = serde_json::from_str(&content).map_err(msg)?;
        if content.get(polls::START).is_none() {
            return Err(msg("not a poll"));
        }
        Ok(Stored { room, sender, content })
    }

    /// The responses kept for a poll (WhatsApp, Signal, Messenger), oldest first.
    pub(crate) fn poll_responses(&self, poll_event_id: &str) -> Vec<(String, Value)> {
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare(
            "SELECT sender, content FROM event WHERE type IN ('org.matrix.msc3381.poll.response','m.poll.response')
               AND json_extract(content, '$.\"m.relates_to\".event_id') = ? ORDER BY ts, rowid",
        ) else {
            return vec![];
        };
        st.query_map([poll_event_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map(|rows| rows.flatten().map(|(s, c)| (s, serde_json::from_str(&c).unwrap_or(Value::Null))).collect())
            .unwrap_or_default()
    }

    /// A poll as polls.rs reads it, with the network's limits.
    pub(crate) fn poll_view(&self, poll_event_id: &str) -> R<(Stored, String, Value)> {
        let s = self.poll_stored(poll_event_id)?;
        let network = self.inbox.portal(&s.room).map(|p| p.0).unwrap_or_default();
        let view = polls::view(&s.content, &self.poll_responses(poll_event_id), ME).ok_or_else(|| msg("not a poll"))?;
        Ok((s, network, view))
    }

    /// Whether the user may vote in this chat (some chats only show polls: Messenger's
    /// encrypted chats, Signal's groups).
    fn poll_chat_votes(&self, room: &str, network: &str) -> bool {
        match network {
            "messenger" => self.msgr_portal(room).is_some_and(|p| self.msgr_of(room).room_caps(&p, false)["polls"] == true),
            "signal" => self.inbox.is_dm(room),
            _ => true,
        }
    }
}

#[uniffi::export]
impl Engine {
    /// A poll as the apps draw it: `{question, answers: [{id, text, emoji?, count, mine,
    /// correct?, voters: [{id, name, me}]}], multiple, max, closed, quiz, public, total,
    /// mine: [id], voters_known, expires (ms or null), network, mine_poll (the user made it),
    /// can: {vote, change, retract, close, voters}, limits: the network's poll caps}`.
    pub fn poll_state(&self, poll_event_id: String) -> R<String> {
        let (s, network, mut v) = self.poll_view(&poll_event_id)?;
        let mut caps = polls::caps(&network);
        // An Instagram account logged in as the app has its own calls (ig/native/polls.rs).
        if network == crate::ig::NET {
            self.ig_of(&s.room).poll_caps(&mut caps);
        }
        // Names of the people who voted, as the chat knows them.
        if let Some(list) = v["answers"].as_array_mut() {
            for a in list {
                let named: Vec<Value> = a["voters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(|id| {
                        let me = id == ME;
                        let name = if me {
                            String::new()
                        } else {
                            self.inbox.known_name(&s.room, id).unwrap_or_else(|| {
                                self.want_name(&s.room, id);
                                self.inbox.unknown_name().to_string()
                            })
                        };
                        json!({ "id": id, "name": name, "me": me })
                    })
                    .collect();
                a["voters"] = Value::Array(named);
            }
        }
        let closed = v["closed"] == true;
        let mine_poll = s.sender == ME;
        let has_vote = v["mine"].as_array().is_some_and(|m| !m.is_empty());
        let quiz = v["quiz"] == true;
        let vote = caps["vote"] == true && !closed && self.poll_chat_votes(&s.room, &network);
        // Instagram: who voted is known for polls put together from their lines.
        let voters = (caps["voters"] == true || (network == "instagram" && v["voters_known"] == true)) && (network != "telegram" || v["public"] == true);
        v["network"] = json!(network);
        v["mine_poll"] = json!(mine_poll);
        v["can"] = json!({
            "vote": vote && !(quiz && has_vote),
            "change": vote && caps["change"] == true && !quiz,
            "retract": vote && caps["retract"] == true && !quiz,
            "close": mine_poll && !closed && caps["close"] == true,
            "voters": voters,
        });
        v["limits"] = caps;
        Ok(v.to_string())
    }

    /// Makes a poll: `{question, answers, multiple, quiz, public, hours, emojis}` (polls.rs).
    /// Returns its message here, or "" when it shows once the network sends it back
    /// (Messenger, Instagram).
    pub fn create_poll(&self, room_id: String, spec_json: String) -> R<String> {
        let p = NewPoll::parse(&spec_json).map_err(msg)?;
        let (network, _, portal) = self.portal(&room_id)?;
        p.check(&network).map_err(msg)?;
        self.make_poll(&room_id, &network, portal, &p)
    }

    /// Closes a poll the user made (Signal, Telegram, Discord): no more votes.
    pub fn close_poll(&self, room_id: String, poll_event_id: String) -> R<()> {
        let (s, network, v) = self.poll_view(&poll_event_id)?;
        if s.sender != ME {
            return Err(msg("Only who made a poll can close it."));
        }
        if v["closed"] == true {
            return Ok(());
        }
        match network.as_str() {
            "telegram" => self.tg_close_poll(&room_id, &poll_event_id),
            "signal" => self.sg_close_poll(&room_id, &poll_event_id).unwrap_or_else(|| Err(msg("not a Signal chat"))),
            "discord" => {
                let (_, channel) = self.dc_poll_ids(&room_id, &poll_event_id)?;
                let (dc, room, message) = (self.dc_of(&room_id), room_id.clone(), self.remote_message(&poll_event_id)?);
                self.rt.block_on(async move { dc.end_poll(&room, &channel, &message).await })
            }
            _ => Err(msg("Polls can't be closed here.")),
        }
    }

    /// Asks the network for a poll's latest results, when it is shown (Telegram, Discord,
    /// Messenger, Instagram logged in as the app); the poll changes by itself when they come. Other networks: nothing.
    pub fn refresh_poll(&self, room_id: String, poll_event_id: String) -> R<()> {
        let (s, network, _) = self.poll_view(&poll_event_id)?;
        match network.as_str() {
            "telegram" => self.tg_refresh_poll(&room_id, &poll_event_id),
            "discord" => {
                let (_, channel) = self.dc_poll_ids(&room_id, &poll_event_id)?;
                let (dc, room, message) = (self.dc_of(&room_id), room_id.clone(), self.remote_message(&poll_event_id)?);
                self.rt.spawn(async move {
                    if let Err(e) = dc.refresh_poll(&room, &channel, &message).await {
                        log::info!("discord poll results: {e}");
                    }
                });
                Ok(())
            }
            "messenger" => {
                let (Some(portal), Some(poll_id)) = (self.msgr_portal(&room_id), s.content[polls::MSGR].as_i64()) else { return Ok(()) };
                if !self.poll_chat_votes(&room_id, &network) {
                    return Ok(());
                }
                let msgr = self.msgr_of(&room_id);
                self.rt.spawn(async move {
                    if let Err(e) = msgr.refresh_poll(&portal, poll_id).await {
                        log::info!("messenger poll: {e}");
                    }
                });
                Ok(())
            }
            // Read as the app's voting screen reads it: every voter, with their names.
            "instagram" => {
                let remote = self.remote_message(&poll_event_id)?;
                // A poll shown: at most once a minute (scrolling shows it again and again).
                self.ig_of(&room_id).native_poll_refresh(&room_id, &remote, 60_000);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Who chose an answer: `[{id, name, me}]`. Discord and public Telegram polls are asked
    /// for; the others are known from the votes kept here (none for Instagram).
    pub fn poll_voters(&self, room_id: String, poll_event_id: String, answer_id: String) -> R<String> {
        let (s, network, v) = self.poll_view(&poll_event_id)?;
        let ids: Vec<String> = match network.as_str() {
            "discord" => {
                let (_, channel) = self.dc_poll_ids(&room_id, &poll_event_id)?;
                let (dc, room, message, a) = (self.dc_of(&room_id), room_id.clone(), self.remote_message(&poll_event_id)?, answer_id.clone());
                self.rt.block_on(async move { dc.poll_voters(&room, &channel, &message, &a).await })?
            }
            "telegram" => self.tg_poll_voters(&room_id, &poll_event_id, &answer_id)?,
            _ => v["answers"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|a| a["id"].as_str() == Some(answer_id.as_str()))
                .map(|a| a["voters"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect())
                .unwrap_or_default(),
        };
        let out: Vec<Value> = ids
            .iter()
            .map(|id| {
                let me = id == ME;
                let name = if me { String::new() } else { self.inbox.known_name(&s.room, id).unwrap_or_else(|| self.inbox.unknown_name().to_string()) };
                json!({ "id": id, "name": name, "me": me })
            })
            .collect();
        Ok(Value::Array(out).to_string())
    }
}

impl Engine {
    /// The network ID of a message (Discord's message ID, Telegram's number…).
    fn remote_message(&self, event: &str) -> R<String> {
        self.inbox.remote_of(event).map(|r| r.1).ok_or_else(|| msg("unknown poll"))
    }

    /// A Discord poll's (message, channel).
    fn dc_poll_ids(&self, room: &str, event: &str) -> R<(String, String)> {
        let (network, _, channel) = self.portal(room)?;
        if network != "discord" {
            return Err(msg("not a Discord chat"));
        }
        Ok((self.remote_message(event)?, channel))
    }

    /// Sends a checked poll on the room's network.
    pub(crate) fn make_poll(&self, room_id: &str, network: &str, portal: String, p: &NewPoll) -> R<String> {
        match network {
            "messenger" => {
                let portal = self.msgr_portal(room_id).ok_or_else(|| msg("not a Messenger chat"))?;
                self.msgr_send_poll(room_id, portal, &p.question, p.answers.clone())
            }
            "telegram" => self.tg_send_poll(room_id, p),
            "signal" => {
                let max = if p.multiple { p.answers.len() as i64 } else { 1 };
                self.sg_send_poll(room_id, &p.question, &p.answers, max).unwrap_or_else(|| Err(msg("not a Signal chat")))
            }
            "discord" => {
                let (dc, room, p) = (self.dc_of(room_id), room_id.to_string(), p.clone());
                self.rt.block_on(async move { dc.send_poll(&room, &portal, &p).await })
            }
            "instagram" => {
                let (ig, p) = (self.ig_of(room_id), p.clone());
                self.rt.block_on(async move { ig.create_poll(&portal, &p).await })?;
                Ok(String::new())
            }
            "whatsapp" => {
                let chat = self.wa_chat(room_id)?;
                let max = if p.multiple { p.answers.len() as u32 } else { 1 };
                let wa = self.wa_of(room_id);
                let (r, q, a) = (room_id.to_string(), p.question.clone(), p.answers.clone());
                let id = self.rt.block_on(async move { wa.send_poll(&r, &chat, &q, &a, max).await })?;
                self.wa_of(room_id).sent_poll_message(room_id, &id, &p.question, &p.answers, max).ok_or_else(|| msg("poll sent, but not shown"))
            }
            _ => Err(msg("Polls can't be made here.")),
        }
    }

    /// A vote, on any network: the app's answer IDs; none takes the vote back.
    pub(crate) fn vote_any(&self, room_id: &str, poll_event_id: &str, answers: Vec<String>) -> R<()> {
        let (s, network, v) = self.poll_view(poll_event_id)?;
        if v["closed"] == true {
            return Err(msg("This poll is closed."));
        }
        let known: Vec<&str> = v["answers"].as_array().into_iter().flatten().filter_map(|a| a["id"].as_str()).collect();
        if answers.iter().any(|a| !known.contains(&a.as_str())) {
            return Err(msg("unknown answer"));
        }
        if v["max"].as_u64().unwrap_or(1) < answers.len() as u64 {
            return Err(msg("Only one answer can be chosen."));
        }
        if !self.poll_chat_votes(room_id, &network) {
            return Err(msg("Votes can't be sent from this chat yet."));
        }
        match network.as_str() {
            "messenger" => {
                let portal = self.msgr_portal(room_id).ok_or_else(|| msg("not a Messenger chat"))?;
                self.msgr_vote_poll(room_id, portal, poll_event_id, answers.clone())?;
                // Shown at once; Messenger's own copy then agrees (an unchanged answer isn't
                // kept twice).
                self.inbox.poll_response(&s.room, poll_event_id, ME, &answers, crate::inbox::now_ms());
                Ok(())
            }
            "telegram" => self.tg_vote_poll(room_id, poll_event_id, &answers),
            "signal" => self.sg_vote_poll(room_id, poll_event_id, &answers).unwrap_or_else(|| Err(msg("not a Signal chat"))),
            "discord" => {
                let (message, channel) = self.dc_poll_ids(room_id, poll_event_id)?;
                let (dc, room) = (self.dc_of(room_id), room_id.to_string());
                self.rt.block_on(async move { dc.vote_poll(&room, &channel, &message, &answers).await })
            }
            "instagram" => {
                let (_, _, portal) = self.portal(room_id)?;
                let (ig, room, ev) = (self.ig_of(room_id), room_id.to_string(), poll_event_id.to_string());
                self.rt.block_on(async move { ig.vote_poll(&room, &portal, &ev, &answers).await })
            }
            "whatsapp" => {
                let remote = self.remote_message(poll_event_id)?;
                let (wa, room) = (self.wa_of(room_id), room_id.to_string());
                self.rt.block_on(async move { wa.vote(&room, &remote, &answers).await })
            }
            _ => Err(msg("Polls can't be voted in here.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use crate::engine::Engine;
    use crate::inbox::{ME, NewMessage};

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    fn engine(tag: &str) -> (Arc<Engine>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("omnicore-poll-{tag}-{}", crate::inbox::now_ms()));
        (Engine::open(dir.to_string_lossy().into(), Arc::new(Quiet)).unwrap(), dir)
    }

    fn add(e: &Engine, net: &str, room: &str, remote: &str, from: &str, ts: i64, content: Value) -> String {
        let m = NewMessage { room, remote_id: remote, remote_sender: from, mine: from.is_empty(), ts, content, status: "sent", live: true };
        e.inbox.add_message(net, m).unwrap()
    }

    fn timeline(e: &Engine, room: &str) -> Vec<Value> {
        let v: Value = serde_json::from_str(&e.timeline(room.into(), 0, 50).unwrap()).unwrap();
        v.as_array().unwrap().clone()
    }

    /// A poll received on WhatsApp (as wa/manage.rs `poll_in` makes it) goes all the way to
    /// what the chat screen reads: in the timeline with its question and answers, and its
    /// state (counts, the user's vote, who voted) from `poll_state`.
    #[test]
    fn a_received_poll_reaches_the_chat_screen() {
        let (e, dir) = engine("wa");
        let (room, _) = e.inbox.room_for("whatsapp", "me", "33611111111@s.whatsapp.net", false, "Group");
        // Several answers may be chosen: WhatsApp says 0 for "any number".
        let content = crate::wa::poll_content("Lunch?", &["Pizza".into(), "Sushi".into(), "Salad".into()], crate::wa::selectable(Some(0), 3));
        let ev = add(&e, "whatsapp", &room, "3EB0POLL", "33622222222@s.whatsapp.net", 1_000, content);
        let list = timeline(&e, &room);
        let shown = list.iter().find(|m| m["id"] == ev.as_str()).expect("the poll is in the timeline");
        assert_eq!(shown["type"], "org.matrix.msc3381.poll.start");
        let start = &shown["content"]["org.matrix.msc3381.poll.start"];
        assert_eq!(start["question"]["org.matrix.msc1767.text"], "Lunch?");
        assert_eq!(start["answers"].as_array().unwrap().len(), 3);
        assert_eq!(start["max_selections"], 3, "a poll with any number of answers stays one");
        // Votes, as wa/manage.rs keeps them once decrypted: the latest answer of each person.
        e.inbox.poll_response(&room, &ev, "@whatsapp_33633333333:omni.local", &["0".into()], 2_000);
        e.inbox.poll_response(&room, &ev, "@whatsapp_33633333333:omni.local", &["0".into(), "2".into()], 3_000);
        e.inbox.poll_response(&room, &ev, ME, &["2".into()], 4_000);
        let s: Value = serde_json::from_str(&e.poll_state(ev.clone()).unwrap()).unwrap();
        assert_eq!(s["question"], "Lunch?");
        assert_eq!((s["answers"][0]["count"].as_i64(), s["answers"][1]["count"].as_i64(), s["answers"][2]["count"].as_i64()), (Some(1), Some(0), Some(2)));
        assert_eq!(s["mine"], json!(["2"]));
        assert_eq!(s["total"], 2);
        assert_eq!(s["multiple"], true);
        assert_eq!(s["answers"][2]["voters"].as_array().unwrap().iter().filter(|v| v["me"] == true).count(), 1);
        assert_eq!((s["can"]["vote"].as_bool(), s["can"]["close"].as_bool()), (Some(true), Some(false)));
        assert_eq!(s["limits"]["max_options"], 12);
        // The older call the app still makes agrees.
        let t: Value = serde_json::from_str(&e.poll_votes(ev.clone()).unwrap()).unwrap();
        assert_eq!((t["counts"]["0"].as_i64(), t["voters"].as_i64()), (Some(1), Some(2)));
        // A vote for an answer the poll doesn't have is refused before anything is sent.
        assert!(e.vote_poll(room.clone(), ev.clone(), json!(["7"]).to_string()).is_err());
        // WhatsApp offers no new poll for now (received ones still show and count).
        let info: Value = serde_json::from_str(&e.room_info(room.clone()).unwrap()).unwrap();
        assert_eq!(info["caps"]["polls"].as_bool(), Some(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Discord's poll reaches the screen as a real poll (it was words before), with its
    /// emoji, counts and end; a poll made by someone else can't be closed here.
    #[test]
    fn a_discord_poll_is_a_poll_on_screen() {
        let (e, dir) = engine("dc");
        let (room, _) = e.inbox.room_for("discord", "me", "123", false, "general");
        let p = json!({ "question": { "text": "Ce soir ?" }, "answers": [
            { "answer_id": 1, "poll_media": { "text": "Oui", "emoji": { "name": "👍" } } },
            { "answer_id": 2, "poll_media": { "text": "Non" } }],
            "expiry": "2030-01-01T00:00:00+00:00", "allow_multiselect": false,
            "results": { "is_finalized": false, "answer_counts": [{ "id": 1, "count": 3, "me_voted": true }] } });
        let ev = add(&e, "discord", &room, "999", "42", 1_000, crate::polls::dc_content(&p).unwrap());
        assert!(timeline(&e, &room).iter().any(|m| m["id"] == ev.as_str() && m["content"].get("org.matrix.msc3381.poll.start").is_some()));
        let s: Value = serde_json::from_str(&e.poll_state(ev.clone()).unwrap()).unwrap();
        assert_eq!((s["answers"][0]["count"].as_i64(), s["answers"][0]["mine"].as_bool()), (Some(3), Some(true)));
        assert_eq!(s["answers"][0]["emoji"]["name"], "👍");
        assert_eq!(s["expires"], 1_893_456_000_000i64);
        assert_eq!((s["can"]["vote"].as_bool(), s["can"]["close"].as_bool(), s["can"]["voters"].as_bool()), (Some(true), Some(false), Some(true)));
        assert!(e.close_poll(room.clone(), ev.clone()).is_err(), "only who made it ends it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Instagram: a vote (anyone's) moves the poll to the bottom of the chat, as Instagram
    /// shows it: the same message, never a copy, and the chat becomes the newest in the list.
    #[test]
    fn an_instagram_vote_brings_the_poll_down() {
        let (e, dir) = engine("ig");
        let (room, _) = e.inbox.room_for("instagram", "me", "340282366841710300949128|111", false, "Friends");
        let (other, _) = e.inbox.room_for("instagram", "me", "340282366841710300949129|222", true, "Bo");
        let n = json!({ "content_type": "POLL", "content": { "poll": { "poll_id": "p1", "question_text": "Ce soir ?",
            "options": [{ "option_id": "a", "text": "Oui", "vote_count": 1 }, { "option_id": "b", "text": "Non", "vote_count": 0 }] } } });
        let poll = crate::ig::content_of(&n).unwrap();
        let ev = add(&e, "instagram", &room, "mid.poll", "7", 1_000, poll);
        add(&e, "instagram", &room, "mid.after", "7", 2_000, json!({ "msgtype": "m.text", "body": "après" }));
        add(&e, "instagram", &other, "mid.bo", "8", 3_000, json!({ "msgtype": "m.text", "body": "salut" }));
        let ids = |e: &Engine| -> Vec<String> {
            let v: Value = serde_json::from_str(&e.list_rooms("instagram".into(), 0, false).unwrap()).unwrap();
            v.as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap().to_string()).collect()
        };
        assert_eq!(ids(&e), vec![other.clone(), room.clone()]);
        assert!(e.inbox.poll_to_bottom(&room, &ev, 5_000));
        let list = timeline(&e, &room);
        assert_eq!(list.iter().filter(|m| m["content"].get("org.matrix.msc3381.poll.start").is_some()).count(), 1, "never a copy");
        assert_eq!(list.last().unwrap()["id"], ev.as_str(), "the poll is the newest message (the timeline is oldest first)");
        assert_eq!(ids(&e), vec![room.clone(), other.clone()], "the chat moves up the list");
        // An older copy of the same poll doesn't move it back.
        assert!(!e.inbox.poll_to_bottom(&room, &ev, 4_000));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
