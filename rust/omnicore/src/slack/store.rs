//! Slack's messages into the chats here: what the socket says as it happens, and history
//! (what was missed, what is above, a thread's answers).

use super::*;
use crate::inbox::NewMessage;
use content::FilePart;

/// Threads read again with a page of history.
const THREADS_PER_PAGE: usize = 8;
/// Pages of a thread's answers read at most, and their size (Slack advises 200 at most).
const REPLY_PAGES: usize = 5;
const REPLIES: u32 = 100;
/// The user's own threads asked for news when a chat is caught up, and how old they can be.
const OWN_THREADS: usize = 5;
const OWN_THREADS_DAYS: i64 = 14;
/// A huddle's end older than this isn't told: Slack changes its message again much later.
const HUDDLE_ENDED_MS: i64 = 15 * 60 * 1000;

impl Sl {
    /// The newest message here, as Slack's time ("" for none).
    pub(super) fn newest_here(&self, room: &str) -> String {
        self.edge_here(room, "MAX")
    }

    /// Notes that a chat misses messages after `newest` (None: nothing new missed). What an
    /// earlier gap still misses is kept, across restarts too: a message that came by the socket
    /// since doesn't fill it. Whether the chat misses something.
    pub(super) fn note_gap(&self, team: &str, chan: &str, room: &str, newest: Option<String>) -> bool {
        let key = format!("slack.gap.{room}");
        let kept = self.inbox.setting(&key).filter(|t| api::is_ts(t));
        let Some(from) = kept.clone().or(newest) else { return false };
        // With nothing held before it there is no gap: reading up starts at the oldest message.
        if kept.is_none() && api::is_ts(&from) {
            self.inbox.set_setting(&key, &from);
        }
        self.team(team, |t| t.gaps.insert(chan.to_string(), from));
        true
    }

    /// A gap was read. Noted again meanwhile (a new connection), it stays.
    fn gap_read(&self, team: &str, chan: &str, room: &str) {
        let key = format!("slack.gap.{room}");
        if self.team(team, |t| !t.gaps.contains_key(chan)).unwrap_or(false) && self.inbox.setting(&key).is_some_and(|t| !t.is_empty()) {
            self.inbox.set_setting(&key, "");
        }
    }

    fn edge_here(&self, room: &str, which: &str) -> String {
        self.inbox
            .db()
            .query_row(
                &format!("SELECT COALESCE({which}(remote_id), '') FROM rs_message WHERE room_id=? AND remote_id GLOB '[0-9]*.[0-9]*' AND remote_id NOT LIKE '%/%'"),
                [room],
                |r| r.get(0),
            )
            .unwrap_or_default()
    }

    // ---- As it happens ----

