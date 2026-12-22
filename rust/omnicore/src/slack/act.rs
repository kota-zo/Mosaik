//! What the user does in a Slack chat: writing, files, edits, reactions, read marks, and
//! finding people.

use super::*;

/// The largest file sent from here (Slack's own limit is higher).
const MAX_UPLOAD: usize = 100 << 20;
/// The largest public picture (a face, an emoji).
const MAX_PICTURE: usize = 16 << 20;

/// How Slack's client calls a voice clip.
const VOICE: &str = "slack_audio";
/// The channels listed to join: pages read at most, their size, and how long they are kept.
const DIRECTORY_PAGES: usize = 10;
const DIRECTORY_PAGE: u32 = 500;
const DIRECTORY_KEPT: Duration = Duration::from_secs(300);
/// The channels shown at once.
const DIRECTORY_SHOWN: usize = 200;

/// What a message being sent answers.
#[derive(Debug, Clone, Copy, Default)]
pub struct Answer<'a> {
    /// The message answered, as Slack's time: the answer goes to its thread.
    pub to: Option<&'a str>,
    /// Shown in the channel too ("Also send to channel").
    pub in_channel: bool,
}

/// A file to send.
pub struct Outgoing<'a> {
    pub data: Vec<u8>,
    pub name: &'a str,
    pub mime: &'a str,
    /// Recorded here: a voice clip.
    pub voice: bool,
    pub caption: &'a str,
    /// The people named in the caption: (name, user ID).
    pub mentions: &'a [(String, String)],
}