    pub(super) async fn on_event(&self, team: &str, e: &Value) {
        let s = |k: &str| e[k].as_str().unwrap_or_default();
        let me = self.team(team, |t| t.ws.user.clone()).unwrap_or_default();
        match s("type") {
            "message" => self.on_message(team, e).await,
            "reaction_added" | "reaction_removed" => {
                let (chan, ts) = (e["item"]["channel"].as_str().unwrap_or_default(), e["item"]["ts"].as_str().unwrap_or_default());
                let Some(room) = self.room_of(team, chan) else { return };
                let who = s("user");
                if who != me {
                    self.know(team, vec![who.to_string()]).await;
                    let p = self.person(team, who);
                    self.inbox.set_member(&room, &Inbox::user_id(NET, &portal(team, who)), &p.name, &p.avatar);
                }
                let at = Some(api::ms(s("event_ts"))).filter(|t| *t > 0).unwrap_or_else(now_ms);
                self.inbox.react_emoji(NET, &room, ts, &portal(team, who), who == me, &self.reaction_key(team, s("reaction")), s("type") == "reaction_added", at);
            }
            "user_typing" => {
                let who = s("user");
                if who != me
                    && let Some(room) = self.room_of(team, s("channel"))
                {
                    self.know(team, vec![who.to_string()]).await;
                    self.inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": Inbox::user_id(NET, &portal(team, who)), "timeout_ms": 6_000, "type": "text" })));
                }
            }
            // A file sent from here can be shared.
            "file_created" => {
                let id = e["file_id"].as_str().or(e["file"]["id"].as_str()).unwrap_or_default();
                if let Some(u) = self.lock().uploads.get_mut(id) {
                    u.made = true;
                }
            }
            // One person, or several at once.
            "presence_change" => {
                let users: Vec<&str> = e["users"].as_array().into_iter().flatten().chain([&e["user"]]).filter_map(Value::as_str).collect();
                self.show_presence(team, &users, s("presence") == "active");
            }
            // Something of a channel changed, not said what: asked.
            "channel_updated" => {
                if self.team(team, |t| t.chans.contains_key(s("channel"))).unwrap_or(false) {
                    self.open_chan(team, s("channel"), None).await;
                }
            }
            "channel_marked" | "im_marked" | "group_marked" | "mpim_marked" => {
                let (chan, ts) = (s("channel"), s("ts"));
                let Some(room) = self.room_of(team, chan) else { return };
                let mentions = e["mention_count_display"].as_i64().or(e["mention_count"].as_i64()).unwrap_or(0);
                let Some((before, latest, direct)) = self.team(team, |t| {
                    t.chans.get_mut(chan).map(|c| {
                        c.mentions = mentions;
                        (std::mem::replace(&mut c.read, ts.to_string()), c.latest.clone(), c.kind.direct())
                    })
                }).flatten() else { return };
                if ts < before.as_str() && ts < latest.as_str() {
                    // Taken back: "mark as unread" on another device.
                    self.inbox.marked_unread_elsewhere(&room, true);
                } else {
                    self.inbox.read_elsewhere(&room, api::ms(ts), ts >= latest.as_str());
                }
                if !direct {
                    self.inbox.emit("room", &room, "", NET, None);
                }
            }
            "thread_marked" | "thread_subscribed" | "thread_unsubscribed" => {
                let sub = &e["subscription"];
                let key = thread_key(sub["channel"].as_str().unwrap_or_default(), sub["thread_ts"].as_str().unwrap_or_default());
                let read = sub["last_read"].as_str().unwrap_or_default().to_string();
                let on = s("type") != "thread_unsubscribed" && sub["active"].as_bool() != Some(false);
                self.team(team, |t| {
                    if on {
                        t.threads.insert(key.clone());
                    } else {
                        t.threads.remove(&key);
                    }
                    if t.unread_threads.get(&key).is_some_and(|last| !on || *last <= read) {
                        t.unread_threads.remove(&key);
                    }
                });
            }
            "channel_joined" | "group_joined" | "mpim_joined" | "im_created" | "mpim_open" | "im_open" | "group_open" => {
                let id = e["channel"]["id"].as_str().or(e["channel"].as_str()).unwrap_or_default().to_string();
                self.open_chan(team, &id, Some(&e["channel"])).await;
            }
            "channel_left" | "group_left" | "channel_deleted" | "group_deleted" => self.left(team, s("channel")),
            "member_joined_channel" => {
                let chan = s("channel");
                if s("user") == me {
                    self.open_chan(team, chan, None).await;
                } else if let Some(room) = self.room_of(team, chan) {
                    self.member(team, &room, s("user"), true).await;
                }
            }
            "member_left_channel" => {
                let chan = s("channel");
                if s("user") == me {
                    self.left(team, chan);
                } else if let Some(room) = self.room_of(team, chan) {
                    self.member(team, &room, s("user"), false).await;
                }
            }
            "channel_rename" | "group_rename" | "mpim_rename" => {
                let c = &e["channel"];
                let (id, name) = (c["id"].as_str().unwrap_or_default(), c["name"].as_str().unwrap_or_default());
                if !name.is_empty() && self.team(team, |t| t.chans.get_mut(id).map(|c| c.name = name.to_string())).flatten().is_some() {
                    self.room(team, id);
                }
            }
            t @ ("channel_archive" | "group_archive" | "channel_unarchive" | "group_unarchive") => {
                let on = t.ends_with("_archive");
                self.team(team, |t| t.chans.get_mut(s("channel")).map(|c| c.archived = on));
                if let Some(room) = self.room_of(team, s("channel")) {
                    self.inbox.emit("room", &room, "", NET, None);
                }
            }
            "star_added" | "star_removed" => {
                let item = &e["item"];
                if matches!(item["type"].as_str(), Some("channel" | "im" | "group" | "mpim"))
                    && let Some(room) = self.room_of(team, item["channel"].as_str().unwrap_or_default())
                {
                    self.inbox.chat_state_from_network(&room, &NetChatState { pinned: Some(s("type") == "star_added"), ..Default::default() }, true);
                }
            }
            "pref_change" => {
                let mut prefs = json!({});
                prefs[s("name")] = e["value"].clone();
                let Some((before, now)) = self.team(team, |t| {
                    let before = t.muted.clone();
                    t.take_prefs(&prefs);
                    (before, t.muted.clone())
                }) else { return };
                for chan in before.symmetric_difference(&now) {
                    if let Some(room) = self.room_of(team, chan) {
                        let until = if now.contains(chan) { -1 } else { 0 };
                        self.inbox.chat_state_from_network(&room, &NetChatState { muted_until: Some(until), ..Default::default() }, true);
                    }
                }
            }
            "user_change" | "user_profile_changed" => {
                let u = &e["user"];
                let id = u["id"].as_str().unwrap_or_default();
                if self.team(team, |t| t.people.contains_key(id)).unwrap_or(false) {
                    self.take_user(team, u);
                }
            }
            "user_invalidated" => {
                let u = e["user"]["id"].as_str().unwrap_or_default().to_string();
                if self.team(team, |t| t.people.contains_key(&u)).unwrap_or(false)
                    && let Err(e) = self.fetch_people(team, &[u]).await
                {
                    log::info!("slack people: {e}");
                }
            }
            "emoji_changed" => match self.read(team, "emoji.list", &[]).await {
                Ok(v) => self.take_emoji(team, &v["emoji"]),
                Err(e) => log::info!("slack emoji: {e}"),
            },
            "subteam_created" | "subteam_updated" => self.take_groups(team, &json!([e["subteam"]])),
            "subteam_self_added" | "subteam_self_removed" => {
                let on = s("type") == "subteam_self_added";
                self.team(team, |t| t.groups.get_mut(s("subteam_id")).map(|g| g.1 = on));
            }
            _ => {}
        }
    }

    async fn on_message(&self, team: &str, e: &Value) {
        let chan = e["channel"].as_str().unwrap_or_default().to_string();
        if chan.is_empty() {
            return;
        }
        match e["subtype"].as_str().unwrap_or_default() {
            "message_changed" => return self.changed_message(team, &chan, e).await,
            "message_deleted" => {
                if let (Some(room), Some(ts)) = (self.room_of(team, &chan), e["deleted_ts"].as_str()) {
                    self.gone(&room, ts);
                }
                return;
            }
            "message_replied" => return,
            _ => {}
        }
        let known = self.team(team, |t| t.chans.contains_key(&chan)).unwrap_or(false);
        let room = match self.room_of(team, &chan).filter(|_| known) {
            Some(r) => r,
            // A chat not seen yet (someone writes for the first time).
            None => match self.open_chan(team, &chan, None).await {
                Some(r) => r,
                None => return,
            },
        };
        if matches!(e["subtype"].as_str(), Some("channel_topic" | "group_topic")) {
            self.new_topic(team, &chan, e["topic"].as_str().unwrap_or_default());
        }
        self.store(team, &chan, &room, e, true).await;
        let ts = e["ts"].as_str().unwrap_or_default().to_string();
        let mine = e["user"].as_str().is_some_and(|u| self.team(team, |t| t.ws.user == u).unwrap_or(false));
        // An answer in a thread isn't the channel's last message.
        let inline = e["thread_ts"].as_str().is_none_or(|t| t == ts) || e["subtype"].as_str() == Some("thread_broadcast");
        self.team(team, |t| {
            if let Some(c) = t.chans.get_mut(&chan).filter(|c| inline && c.latest < ts) {
                c.latest = ts.clone();
                if mine {
                    c.read = ts;
                }
            }
        });
    }

    /// A message was changed: by its author, or by Slack (a link's preview came).
    async fn changed_message(&self, team: &str, chan: &str, e: &Value) {
        let Some(room) = self.room_of(team, chan) else { return };
        let m = &e["message"];
        let ts = m["ts"].as_str().unwrap_or_default();
        if m["subtype"].as_str() == Some("tombstone") {
            return self.gone(&room, ts);
        }
        if ts.is_empty() || self.inbox.event_of(&room, ts).is_none() {
            return;
        }
        if m["subtype"].as_str() == Some("huddle_thread") {
            return self.huddle_ended(team, &room, m);
        }
        let bot = m["bot_id"].is_string();
        if !bot && m["edited"]["ts"] == e["previous_message"]["edited"]["ts"] && m["text"] == e["previous_message"]["text"] {
            return;
        }
        self.know(team, text::people_shown(m)).await;
        self.edited(team, chan, &room, m);
    }

    /// A huddle that just ended says so, on a line of its own.
    fn huddle_ended(&self, team: &str, room: &str, m: &Value) {
        let end = m["room"]["date_end"].as_i64().unwrap_or(0) * 1000;
        if m["room"]["has_ended"].as_bool() != Some(true) || now_ms() - end > HUDDLE_ENDED_MS {
            return;
        }
        let who = m["user"].as_str().unwrap_or_default();
        let mine = self.team(team, |t| t.ws.user == who).unwrap_or(false);
        let (remote, sender) = (format!("{}/ended", m["ts"].as_str().unwrap_or_default()), if mine { String::new() } else { portal(team, who) });
        let content = json!({ "msgtype": "m.notice", "body": "Call ended" });
        self.inbox.add_message(NET, NewMessage { room, remote_id: &remote, remote_sender: &sender, mine, ts: end, content, status: "sent", live: false });
    }