impl Sl {
    /// The workspace and channel of a chat.
    fn at<'a>(&self, portal: &'a str) -> R<(&'a str, &'a str)> {
        split(portal).filter(|(t, _)| self.team(t, |t| !t.ws.token.is_empty()).unwrap_or(false)).ok_or_else(|| SlackError::LoggedOut("no workspace".into()))
    }

    /// The thread an answer to a message goes to: the message's own, or the one it starts.
    fn thread_for(&self, room: &str, remote: &str) -> String {
        let ts = base_ts(remote);
        let content = self
            .inbox
            .event_of(room, ts)
            .and_then(|ev| self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [ev], |r| r.get::<_, String>(0)).ok())
            .and_then(|c| serde_json::from_str::<Value>(&c).ok())
            .unwrap_or_default();
        content[content::KEY]["thread"].as_str().unwrap_or(ts).to_string()
    }

    /// A text as it goes out from here: its blocks, its markup, and the workspace's own emoji in
    /// it (":name:", picture). `mentions`: (name, user ID).
    fn written(&self, team: &str, text: &str, mentions: &[(String, String)]) -> (Value, String, Vec<(String, String)>) {
        let picks: Vec<(String, String)> = mentions.iter().filter_map(|(n, u)| split(u).filter(|(t, _)| *t == team).map(|(_, u)| (n.clone(), u.to_string()))).collect();
        let own = std::cell::RefCell::new(vec![]);
        let emoji = |name: &str| {
            let Some(is) = emoji::emoji_of(name).or_else(|| self.own_emoji(team, name)) else { return false };
            let shown = (format!(":{name}:"), is);
            if !own.borrow().contains(&shown) {
                own.borrow_mut().push(shown);
            }
            true
        };
        let channel = |name: &str| self.team(team, |t| t.chans.iter().find(|(_, c)| !c.kind.direct() && c.name == name).map(|(id, _)| id.clone())).flatten();
        let (blocks, markup) = text::to_blocks(text, &picks, &text::Here { emoji: &emoji, channel: &channel });
        (blocks, markup, own.into_inner())
    }

    /// Notes in a message being sent the ID its echo will carry (kept with it: the echo can come
    /// after a restart), and what only Slack has: its thread, the workspace's emoji.
    fn note_sending(&self, room: &str, event: &str, id: &str, thread: Option<&str>, emojis: &[(String, String)]) {
        let Some((_, remote, _)) = self.inbox.remote_of(event) else { return };
        self.inbox.update_content(room, &remote, |c| {
            c[content::KEY]["sent_as"] = json!(id);
            if let Some(t) = thread {
                c[content::KEY]["thread"] = json!(t);
            }
            let (own, standard): (Vec<_>, Vec<_>) = emojis.iter().cloned().partition(|(_, is)| is.starts_with("https://"));
            if !own.is_empty() {
                c[content::KEY]["emojis"] = content::emoji_list(&own);
            }
            // ":tada:" is the emoji itself, as Slack shows it (not in code).
            if let Some(body) = c["body"].as_str().filter(|b| !standard.is_empty() && !b.contains('`')).map(str::to_string) {
                c["body"] = json!(standard.iter().fold(body, |b, (name, is)| b.replace(name.as_str(), is)));
            }
            true
        });
    }

    /// What Slack took of the user: the thread they wrote in is followed, the channel's last
    /// message is theirs.
    fn note_sent(&self, team: &str, chan: &str, ts: &str, thread: Option<&str>, in_channel: bool) {
        self.team(team, |t| {
            if let Some(root) = thread {
                t.threads.insert(thread_key(chan, root));
            }
            if (thread.is_none() || in_channel)
                && let Some(c) = t.chans.get_mut(chan).filter(|c| c.latest.as_str() < ts)
            {
                c.latest = ts.to_string();
                c.read = ts.to_string();
            }
        });
    }

    /// Sends a text already shown (`event`); its time on Slack. `mentions`: (name, user ID).
    /// An answer goes to the thread of the message it answers.
    pub async fn send_text(&self, room: &str, portal: &str, event: &str, text: &str, mentions: &[(String, String)], answer: Answer<'_>) -> R<String> {
        let (team, chan) = self.at(portal)?;
        let (blocks, markup, emojis) = self.written(team, text, mentions);
        // Sent again after a failure: the same ID, so that whichever try Slack took is this one.
        let before: Option<String> = self
            .inbox
            .db()
            .query_row("SELECT json_extract(content, '$.\"com.omnichat.slack\".sent_as') FROM event WHERE event_id=?", [event], |r| r.get(0))
            .ok()
            .flatten();
        let id = before.clone().unwrap_or_else(crate::linkedin::uuid4);
        let mut args = vec![
            ("channel", chan.to_string()), ("type", "message".into()), ("client_msg_id", id.clone()), ("text", markup), ("blocks", blocks.to_string()),
            ("unfurl", "[]".into()), ("_x_reason", "webapp_message_send".into()),
        ];
        let thread = answer.to.map(|r| self.thread_for(room, r));
        if let Some(t) = &thread {
            args.push(("thread_ts", t.clone()));
            args.push(("reply_broadcast", answer.in_channel.to_string()));
        }
        if before.is_some()
            && let Some(ts) = self.already_sent(team, chan, room, event, &id, thread.as_deref()).await?
        {
            return Ok(ts);
        }
        self.note_sending(room, event, &id, thread.as_deref(), &emojis);
        let mut sent = self.write(team, "chat.postMessage", &args).await;
        // Refused for its rich text only: the same as markup.
        if matches!(&sent, Err(SlackError::Refused(c)) if blocks_refused(c)) {
            args.retain(|(k, _)| *k != "blocks");
            sent = self.write(team, "chat.postMessage", &args).await;
        }
        let ts = sent.as_ref().ok().and_then(|v| v["ts"].as_str()).unwrap_or_default().to_string();
        if api::is_ts(&ts) {
            self.inbox.sent(event, Some(&ts), None);
        }
        sent?;
        if !api::is_ts(&ts) {
            return Err(SlackError::Decode("the sent message has no time".into()));
        }
        self.note_sent(team, chan, &ts, thread.as_deref(), answer.in_channel);
        Ok(ts)
    }

    /// Sends a file with its caption, in the steps of Slack's web client: a place for it, its
    /// bytes, then the message that shares it.
    pub async fn send_file(&self, room: &str, portal: &str, event: &str, file: Outgoing<'_>, answer: Answer<'_>) -> R<String> {
        let (team, chan) = self.at(portal)?;
        let Outgoing { mut data, name, mime, voice, caption, mentions } = file;
        let (mut name, mut mime) = (name.to_string(), mime.to_string());
        if voice {
            // Slack's client names its voice clips so, whatever they are made of.
            if let Some(webm) = clip::webm(&data) {
                (data, mime) = (webm, "audio/webm; codecs=opus".into());
            }
            if !name.ends_with(".m4a") {
                name = format!("{}.m4a", name.rsplit_once('.').map_or(name.as_str(), |(n, _)| n));
            }
        }
        if data.len() > MAX_UPLOAD {
            return Err(SlackError::Refused("file_upload_size_restricted".into()));
        }
        let mut args = vec![("filename", name.clone()), ("length", data.len().to_string())];
        if voice {
            args.push(("subtype", VOICE.into()));
        }
        let slot = self.write(team, "files.getUploadURL", &args).await?;
        let (url, id) = (slot["upload_url"].as_str().unwrap_or_default().to_string(), slot["file"].as_str().unwrap_or_default().to_string());
        if id.is_empty() || !self.hosts.files(&url) {
            return Err(SlackError::Decode("no place for the file".into()));
        }
        self.upload(&url, &name, &mime, data).await?;
        self.lock().uploads.insert(id.clone(), Upload::default());
        let done = self.share(team, chan, room, event, &id, &name, voice, caption, mentions, answer).await;
        if let Ok(ts) = &done
            && api::is_ts(ts)
        {
            self.inbox.sent(event, Some(ts), None);
        }
        self.lock().uploads.remove(&id);
        done
    }

    async fn upload(&self, url: &str, name: &str, mime: &str, data: Vec<u8>) -> R<()> {
        let boundary = crate::chrome_net::form_boundary();
        let quoted: String = name.chars().filter(|c| !matches!(c, '"' | '\r' | '\n' | '\\')).collect();
        let mime = if mime.is_empty() || mime.contains(['\r', '\n']) { "application/octet-stream" } else { mime };
        let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{quoted}\"\r\nContent-Type: {mime}\r\n\r\n").into_bytes();
        body.extend_from_slice(&data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        drop(data);
        let resp = crate::chrome_net::fetch_without_cookies(self.http.post(url), &http::Method::POST, url, "https://app.slack.com/")
            .header("content-type", format!("multipart/form-data; boundary={boundary}"))
            .timeout(Duration::from_secs(600))
            .body(body)
            .send()
            .await
            .map_err(|e| SlackError::Network(api::without_url(e)))?;
        if resp.status().is_success() { Ok(()) } else { Err(SlackError::Server(resp.status().as_u16())) }
    }

    /// Shares an uploaded file in a chat; the time of its message.
    #[allow(clippy::too_many_arguments)]
    async fn share(&self, team: &str, chan: &str, room: &str, event: &str, id: &str, name: &str, voice: bool, caption: &str, mentions: &[(String, String)], answer: Answer<'_>) -> R<String> {
        let mut file = json!({ "id": id, "title": name });
        if voice {
            file["subtype"] = json!(VOICE);
        }
        self.write(team, "files.completeUpload", &[("files", json!([file]).to_string())]).await?;
        // Slack says by the socket when the file is made: shared before, it could be refused.
        for _ in 0..50 {
            // Read on its own line: a lock in the condition would be kept while waiting.
            let made = self.lock().uploads.get(id).is_none_or(|u| u.made);
            if made {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let msg_id = crate::linkedin::uuid4();
        let mut args = vec![("files", id.to_string()), ("channel", chan.to_string()), ("broadcast", (answer.to.is_some() && answer.in_channel).to_string()), ("client_msg_id", msg_id)];
        let thread = answer.to.map(|r| self.thread_for(room, r));
        if let Some(t) = &thread {
            args.push(("thread_ts", t.clone()));
        }
        let mut emojis = vec![];
        let mut plain = String::new();
        if !caption.trim().is_empty() {
            let (blocks, markup, own) = self.written(team, caption, mentions);
            (plain, emojis) = (markup, own);
            args.push(("blocks", blocks.to_string()));
        }
        self.note_sending(room, event, id, thread.as_deref(), &emojis);
        let mut sent = self.write(team, "files.share", &args).await;
        if matches!(&sent, Err(SlackError::Refused(c)) if blocks_refused(c)) {
            args.retain(|(k, _)| *k != "blocks");
            args.push(("text", plain));
            sent = self.write(team, "files.share", &args).await;
        }
        let ts = sent?["file_msg_ts"].as_str().unwrap_or_default().to_string();
        let ts = if api::is_ts(&ts) { ts } else { self.shared(team, chan, id).await };
        if api::is_ts(&ts) {
            self.note_sent(team, chan, &ts, thread.as_deref(), answer.in_channel);
        }
        Ok(ts)
    }

    /// When a file just shared was, for an answer that didn't say it: its message comes by the
    /// socket, else the file itself says it.
    async fn shared(&self, team: &str, chan: &str, id: &str) -> String {
        for n in 1..=60 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            // Read on its own line: an `if let` would keep the lock for its block.
            let shared = self.lock().uploads.get(id).and_then(|u| u.ts.clone());
            if let Some(ts) = shared {
                return ts;
            }
            if n % 10 == 0
                && let Ok(v) = self.call(team, "files.info", &[("file", id.to_string())]).await
                && let Some(ts) = shared_at(&v["file"], chan)
            {
                return ts;
            }
        }
        // Sent, its message still to come: it takes the place of this ID then.
        format!("file-{id}")
    }

    pub async fn edit(&self, portal: &str, remote: &str, text: &str, mentions: &[(String, String)]) -> R<()> {
        let (team, chan) = self.at(portal)?;
        let (blocks, markup, _) = self.written(team, text, mentions);
        self.write(team, "chat.update", &[("channel", chan.to_string()), ("ts", base_ts(remote).to_string()), ("text", markup), ("blocks", blocks.to_string())]).await.map(|_| ())
    }

    /// Deletes one of the user's messages, with its files.
    pub async fn delete(&self, room: &str, portal: &str, remote: &str) -> R<()> {
        let (team, chan) = self.at(portal)?;
        match self.write(team, "chat.delete", &[("channel", chan.to_string()), ("ts", base_ts(remote).to_string())]).await {
            Ok(_) => {}
            Err(SlackError::Refused(c)) if c == "message_not_found" => {}
            Err(e) => return Err(e),
        }
        self.gone(room, base_ts(remote));
        Ok(())
    }

    pub async fn react(&self, portal: &str, remote: &str, key: &str, add: bool) -> R<()> {
        let (team, chan) = self.at(portal)?;
        let name = match key.strip_prefix(':').and_then(|k| k.strip_suffix(':')) {
            Some(n) => n.to_string(),
            None => emoji::name_of(key).ok_or_else(|| SlackError::Refused("invalid_name".into()))?,
        };
        let method = if add { "reactions.add" } else { "reactions.remove" };
        match self.write(team, method, &[("channel", chan.to_string()), ("timestamp", base_ts(remote).to_string()), ("name", name)]).await {
            Err(SlackError::Refused(c)) if c == "already_reacted" || c == "no_reaction" => Ok(()),
            r => r.map(|_| ()),
        }
    }

    /// Marks a chat read up to a message, with its followed threads.
    pub async fn mark_read(&self, portal: &str, remote: &str) -> R<()> {
        let (team, chan) = self.at(portal)?;
        let prefix = thread_key(chan, "");
        let (upto, threads) = self
            .team(team, |t| {
                let keys: Vec<String> = t.unread_threads.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
                let threads: Vec<(String, String)> = keys.into_iter().filter_map(|k| t.unread_threads.remove(&k).map(|last| (k[prefix.len()..].to_string(), last))).collect();
                let c = t.chans.get_mut(chan)?;
                // An answer in a thread can be later than the channel's own last message.
                let upto = if api::is_ts(base_ts(remote)) { base_ts(remote).to_string().max(c.latest.clone()) } else { c.latest.clone() };
                let new = api::is_ts(&upto) && upto > c.read;
                if new {
                    c.read = upto.clone();
                    c.mentions = 0;
                }
                Some((new.then_some(upto), threads))
            })
            .flatten()
            .unwrap_or_default();
        for (root, last) in threads {
            if let Err(e) = self.call(team, "subscriptions.thread.mark", &[("channel", chan.to_string()), ("thread_ts", root), ("ts", last), ("read", "1".into())]).await {
                log::info!("slack thread read: {e}");
            }
        }
        if let Some(ts) = upto {
            self.call(team, "conversations.mark", &[("channel", chan.to_string()), ("ts", ts)]).await?;
        }
        Ok(())
    }

    /// Marks a chat unread: read up to the message before its last one.
    pub async fn mark_unread(&self, room: &str, portal: &str) -> R<()> {
        let (team, chan) = self.at(portal)?;
        let before: String = self
            .inbox
            .db()
            .query_row(
                "SELECT m.remote_id FROM rs_message m JOIN event e ON e.event_id=m.event_id
                  WHERE m.room_id=?1 AND m.remote_id GLOB '[0-9]*.[0-9]*' AND m.remote_id NOT LIKE '%/%' AND m.remote_id <
                    (SELECT MAX(m2.remote_id) FROM rs_message m2 JOIN event e2 ON e2.event_id=m2.event_id WHERE m2.room_id=?1 AND e2.sender<>?2 AND m2.remote_id GLOB '[0-9]*.[0-9]*')
                  ORDER BY m.remote_id DESC LIMIT 1",
                rusqlite::params![room, crate::inbox::ME],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| "0000000000.000000".into());
        self.team(team, |t| t.chans.get_mut(chan).map(|c| c.read = before.clone()));
        self.call(team, "conversations.mark", &[("channel", chan.to_string()), ("ts", before)]).await.map(|_| ())
    }

    /// "Typing…", by the socket.
    pub fn typing(&self, portal: &str) {
        let Some((team, chan)) = split(portal) else { return };
        let out = self.team(team, |t| t.out.clone()).flatten();
        if let Some(out) = out {
            let _ = out.send(json!({ "type": "typing", "channel": chan }).to_string());
        }
    }

    /// Mutes a chat there, or lets it sound again.
    pub async fn set_muted(&self, portal: &str, muted: bool) -> R<()> {
        let (team, chan) = self.at(portal)?;
        let prefs = json!([{ "name": "muted", "value": muted.to_string() }]).to_string();
        self.write(team, "users.prefs.setNotifications", &[("channel_ids", chan.to_string()), ("prefs", prefs), ("global", "false".into()), ("sync", "false".into())]).await?;
        self.team(team, |t| if muted { t.muted.insert(chan.to_string()) } else { t.muted.remove(chan) });
        Ok(())
    }

    pub async fn set_starred(&self, portal: &str, on: bool) -> R<()> {
        let (team, chan) = self.at(portal)?;
        match self.call(team, if on { "stars.add" } else { "stars.remove" }, &[("channel", chan.to_string())]).await {
            Err(SlackError::Refused(c)) if c == "already_starred" || c == "not_starred" => Ok(()),
            r => r.map(|_| ()),
        }
    }

    /// Closes a direct message there (it comes back with its next message).
    pub async fn close(&self, portal: &str) -> R<()> {
        let (team, chan) = self.at(portal)?;
        if self.team(team, |t| t.chans.get(chan).is_some_and(|c| c.kind.direct())).unwrap_or(false) {
            self.call(team, "conversations.close", &[("channel", chan.to_string())]).await?;
            self.team(team, |t| t.chans.remove(chan));
        }
        Ok(())
    }

    // ---- People and chats ----

    /// People of every workspace matching a text: (ID, name, picture, workspace).
    pub async fn search(&self, q: &str) -> Vec<(String, String, String, String)> {
        let teams: Vec<(String, String, String)> = {
            let i = self.lock();
            i.order.iter().filter_map(|t| i.teams.get(t)).filter(|t| !t.ws.token.is_empty()).map(|t| (t.ws.id.clone(), t.ws.name.clone(), t.ws.user.clone())).collect()
        };
        let several = teams.len() > 1;
        let mut out = vec![];
        for (team, name, me) in teams {
            let body = json!({ "query": q, "count": 24, "fuzz": 1, "filter": "NOT deactivated", "search_email": q.contains('@') });
            match self.edge(&team, "users/search", body).await {
                Ok(v) => {
                    for u in v["results"].as_array().into_iter().flatten() {
                        let Some(id) = u["id"].as_str().filter(|id| *id != me) else { continue };
                        if u["deleted"].as_bool() == Some(true) {
                            continue;
                        }
                        self.take_user(&team, u);
                        let n = name_of(u);
                        if !n.is_empty() {
                            out.push((portal(&team, id), n, avatar_of(&u["profile"]), if several { name.clone() } else { String::new() }));
                        }
                    }
                }
                Err(e) => log::info!("slack search: {e}"),
            }
        }
        out
    }

    /// Opens the direct message with one person, or with several of one workspace; its chat.
    pub async fn open_dm(&self, people: &[String]) -> R<String> {
        let mut users: Vec<&str> = vec![];
        let mut team = "";
        for (t, u) in people.iter().filter_map(|p| split(p)) {
            if !team.is_empty() && team != t {
                return Err(SlackError::Refused("users_of_two_workspaces".into()));
            }
            team = t;
            users.push(u);
        }
        if users.is_empty() {
            return Err(SlackError::Refused("user_not_found".into()));
        }
        let v = self.call(team, "conversations.open", &[("users", users.join(",")), ("return_im", "true".into())]).await?;
        let c = &v["channel"];
        let id = c["id"].as_str().ok_or_else(|| SlackError::Decode("no chat".into()))?;
        let mut given = c.clone();
        if users.len() == 1 && given["user"].is_null() {
            given["user"] = json!(users[0]);
            given["is_im"] = json!(true);
        }
        let room = self.open_chan(team, id, Some(&given)).await.ok_or_else(|| SlackError::Refused("channel_not_found".into()))?;
        let latest = c["latest"]["ts"].as_str().or(c["latest"].as_str()).unwrap_or_default();
        let newest = self.newest_here(&room);
        if api::is_ts(latest) && latest > newest.as_str() {
            self.team(team, |t| {
                if let Some(c) = t.chans.get_mut(id) {
                    c.latest = latest.to_string();
                }
            });
            self.note_gap(team, id, &room, Some(newest));
        }
        Ok(room)
    }

    pub async fn leave(&self, portal: &str) -> R<()> {
        let (team, chan) = self.at(portal)?;
        self.call(team, "conversations.leave", &[("channel", chan.to_string())]).await?;
        self.left(team, chan);
        Ok(())
    }

    pub async fn rename(&self, portal: &str, name: &str) -> R<()> {
        let (team, chan) = self.at(portal)?;
        let v = self.call(team, "conversations.rename", &[("channel", chan.to_string()), ("name", channel_name(name))]).await?;
        // Slack writes names its own way (lower case, no spaces).
        let new = v["channel"]["name"].as_str().unwrap_or(name).to_string();
        self.team(team, |t| t.chans.get_mut(chan).map(|c| c.name = new));
        self.room(team, chan);
        Ok(())
    }

    /// Changes a channel's topic ("" for none).
    pub async fn set_topic(&self, portal: &str, topic: &str) -> R<()> {
        let (team, chan) = self.at(portal)?;
        let v = self.call(team, "conversations.setTopic", &[("channel", chan.to_string()), ("topic", topic.trim().to_string())]).await?;
        let now = v["channel"]["topic"]["value"].as_str().or(v["topic"].as_str()).map(str::to_string).unwrap_or_else(|| text::escape(topic.trim()));
        self.new_topic(team, chan, &now);
        Ok(())
    }

    /// Makes a channel, the user in it; its chat.
    pub async fn create_channel(&self, team: &str, name: &str, private: bool) -> R<String> {
        let v = self.call(team, "conversations.create", &[("name", channel_name(name)), ("is_private", private.to_string()), ("team_id", team.to_string())]).await?;
        self.team(team, |t| t.directory = None);
        self.mine(team, &v["channel"]).await
    }

    /// Joins a public channel; its chat.
    pub async fn join(&self, team: &str, chan: &str) -> R<String> {
        let v = self.call(team, "conversations.join", &[("channel", chan.to_string())]).await?;
        self.mine(team, &v["channel"]).await
    }

    /// The chat of a channel the user has just come into. Its messages are read when it opens.
    async fn mine(&self, team: &str, c: &Value) -> R<String> {
        let id = c["id"].as_str().ok_or_else(|| SlackError::Decode("no channel".into()))?;
        let mut given = c.clone();
        given["is_member"] = json!(true);
        let room = self.open_chan(team, id, Some(&given)).await.ok_or_else(|| SlackError::Refused("channel_not_found".into()))?;
        let newest = self.newest_here(&room);
        self.note_gap(team, id, &room, Some(newest));
        Ok(room)
    }

    /// The public channels of a workspace matching a text, by name: {id, name, topic, members,
    /// joined, room (once joined)}.
    pub async fn channels(&self, team: &str, q: &str) -> R<Vec<Value>> {
        let kept = self.team(team, |t| t.directory.as_ref().filter(|d| d.0.elapsed() < DIRECTORY_KEPT).map(|d| d.1.clone())).flatten();
        let all = match kept {
            Some(l) => l,
            None => {
                let (mut l, mut cursor) = (vec![], String::new());
                for _ in 0..DIRECTORY_PAGES {
                    let mut args = vec![("types", "public_channel".to_string()), ("exclude_archived", "true".into()), ("limit", DIRECTORY_PAGE.to_string()), ("team_id", team.to_string())];
                    if !cursor.is_empty() {
                        args.push(("cursor", std::mem::take(&mut cursor)));
                    }
                    let v = self.call(team, "conversations.list", &args).await?;
                    l.extend(v["channels"].as_array().into_iter().flatten().map(|c| json!({ "id": c["id"], "name": c["name"], "topic": c["topic"]["value"], "purpose": c["purpose"]["value"], "members": c["num_members"] })));
                    cursor = v["response_metadata"]["next_cursor"].as_str().unwrap_or_default().to_string();
                    if cursor.is_empty() {
                        break;
                    }
                }
                l.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
                self.team(team, |t| t.directory = Some((Instant::now(), l.clone())));
                l
            }
        };
        let q = q.trim().trim_start_matches('#').to_lowercase();
        let found = all.iter().filter(|c| c["id"].is_string() && c["name"].as_str().is_some_and(|n| n.to_lowercase().contains(&q))).take(DIRECTORY_SHOWN);
        Ok(found
            .map(|c| {
                let id = c["id"].as_str().unwrap_or_default();
                let joined = self.team(team, |t| t.chans.contains_key(id)).unwrap_or(false);
                let about = [&c["topic"], &c["purpose"]].into_iter().filter_map(Value::as_str).find(|t| !t.is_empty()).unwrap_or_default();
                json!({ "id": id, "name": c["name"], "topic": self.topic_shown(team, about), "members": c["members"].as_i64().unwrap_or(0), "joined": joined,
                        "room": if joined { self.room_of(team, id).unwrap_or_default() } else { String::new() } })
            })
            .collect())
    }

    /// Adds someone to a channel, or removes them.
    pub async fn set_member(&self, portal: &str, person: &str, add: bool) -> R<()> {
        let (team, chan) = self.at(portal)?;
        let user = split(person).filter(|(t, _)| *t == team).map(|(_, u)| u.to_string()).ok_or_else(|| SlackError::Refused("user_not_found".into()))?;
        let (method, arg) = if add { ("conversations.invite", "users") } else { ("conversations.kick", "user") };
        self.call(team, method, &[("channel", chan.to_string()), (arg, user)]).await.map(|_| ())
    }

    // ---- Media ----

    async fn fetch(&self, team: &str, url: &str, html: bool) -> R<Vec<u8>> {
        let (cookie, token) = {
            let i = self.lock();
            let t = i.teams.get(team).ok_or_else(|| SlackError::LoggedOut("no workspace".into()))?;
            (i.cookie.clone(), t.ws.token.clone())
        };
        let mut url = url.to_string();
        for _ in 0..3 {
            // The token and the cookie only ever go to Slack's own file servers.
            if !self.hosts.files(&url) {
                return Err(SlackError::Refused("not_a_slack_file".into()));
            }
            let rb = crate::chrome_net::subresource(self.http.get(&url), &url, "https://app.slack.com/", crate::chrome_net::Media::of(&url));
            let resp = rb
                .header("authorization", format!("Bearer {token}"))
                .header("cookie", format!("d={cookie}"))
                .timeout(Duration::from_secs(600))
                .send()
                .await
                .map_err(|e| SlackError::Network(api::without_url(e)))?;
            let status = resp.status().as_u16();
            if (300..400).contains(&status) {
                url = resp.headers().get(wreq::header::LOCATION).and_then(|l| l.to_str().ok()).unwrap_or_default().to_string();
                continue;
            }
            if status != 200 {
                return Err(if status == 429 { SlackError::RateLimited(crate::client_id::retry_after(resp.headers())) } else { SlackError::Server(status) });
            }
            // Slack's sign-in page, in the place of the file.
            let page = resp.headers().get(wreq::header::CONTENT_TYPE).and_then(|c| c.to_str().ok()).is_some_and(|c| c.starts_with("text/html"));
            let data = crate::chrome_net::body_capped(resp, crate::chrome_net::MAX_MEDIA).await.map_err(SlackError::Network)?;
            if page && !html && data.windows(5).take(2000).any(|w| w.eq_ignore_ascii_case(b"<html")) {
                return Err(SlackError::Refused("file_not_ready".into()));
            }
            return Ok(data);
        }
        Err(SlackError::Refused("not_a_slack_file".into()))
    }

    /// Downloads a message's file; its address is asked again when the one kept fails.
    pub async fn download(&self, source: &Value) -> Result<Vec<u8>, EngineError> {
        let s = |k: &str| source[k].as_str().unwrap_or_default();
        let (team, url) = (s("team"), s("url"));
        // A web page someone shared is one; anything else that comes as one is Slack's sign-in.
        let html = s("mime") == "text/html";
        let first = if url.is_empty() { Err(SlackError::Refused("file_not_ready".into())) } else { self.fetch(team, url, html).await };
        let e = match first {
            Ok(d) => return Ok(d),
            Err(e @ (SlackError::Network(_) | SlackError::RateLimited(_))) => return Err(e.into()),
            Err(e) => e,
        };
        if s("file").is_empty() {
            return Err(e.into());
        }
        let v = self.read(team, "files.info", &[("file", s("file").to_string())]).await?;
        let f = &v["file"];
        let fresh = [&f["url_private_download"], &f["url_private"]].into_iter().filter_map(Value::as_str).find(|u| !u.is_empty()).ok_or(e)?;
        Ok(self.fetch(team, fresh, html).await?)
    }

    /// A public picture (a face, an emoji): asked for without the session.
    pub async fn fetch_cdn(&self, url: &str) -> Result<Vec<u8>, EngineError> {
        if !api::is_cdn(url) {
            return Err(EngineError::msg("media not allowed"));
        }
        let rb = crate::chrome_net::subresource(self.http.get(url), url, "https://app.slack.com/", crate::chrome_net::Media::Image);
        let resp = rb.send().await.map_err(|e| EngineError::msg(api::without_url(e)))?;
        if !resp.status().is_success() {
            return Err(EngineError::msg(format!("HTTP {}", resp.status().as_u16())));
        }
        crate::chrome_net::body_capped(resp, MAX_PICTURE).await.map_err(EngineError::msg)
    }
}

/// Whether Slack refused a message for its blocks: nothing was sent.
fn blocks_refused(code: &str) -> bool {
    code.starts_with("invalid_blocks") || code.contains("blocks_too_long") || code == "too_many_blocks"
}

/// A channel's name as Slack takes it: lower case, no spaces (its own app does the same while
/// one types).
fn channel_name(name: &str) -> String {
    name.trim().trim_start_matches('#').to_lowercase().split_whitespace().collect::<Vec<_>>().join("-")
}

/// When a file was shared in a chat, as Slack's time.
fn shared_at(file: &Value, chan: &str) -> Option<String> {
    ["private", "public"].iter().find_map(|k| file["shares"][*k][chan][0]["ts"].as_str()).filter(|t| api::is_ts(t)).map(str::to_string)
}