    /// Writes a message's text again when it isn't the one here.
    fn edited(&self, team: &str, chan: &str, room: &str, m: &Value) {
        let ts = m["ts"].as_str().unwrap_or_default();
        let Some(shown) = self.shown(team, chan, m).filter(|s| s.notice.is_none()) else { return };
        let old = self
            .inbox
            .event_of(room, ts)
            .and_then(|ev| self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [ev], |r| r.get::<_, String>(0)).ok())
            .and_then(|c| serde_json::from_str::<Value>(&c).ok())
            .unwrap_or_default();
        let at = Some(api::ms(m["edited"]["ts"].as_str().unwrap_or_default())).filter(|t| *t > 0).unwrap_or_else(now_ms);
        if old["url"].is_string() {
            let caption = shown.text.rich.to_plain();
            if old["caption"].as_str().unwrap_or_default() != caption.trim() {
                self.inbox.edit_caption(room, ts, &caption, at);
            }
            return;
        }
        let new = content::text_content(&shown, thread_of(m));
        if old["body"] != new["body"] || old["formatted_body"] != new["formatted_body"] || old[content::KEY]["emojis"] != new[content::KEY]["emojis"] {
            self.inbox.edit(room, ts, new, at);
        }
    }

    /// A message deleted there, with its files.
    pub(super) fn gone(&self, room: &str, ts: &str) {
        self.inbox.redact(room, ts);
        for n in 1..20 {
            let part = format!("{ts}/{n}");
            if self.inbox.event_of(room, &part).is_none() {
                break;
            }
            self.inbox.redact(room, &part);
        }
        let ended = format!("{ts}/ended");
        if self.inbox.event_of(room, &ended).is_some() {
            self.inbox.redact(room, &ended);
        }
    }

    /// The user is no longer in a channel: it goes, as it does on Slack.
    pub(super) fn left(&self, team: &str, chan: &str) {
        self.team(team, |t| t.chans.remove(chan));
        if let Some(room) = self.room_of(team, chan) {
            self.inbox.forget_room(&room);
            self.inbox.emit("room_deleted", &room, "", NET, None);
        }
    }

    async fn member(&self, team: &str, room: &str, user: &str, here: bool) {
        let id = Inbox::user_id(NET, &portal(team, user));
        if here {
            self.know(team, vec![user.to_string()]).await;
            let p = self.person(team, user);
            self.inbox.set_member(room, &id, &p.name, &p.avatar);
        }
        let _ = self.inbox.db().execute("UPDATE member SET membership=? WHERE room_id=? AND user_id=?", rusqlite::params![if here { "join" } else { "leave" }, room, id]);
    }

    /// A chat the map doesn't have: asked from Slack (unless `given` is whole), then shown.
    pub(super) async fn open_chan(&self, team: &str, chan: &str, given: Option<&Value>) -> Option<String> {
        if chan.is_empty() {
            return None;
        }
        let info;
        let c = match given.filter(|c| c["is_im"].is_boolean() || c["name"].is_string()) {
            Some(c) => c,
            None => {
                info = match self.read(team, "conversations.info", &[("channel", chan.to_string()), ("include_num_members", "false".into())]).await {
                    Ok(v) => v["channel"].clone(),
                    Err(e) => {
                        log::info!("slack chat: {e}");
                        return None;
                    }
                };
                &info
            }
        };
        let mut new = Chan::of(c);
        if chan.starts_with('D') {
            new.kind = Kind::Dm;
        }
        if new.kind == Kind::Dm {
            self.know(team, vec![new.user.clone()]).await;
        } else if c["is_member"].as_bool() == Some(false) {
            return None;
        }
        let group = new.kind == Kind::Group;
        self.team(team, |t| {
            let old = t.chans.remove(chan);
            if let Some(o) = old {
                new.latest = o.latest;
                new.mentions = o.mentions;
                if new.read.is_empty() {
                    new.read = o.read;
                }
            }
            t.chans.insert(chan.to_string(), new);
        });
        let room = self.room(team, chan)?;
        if group {
            self.list_members(team, chan, &room).await;
        }
        self.inbox.emit("room", &room, "", NET, None);
        Some(room)
    }

    /// The people of a chat (a few hundred at most), once per start: a group of direct
    /// messages takes their names as its own.
    pub(super) async fn list_members(&self, team: &str, chan: &str, room: &str) {
        if self.team(team, |t| !t.listed.insert(chan.to_string())).unwrap_or(true) {
            return;
        }
        let v = match self.read(team, "conversations.members", &[("channel", chan.to_string()), ("limit", "200".into())]).await {
            Ok(v) => v,
            Err(e) => {
                log::info!("slack members: {e}");
                return;
            }
        };
        let me = self.team(team, |t| t.ws.user.clone()).unwrap_or_default();
        let users: Vec<String> = v["members"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|u| *u != me).map(str::to_string).collect();
        self.know(team, users.clone()).await;
        let mut names = vec![];
        for u in &users {
            let p = self.person(team, u);
            self.inbox.set_member(room, &Inbox::user_id(NET, &portal(team, u)), &p.name, &p.avatar);
            if !p.name.is_empty() {
                names.push(p.name);
            }
        }
        // Everyone was said: the others here have left, or only wrote (Slackbot).
        if v["response_metadata"]["next_cursor"].as_str().unwrap_or_default().is_empty() && !users.is_empty() {
            let here: Vec<String> = users.iter().map(|u| Inbox::user_id(NET, &portal(team, u))).collect();
            let _ = self.inbox.db().execute(
                "UPDATE member SET membership=CASE WHEN user_id IN (SELECT value FROM json_each(?2)) THEN 'join' ELSE 'leave' END WHERE room_id=?1 AND user_id<>?3",
                rusqlite::params![room, json!(here).to_string(), crate::inbox::ME],
            );
        }
        let group = self.team(team, |t| t.chans.get_mut(chan).filter(|c| c.kind == Kind::Group && !names.is_empty()).map(|c| c.name = names.join(", "))).flatten();
        if group.is_some() {
            self.room(team, chan);
        }
        self.inbox.emit("room", room, "", NET, None);
    }

    // ---- One message ----

    /// A message whose files come from another organisation: Slack gives only their ID, the rest
    /// is asked. None when there is no such file.
    async fn whole_files(&self, team: &str, m: &Value) -> Option<Value> {
        let part = |f: &Value| f["file_access"].as_str() == Some("check_file_info");
        if !m["files"].as_array()?.iter().any(part) {
            return None;
        }
        let mut whole = m.clone();
        for f in whole["files"].as_array_mut()?.iter_mut().filter(|f| part(f)).take(10) {
            let Some(id) = f["id"].as_str().map(str::to_string) else { continue };
            match self.read(team, "files.info", &[("file", id)]).await {
                Ok(v) if v["file"].is_object() => *f = v["file"].clone(),
                Ok(_) => {}
                Err(e) => log::info!("slack file: {e}"),
            }
        }
        Some(whole)
    }

    fn shown(&self, team: &str, chan: &str, m: &Value) -> Option<content::Shown> {
        self.named(team, &self.address(team, chan, m["ts"].as_str().unwrap_or_default()), |n| content::shown(m, n))
    }

    /// Reads something with the names of a workspace. `open`: the message's address.
    fn named<T>(&self, team: &str, open: &str, read: impl FnOnce(&text::Names) -> T) -> T {
        let user = |u: &str| self.person(team, u).name;
        let channel = |c: &str| self.team(team, |t| t.chans.get(c).map(|c| c.name.clone())).flatten().filter(|n| !n.is_empty());
        let group = |g: &str| self.team(team, |t| t.groups.get(g).map(|g| g.0.clone())).flatten();
        let own = |e: &str| self.own_emoji(team, e);
        read(&text::Names { user: &user, channel: &channel, group: &group, emoji: &own, open })
    }

    /// A message's address on Slack, as "Copy link" gives it.
    fn address(&self, team: &str, chan: &str, ts: &str) -> String {
        let url = self.team(team, |t| t.ws.url.clone()).unwrap_or_default();
        let place = if url.starts_with("https://") { url.trim_end_matches('/').to_string() } else { "https://app.slack.com".into() };
        format!("{place}/archives/{chan}/p{}", ts.replace('.', ""))
    }

    /// A channel's topic as the app shows it.
    pub(super) fn topic_shown(&self, team: &str, raw: &str) -> String {
        if raw.is_empty() { String::new() } else { self.named(team, "", |n| text::plain_topic(raw, n)) }
    }

    /// A channel's topic is now `raw` (Slack's markup).
    pub(super) fn new_topic(&self, team: &str, chan: &str, raw: &str) {
        if self.team(team, |t| t.chans.get_mut(chan).map(|c| c.topic = raw.to_string())).flatten().is_some() {
            self.room(team, chan);
        }
    }

    pub(super) fn reaction_key(&self, team: &str, name: &str) -> String {
        emoji::emoji_of(name).or_else(|| self.own_emoji(team, name).filter(|e| !e.starts_with("https://"))).unwrap_or_else(|| format!(":{name}:"))
    }

    /// Who wrote a message: (ID, name, picture). A bot is named by its message.
    async fn author(&self, team: &str, m: &Value) -> (String, String, String) {
        let user = m["user"].as_str().unwrap_or_default();
        let bot = m["bot_id"].as_str().unwrap_or_default();
        let alias = m["username"].as_str().filter(|n| !n.is_empty());
        if !user.is_empty() && (bot.is_empty() || alias.is_none()) {
            let p = self.person(team, user);
            return (user.to_string(), p.name, p.avatar);
        }
        let picture = |i: &Value| ["image_72", "image_48", "image_64"].iter().filter_map(|k| i[*k].as_str()).find(|u| api::is_cdn(u)).unwrap_or_default().to_string();
        let own = &m["bot_profile"];
        let (mut name, mut pic) = (alias.or(own["name"].as_str()).unwrap_or_default().to_string(), picture(&m["icons"]));
        if pic.is_empty() {
            pic = picture(&own["icons"]);
        }
        let id = match alias {
            Some(a) => format!("{}.{}", if bot.is_empty() { "B0" } else { bot }, hash8(a)),
            None => bot.to_string(),
        };
        if name.is_empty() && !bot.is_empty() {
            let known = self.person(team, bot);
            if known.name.is_empty() && !self.team(team, |t| t.unknown.contains(bot)).unwrap_or(true) {
                match self.read(team, "bots.info", &[("bot", bot.to_string())]).await {
                    Ok(v) => {
                        name = v["bot"]["name"].as_str().unwrap_or("Bot").to_string();
                        pic = picture(&v["bot"]["icons"]);
                    }
                    Err(_) => drop(self.team(team, |t| t.unknown.insert(bot.to_string()))),
                }
            } else {
                (name, pic) = (known.name, known.avatar);
            }
        }
        if !id.is_empty() {
            self.set_person(team, &id, &name, &pic);
        }
        (id, name, pic)
    }

    /// Stores a message (new, or seen again), with its reactions. `live`: it just came.
    pub(super) async fn store(&self, team: &str, chan: &str, room: &str, m: &Value, live: bool) -> Option<String> {
        let ts = m["ts"].as_str().filter(|t| api::is_ts(t))?;
        let me = self.team(team, |t| t.ws.user.clone())?;
        // Sent from here: the message shown while sending takes Slack's time.
        if let Some(ev) = self.own_echo(room, &me, m, ts) {
            self.inbox.sent(&ev, Some(ts), None);
            return Some(ev);
        }
        if m["subtype"].as_str() == Some("tombstone") {
            self.gone(room, ts);
            return None;
        }
        if let Some(ev) = self.inbox.event_of(room, ts) {
            if m["edited"].is_object() {
                self.know(team, text::people_shown(m)).await;
                self.edited(team, chan, room, m);
            }
            self.reactions(team, room, m);
            return Some(ev);
        }
        let whole = self.whole_files(team, m).await;
        let m = whole.as_ref().unwrap_or(m);
        let mut people = text::people_shown(m);
        people.extend(m["user"].as_str().map(str::to_string));
        for r in m["reactions"].as_array().into_iter().flatten() {
            people.extend(r["users"].as_array().into_iter().flatten().filter_map(Value::as_str).take(5).map(str::to_string));
        }
        self.know(team, people).await;
        let (who, name, pic) = self.author(team, m).await;
        let mine = who == me;
        let shown = self.shown(team, chan, m)?;
        if !mine && !who.is_empty() {
            self.inbox.set_member(room, &Inbox::user_id(NET, &portal(team, &who)), &name, &pic);
        }
        let thread = thread_of(m).filter(|t| *t != ts);
        let mut reply = None;
        if let Some(root) = thread {
            if live && self.inbox.event_of(room, root).is_none() {
                self.fetch_root(team, chan, room, root).await;
            }
            reply = self.inbox.event_of(room, root);
        }
        let at = api::ms(ts);
        let sender = if mine { String::new() } else { portal(team, &who) };
        let mut parts: Vec<(String, Value)> = vec![];
        if let Some(n) = &shown.notice {
            parts.push((ts.to_string(), n.clone()));
        } else if shown.files.is_empty() {
            parts.push((ts.to_string(), content::text_content(&shown, thread_of(m))));
        } else {
            for (n, f) in shown.files.iter().enumerate() {
                let remote = if n == 0 { ts.to_string() } else { format!("{ts}/{n}") };
                let mut c = self.media_content(team, chan, ts, room, f, if n == 0 { shown.text.rich.to_plain() } else { String::new() });
                content::dress(&mut c, &shown.text, thread_of(m));
                parts.push((remote, c));
            }
        }
        let direct = self.team(team, |t| t.chans.get(chan).is_some_and(|c| c.kind.direct())).unwrap_or(false);
        // Notices neither ring nor count.
        let rings = live && shown.notice.is_none() && !shown.system;
        let mut event = None;
        for (n, (remote, mut c)) in parts.into_iter().enumerate() {
            if n == 0
                && let Some(ev) = &reply
            {
                c["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
            }
            // Shown to the user only, and in no history.
            if m["is_ephemeral"].as_bool() == Some(true) {
                c[content::KEY]["only_me"] = json!(true);
            }
            let new = self.inbox.add_message(NET, NewMessage { room, remote_id: &remote, remote_sender: &sender, mine, ts: at, content: c, status: "sent", live: rings && n == 0 });
            if n == 0 {
                event = new;
            }
        }
        self.reactions(team, room, m);
        if mine {
            if let Some(root) = thread {
                self.team(team, |t| t.threads.insert(thread_key(chan, root)));
            }
        } else if !direct && shown.notice.is_none() && !shown.system
            && let Some(ev) = &event
        {
            self.for_the_user(team, chan, room, m, ev, live);
        }
        event
    }

    /// What a channel's message is to the user: one that calls them, or in a thread they
    /// follow, moves the channel up, counts and notifies; so does any in a channel followed
    /// for all; the others only show in their channel.
    fn for_the_user(&self, team: &str, chan: &str, room: &str, m: &Value, event: &str, live: bool) {
        let Some((me, my_groups, follows, notifies, read)) = self.team(team, |t| {
            let groups: HashSet<String> = t.groups.iter().filter(|(_, g)| g.1).map(|(id, _)| id.clone()).collect();
            (t.ws.user.clone(), groups, t.follows(chan), t.notifies(chan), t.chans.get(chan).map(|c| c.read.clone()).unwrap_or_default())
        }) else { return };
        let ts = m["ts"].as_str().unwrap_or_default();
        let thread = thread_of(m).filter(|t| *t != ts);
        let in_thread = thread.is_some_and(|root| self.in_my_thread(team, chan, room, root, m, &me));
        let mention = in_thread || text::calls(m, &me, &|g| my_groups.contains(g));
        if !mention && !follows {
            return;
        }
        if in_thread && live
            && let Some(root) = thread
        {
            self.team(team, |t| t.unread_threads.insert(thread_key(chan, root), ts.to_string()));
        }
        // Caught up: what Slack has as read already doesn't count.
        let unread = live && (in_thread || ts > read.as_str());
        self.inbox.server_bump(room, api::ms(ts), mention, unread);
        if unread && notifies && self.inbox.chat_choice(room, "notify") != Some(false) && self.inbox.notifies(room) {
            self.inbox.emit("notify", room, event, NET, None);
        }
    }

    /// Whether the user follows a thread: they started it, wrote in it, or subscribed to it.
    fn in_my_thread(&self, team: &str, chan: &str, room: &str, root: &str, m: &Value, me: &str) -> bool {
        let key = thread_key(chan, root);
        if self.team(team, |t| t.threads.contains(&key)).unwrap_or(false) || m["parent_user_id"].as_str() == Some(me) || self.inbox.author_of(room, root) == Some(None) {
            return true;
        }
        self.inbox
            .db()
            .query_row(
                "SELECT 1 FROM event WHERE room_id=? AND sender=? AND json_extract(content, '$.\"com.omnichat.slack\".thread')=? LIMIT 1",
                rusqlite::params![room, crate::inbox::ME, root],
                |_| Ok(()),
            )
            .is_ok()
    }

    /// The message sent from here that this one is the echo of: still being sent, or given up
    /// on (no answer in time) though Slack had taken it.
    fn own_echo(&self, room: &str, me: &str, m: &Value, ts: &str) -> Option<String> {
        if m["user"].as_str() != Some(me) {
            return None;
        }
        let files = m["files"].as_array().into_iter().flatten().filter_map(|f| f["id"].as_str());
        for id in m["client_msg_id"].as_str().into_iter().chain(files) {
            if let Some(u) = self.lock().uploads.get_mut(id) {
                u.ts = Some(ts.to_string());
            }
            let ev: Option<String> = self
                .inbox
                .db()
                .query_row(
                    "SELECT e.event_id FROM event e JOIN rs_message m ON m.event_id=e.event_id
                     WHERE e.room_id=?1 AND e.sender=?2 AND (e.status IN ('pending','failed') OR m.remote_id LIKE 'file-%') AND e.redacted=0
                       AND json_extract(e.content, '$.\"com.omnichat.slack\".sent_as')=?3",
                    rusqlite::params![room, crate::inbox::ME, id],
                    |r| r.get(0),
                )
                .ok();
            if ev.is_some() {
                return ev;
            }
        }
        None
    }

    /// A text sent before without an answer from Slack: its time there, if Slack has it.
    pub(super) async fn already_sent(&self, team: &str, chan: &str, room: &str, event: &str, id: &str, thread: Option<&str>) -> R<Option<String>> {
        let at: i64 = self.inbox.db().query_row("SELECT ts FROM event WHERE event_id=?", [event], |r| r.get(0)).unwrap_or_else(|_| now_ms());
        // This device's clock can be a little off.
        let oldest = format!("{}.000000", at / 1000 - 300);
        let page = match thread {
            None => self.history(team, chan, "", &oldest, 100).await?.0,
            Some(root) => {
                let args = [("channel", chan.to_string()), ("ts", root.to_string()), ("oldest", oldest), ("limit", REPLIES.to_string())];
                self.read(team, "conversations.replies", &args).await?["messages"].as_array().cloned().unwrap_or_default()
            }
        };
        let Some(m) = page.iter().find(|m| m["client_msg_id"].as_str() == Some(id)) else { return Ok(None) };
        self.store(team, chan, room, m, false).await;
        Ok(m["ts"].as_str().map(str::to_string))
    }

    fn reactions(&self, team: &str, room: &str, m: &Value) {
        let Some(ts) = m["ts"].as_str() else { return };
        let list = m["reactions"].as_array();
        let me = self.team(team, |t| t.ws.user.clone()).unwrap_or_default();
        let mut counts: Vec<(String, i64, bool)> = vec![];
        for r in list.into_iter().flatten() {
            let users: Vec<&str> = r["users"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let key = self.reaction_key(team, r["name"].as_str().unwrap_or_default());
            // The first ones by name; the others as a count.
            for u in users.iter().filter(|u| **u != me).take(5) {
                self.inbox.react_emoji(NET, room, ts, &portal(team, u), false, &key, true, api::ms(ts));
            }
            counts.push((key, r["count"].as_i64().unwrap_or(users.len() as i64), users.contains(&me.as_str())));
        }
        self.inbox.reaction_counts(NET, room, ts, &counts, api::ms(ts));
    }

    #[allow(clippy::too_many_arguments)]
    fn media_content(&self, team: &str, chan: &str, ts: &str, room: &str, f: &FilePart, caption: String) -> Value {
        let source = json!({ "type": NET, "team": team, "chan": chan, "ts": ts, "file": f.id, "url": f.url, "mime": f.mime, "name": f.name });
        let uri = self.inbox.media_later(room, &source);
        let mut info = json!({ "mimetype": f.mime });
        if f.size > 0 {
            info["size"] = json!(f.size);
        }
        if f.w > 0 && f.h > 0 {
            info["w"] = json!(f.w);
            info["h"] = json!(f.h);
        }
        if f.duration > 0 {
            info["duration"] = json!(f.duration);
        }
        let mut c = json!({ "msgtype": f.msgtype, "url": uri, "info": info });
        if !f.name.is_empty() {
            c["filename"] = json!(f.name);
        }
        if f.voice {
            c["org.matrix.msc3245.voice"] = json!({});
            c["org.matrix.msc1767.audio"] = json!({ "duration": f.duration });
        }
        crate::inbox::set_caption(&mut c, &caption);
        if f.voice && caption.trim().is_empty() {
            c["body"] = json!("Voice message");
        }
        c
    }

    // ---- History ----

    async fn history(&self, team: &str, chan: &str, latest: &str, oldest: &str, limit: u32) -> R<(Vec<Value>, bool)> {
        let mut args = vec![("channel", chan.to_string()), ("limit", limit.to_string()), ("ignore_replies", "true".into()), ("include_pin_count", "false".into())];
        if !latest.is_empty() {
            args.push(("latest", latest.to_string()));
        }
        if !oldest.is_empty() {
            args.push(("oldest", oldest.to_string()));
        }
        args.push(("inclusive", "false".into()));
        let v = self.read(team, "conversations.history", &args).await?;
        let mut l = v["messages"].as_array().cloned().unwrap_or_default();
        l.sort_by(|a, b| a["ts"].as_str().cmp(&b["ts"].as_str()));
        Ok((l, v["has_more"].as_bool() == Some(true)))
    }

    /// The first message of a thread, for an answer whose thread isn't here.
    async fn fetch_root(&self, team: &str, chan: &str, room: &str, root: &str) {
        let args = [("channel", chan.to_string()), ("latest", root.to_string()), ("oldest", root.to_string()), ("inclusive", "true".into()), ("limit", "1".into())];
        match self.read(team, "conversations.history", &args).await {
            Ok(v) => {
                if let Some(m) = v["messages"].as_array().into_iter().flatten().find(|m| m["ts"].as_str() == Some(root)) {
                    let m = m.clone();
                    Box::pin(self.store(team, chan, room, &m, false)).await;
                }
            }
            Err(e) => log::info!("slack thread: {e}"),
        }
    }

    /// The answers of a page's threads, where they aren't all here.
    async fn threads_of(&self, team: &str, chan: &str, room: &str, page: &[Value], live_after: &str) {
        let mut roots: Vec<(&str, &str)> = page
            .iter()
            .filter(|m| m["reply_count"].as_i64().unwrap_or(0) > 0)
            .filter_map(|m| Some((m["ts"].as_str()?, m["latest_reply"].as_str().unwrap_or_default())))
            .filter(|(_, last)| last.is_empty() || self.inbox.event_of(room, last).is_none())
            .collect();
        roots.reverse();
        for (root, _) in roots.into_iter().take(THREADS_PER_PAGE) {
            if let Err(e) = self.read_thread(team, chan, room, root, "", live_after).await {
                log::info!("slack thread: {e}");
                return;
            }
            tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(250), 0.4)).await;
        }
    }

    /// Reads a thread's answers (those after `oldest`, all of them for ""), page after page.
    async fn read_thread(&self, team: &str, chan: &str, room: &str, root: &str, oldest: &str, live_after: &str) -> R<()> {
        let mut cursor = String::new();
        for _ in 0..REPLY_PAGES {
            let mut args = vec![("channel", chan.to_string()), ("ts", root.to_string()), ("limit", REPLIES.to_string())];
            if !oldest.is_empty() {
                args.push(("oldest", oldest.to_string()));
            }
            if !cursor.is_empty() {
                args.push(("cursor", std::mem::take(&mut cursor)));
            }
            let v = self.read(team, "conversations.replies", &args).await?;
            for m in v["messages"].as_array().into_iter().flatten().filter(|m| m["ts"].as_str() != Some(root)) {
                let live = !live_after.is_empty() && m["ts"].as_str().unwrap_or_default() > live_after;
                self.store(team, chan, room, m, live).await;
            }
            cursor = v["response_metadata"]["next_cursor"].as_str().unwrap_or_default().to_string();
            if cursor.is_empty() {
                break;
            }
        }
        Ok(())
    }

    /// The threads of a chat the user is in, the last answered first: (root, last answer here).
    fn own_threads(&self, room: &str) -> Vec<(String, String)> {
        let db = self.inbox.db();
        let thread = "json_extract(e.content, '$.\"com.omnichat.slack\".thread')";
        let Ok(mut st) = db.prepare(&format!(
            "SELECT {thread} t, MAX(m.remote_id) FROM rs_message m JOIN event e ON e.event_id=m.event_id
             WHERE m.room_id=?1 AND e.ts>?2 AND e.redacted=0 AND {thread} IS NOT NULL AND m.remote_id GLOB '[0-9]*.[0-9]*' AND m.remote_id NOT LIKE '%/%'
             GROUP BY t HAVING MAX(e.sender=?3)=1 ORDER BY 2 DESC LIMIT ?4"
        )) else { return vec![] };
        st.query_map(rusqlite::params![room, now_ms() - OWN_THREADS_DAYS * 24 * 3600 * 1000, crate::inbox::ME, OWN_THREADS as i64], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|l| l.flatten().collect())
            .unwrap_or_default()
    }

    /// Answers missed in the user's own threads whose first message is older than what was
    /// missed in the channel: its history doesn't say they have news.
    async fn catch_up_threads(&self, team: &str, chan: &str, room: &str, read: &[Vec<Value>], rings: bool) {
        for (root, last) in self.own_threads(room) {
            if read.iter().flatten().any(|m| m["ts"].as_str() == Some(root.as_str())) {
                continue;
            }
            if let Err(e) = self.read_thread(team, chan, room, &root, &last, if rings { &last } else { "" }).await {
                log::info!("slack thread: {e}");
                return;
            }
            tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(250), 0.4)).await;
        }
    }

    /// The last page of a chat as it is now, when it is opened: messages changed, reacted to
    /// or deleted while the app wasn't connected.
    pub(super) async fn refresh(&self, team: &str, chan: &str, room: &str) -> R<()> {
        let (page, _) = self.history(team, chan, "", "", 40).await?;
        for m in &page {
            self.store(team, chan, room, m, false).await;
        }
        let times: HashSet<&str> = page.iter().filter_map(|m| m["ts"].as_str()).collect();
        let (Some(first), Some(last)) = (times.iter().min(), times.iter().max()) else { return Ok(()) };
        // Here between the first and the last of the page, and not in it: deleted. Answers in
        // threads and what only the user was shown are in no page.
        let here: Vec<String> = {
            let db = self.inbox.db();
            db.prepare(
                "SELECT m.remote_id FROM rs_message m JOIN event e ON e.event_id=m.event_id
                 WHERE m.room_id=?1 AND m.remote_id>?2 AND m.remote_id<?3 AND m.remote_id GLOB '[0-9]*.[0-9]*' AND m.remote_id NOT LIKE '%/%' AND e.redacted=0
                   AND COALESCE(json_extract(e.content, '$.\"com.omnichat.slack\".thread'), m.remote_id)=m.remote_id
                   AND json_extract(e.content, '$.\"com.omnichat.slack\".only_me') IS NULL",
            )
            .and_then(|mut st| st.query_map(rusqlite::params![room, first, last], |r| r.get(0)).map(|l| l.flatten().collect()))
            .unwrap_or_default()
        };
        for ts in here.iter().filter(|t| api::is_ts(t) && !times.contains(t.as_str())) {
            self.gone(room, ts);
        }
        Ok(())
    }

    /// Fetches what a chat missed since its newest message here (its last page when it has
    /// none). `rings`: what came while the app was away is new to the user, and notifies.
    pub(super) async fn fill_gap(&self, team: &str, chan: &str, room: &str, rings: bool) -> R<usize> {
        let Some(from) = self.team(team, |t| t.gaps.remove(chan)).flatten() else { return Ok(0) };
        let (read, direct, mentions) = self.team(team, |t| t.chans.get(chan).map(|c| (c.read.clone(), c.kind.direct(), c.mentions))).flatten().unwrap_or_default();
        let key = format!("slack.older.{room}");
        let mut pages: Vec<Vec<Value>> = vec![];
        let mut latest = String::new();
        let mut more = false;
        for _ in 0..if from.is_empty() { 1 } else { 3 } {
            match self.history(team, chan, &latest, &from, if from.is_empty() { 30 } else { 100 }).await {
                Ok((l, m)) => {
                    more = m;
                    latest = l.first().and_then(|m| m["ts"].as_str()).unwrap_or_default().to_string();
                    pages.push(l);
                }
                Err(e) => {
                    // Asked again when the chat is opened.
                    self.team(team, |t| t.gaps.insert(chan.to_string(), from.clone()));
                    return Err(e);
                }
            }
            if !more || latest.is_empty() {
                break;
            }
        }
        // More was missed than read here: reading up from here fills the rest.
        if from.is_empty() || more {
            self.inbox.set_setting(&key, if more { &latest } else { "" });
        }
        let day_ago = now_ms() - 24 * 3600 * 1000;
        let mut n = 0;
        for m in pages.iter().rev().flatten() {
            let ts = m["ts"].as_str().unwrap_or_default();
            let live = rings && !from.is_empty() && ts > read.as_str() && api::ms(ts) > day_ago;
            n += self.store(team, chan, room, m, live).await.is_some() as usize;
        }
        self.gap_read(team, chan, room);
        for l in &pages {
            self.threads_of(team, chan, room, l, if rings && !from.is_empty() { &read } else { "" }).await;
        }
        if !from.is_empty() {
            self.catch_up_threads(team, chan, room, &pages, rings).await;
        }
        // Slack's own count of what isn't read.
        if direct {
            let unread: i64 = self
                .inbox
                .db()
                .query_row(
                    "SELECT COUNT(*) FROM event WHERE room_id=? AND sender<>? AND ts>? AND redacted=0 AND state_key IS NULL AND json_extract(content, '$.msgtype')<>'m.notice'",
                    rusqlite::params![room, crate::inbox::ME, api::ms(&read)],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            self.inbox.unread_from_network(room, unread, None);
        } else {
            self.inbox.unread_from_network(room, mentions, Some(mentions));
            if mentions > 0 {
                let _ = self.inbox.db().execute("UPDATE room SET last_ts=MAX(last_ts, COALESCE((SELECT MAX(ts) FROM event WHERE room_id=?1), 0)) WHERE room_id=?1", [room]);
            }
        }
        self.inbox.emit("room", room, "", NET, None);
        Ok(n)
    }

    /// A chat was opened: what it missed, and who is in it.
    pub(crate) fn want_fresh(&self, room: &str, portal: &str) {
        let Some((team, chan)) = split(portal).map(|(t, c)| (t.to_string(), c.to_string())) else { return };
        self.watch(&team, &chan);
        let todo = self.team(&team, |t| (t.out.is_some() && t.chans.contains_key(&chan)) && (t.gaps.contains_key(&chan) || !t.listed.contains(&chan))).unwrap_or(false);
        if !todo {
            return;
        }
        let (me, room) = (self.clone(), room.to_string());
        tokio::spawn(async move {
            // Its first opening since the connection, with nothing missed: its last page is read
            // again, for what changed in it.
            let whole = me.team(&team, |t| !t.gaps.contains_key(&chan)).unwrap_or(false);
            let done = if whole { me.refresh(&team, &chan, &room).await } else { me.fill_gap(&team, &chan, &room, false).await.map(|_| ()) };
            if let Err(e) = done {
                log::info!("slack chat: {e}");
            }
            me.list_members(&team, &chan, &room).await;
        });
    }

    /// Scrolled up to the oldest message here: the page before it (one at a time per chat).
    pub(crate) fn want_older(&self, room: &str, portal: &str) {
        static BUSY: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
        let busy = BUSY.get_or_init(Default::default);
        let Some((team, chan)) = split(portal).map(|(t, c)| (t.to_string(), c.to_string())) else { return };
        if self.inbox.setting(&format!("slack.older.{room}")).is_some_and(|c| c.is_empty()) || !busy.lock().unwrap_or_else(|e| e.into_inner()).insert(room.to_string()) {
            return;
        }
        let (me, room) = (self.clone(), room.to_string());
        tokio::spawn(async move {
            if let Err(e) = me.load_older(&team, &chan, &room).await {
                log::warn!("slack older messages: {e}");
            }
            busy.lock().unwrap_or_else(|e| e.into_inner()).remove(&room);
        });
    }

    pub(super) async fn load_older(&self, team: &str, chan: &str, room: &str) -> R<usize> {
        let key = format!("slack.older.{room}");
        let from = self.inbox.setting(&key).filter(|c| !c.is_empty()).unwrap_or_else(|| self.edge_here(room, "MIN"));
        let (page, more) = self.history(team, chan, &from, "", 40).await?;
        for m in page.iter().rev() {
            self.store(team, chan, room, m, false).await;
        }
        self.threads_of(team, chan, room, &page, "").await;
        let next = page.first().and_then(|m| m["ts"].as_str()).filter(|_| more).unwrap_or_default();
        self.inbox.set_setting(&key, next);
        if from.is_empty() {
            self.team(team, |t| t.gaps.remove(chan));
        }
        self.inbox.emit("room", room, "", NET, None);
        Ok(page.len())
    }
}

/// The thread a message is in (its own time when it starts one).
fn thread_of(m: &Value) -> Option<&str> {
    m["thread_ts"].as_str().filter(|t| !t.is_empty())
}
