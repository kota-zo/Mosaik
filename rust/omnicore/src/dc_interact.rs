//! Discord beyond messages: bots' commands typed in a chat ("/name …") and their buttons and
//! menus pressed, a server's voice channels (who is in them; joining is dc_call.rs), and
//! stickers (a server's own and Discord's packs) sent.
//!
//! Interactions go as the official client sends them: POST /interactions, a multipart body
//! with one `payload_json` part, carrying the gateway session and a nonce. Bodies are built
//! in dc_rich.rs (tested there).
//!
//! Endpoints (Discord's public developer documentation, and the official web client's use):
//!   GET  /guilds/{guild}/application-command-index    the commands usable in a server
//!   GET  /channels/{channel}/application-command-index (a DM or group DM)
//!   POST /interactions                                 a command (type 2), a component (type 3),
//!                                                      a bot's form filled in (type 5)
//!
//! A bot answering with a form sends it on the gateway (INTERACTION_MODAL_CREATE); it is kept
//! here a while and handed to the open chat as a "discord_modal" change.
//!   GET  /guilds/{guild}/stickers  ·  GET /sticker-packs
//!   POST /channels/{channel}/messages {sticker_ids}    a sticker sent

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};

use super::{Dc, R, err};
use crate::dc_rich;

/// Someone in a server's voice channel.
#[derive(Clone, Debug, Default)]
struct InVoice {
    channel: String,
    name: String,
    avatar: String,
    mute: bool,
    deaf: bool,
    video: bool,
    stream: bool,
}

/// (account slot, server) → user → where they are in voice.
fn voice_states() -> std::sync::MutexGuard<'static, HashMap<(u32, String), HashMap<String, InVoice>>> {
    static STATES: OnceLock<Mutex<HashMap<(u32, String), HashMap<String, InVoice>>>> = OnceLock::new();
    STATES.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Commands per channel, kept a while (Discord's index is large; the composer asks often).
fn command_cache() -> std::sync::MutexGuard<'static, HashMap<(u32, String), (i64, Vec<Value>)>> {
    static CACHE: OnceLock<Mutex<HashMap<(u32, String), (i64, Vec<Value>)>>> = OnceLock::new();
    CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

const COMMANDS_FOR_MS: i64 = 10 * 60 * 1000;

/// Bots' forms waiting to be filled in: (account slot, form id) → (when, the form).
fn open_modals() -> std::sync::MutexGuard<'static, HashMap<(u32, String), (i64, Value)>> {
    static MODALS: OnceLock<Mutex<HashMap<(u32, String), (i64, Value)>>> = OnceLock::new();
    MODALS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// An interaction's token lasts 15 minutes; a form older than that can't be sent.
const MODAL_FOR_MS: i64 = 15 * 60 * 1000;

fn in_voice(v: &Value) -> Option<(String, InVoice)> {
    let user = v["user_id"].as_str().or(v["member"]["user"]["id"].as_str())?.to_string();
    let channel = v["channel_id"].as_str()?.to_string();
    let u = &v["member"]["user"];
    let name = v["member"]["nick"].as_str().or(u["global_name"].as_str()).or(u["username"].as_str()).unwrap_or_default().to_string();
    let avatar = match (u["id"].as_str(), u["avatar"].as_str()) {
        (Some(id), Some(h)) => format!("https://cdn.discordapp.com/avatars/{id}/{h}.png?size=64"),
        _ => String::new(),
    };
    let b = |k: &str| v[k].as_bool().unwrap_or(false);
    Some((user, InVoice { channel, name, avatar, mute: b("self_mute") || b("mute"), deaf: b("self_deaf") || b("deaf"), video: b("self_video"), stream: b("self_stream") }))
}

/// Each voice channel of a server with who is in it: `[{id, name, kind, position,
/// category, members: [{id, name, avatar, mute, deaf, video, stream}]}]`.
fn voice_channel_list(chans: Vec<(String, String, i64, i64, String)>, states: Option<&HashMap<String, InVoice>>, names: impl Fn(&str) -> Option<String>) -> Vec<Value> {
    let mut out: Vec<Value> = chans
        .into_iter()
        .map(|(id, name, kind, position, category)| {
            let mut members: Vec<Value> = states
                .into_iter()
                .flatten()
                .filter(|(_, s)| s.channel == id)
                .map(|(u, s)| {
                    let name = if s.name.is_empty() { names(u).unwrap_or_default() } else { s.name.clone() };
                    json!({ "id": u, "name": name, "avatar": s.avatar, "mute": s.mute, "deaf": s.deaf, "video": s.video, "stream": s.stream })
                })
                .collect();
            members.sort_by(|a, b| a["name"].as_str().unwrap_or_default().to_lowercase().cmp(&b["name"].as_str().unwrap_or_default().to_lowercase()));
            json!({ "id": id, "name": name, "kind": kind, "position": position, "category": category, "members": members })
        })
        .collect();
    out.sort_by_key(|c| (c["position"].as_i64().unwrap_or(0), c["id"].as_str().unwrap_or_default().to_string()));
    out
}

impl Dc {
    // ---- Voice channels ----

    /// A server's voice states as READY or GUILD_CREATE give them (all at once).
    pub(crate) fn note_voice_states(&self, guild: &str, list: &Value) {
        let Some(list) = list.as_array() else { return };
        let states: HashMap<String, InVoice> = list.iter().filter_map(in_voice).collect();
        voice_states().insert((self.slot, guild.to_string()), states);
    }

    /// Someone joined, left or moved in a server's voice channels (VOICE_STATE_UPDATE).
    pub(crate) fn note_voice_state(&self, d: &Value) {
        let Some(guild) = d["guild_id"].as_str().filter(|g| !g.is_empty()) else { return };
        let Some(user) = d["user_id"].as_str() else { return };
        let mut all = voice_states();
        let states = all.entry((self.slot, guild.to_string())).or_default();
        match in_voice(d) {
            Some((u, mut s)) => {
                // A state without the member keeps the name known before.
                if s.name.is_empty() {
                    if let Some(old) = states.get(&u) {
                        s.name = old.name.clone();
                        s.avatar = old.avatar.clone();
                    }
                }
                states.insert(u, s);
            }
            None => {
                states.remove(user);
            }
        }
    }

    /// The voice channels of the server a channel belongs to, with who is in each.
    pub fn voice_channels(&self, channel: &str) -> R<(String, Vec<Value>)> {
        let me = self.me().unwrap_or_default();
        let (guild, chans, cats) = {
            let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            let guild = g.chans.get(channel).map(|c| c.guild.clone()).filter(|g| !g.is_empty()).ok_or_else(|| err("not a server's channel"))?;
            let cats: HashMap<String, String> = g.chans.iter().filter(|(_, c)| c.kind == 4 && c.guild == guild).map(|(id, c)| (id.clone(), c.name.clone())).collect();
            let chans: Vec<(String, String, i64, i64, String)> = g
                .chans
                .iter()
                .filter(|(id, c)| c.guild == guild && matches!(c.kind, 2 | 13) && g.can_view(id, &me))
                .map(|(id, c)| (id.clone(), c.name.clone(), c.kind, c.position, c.parent.clone()))
                .collect();
            (guild, chans, cats)
        };
        let chans = chans.into_iter().map(|(id, n, k, p, parent)| (id, n, k, p, cats.get(&parent).cloned().unwrap_or_default())).collect();
        let states = voice_states();
        let list = voice_channel_list(chans, states.get(&(self.slot, guild.clone())), |_| None);
        Ok((guild, list))
    }

    // ---- Interactions ----

    /// The main gateway's session (interactions name it).
    fn gateway_session(&self) -> R<String> {
        let resume: Value = self.inbox.setting(&self.skey("resume")).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        resume["session_id"].as_str().filter(|s| !s.is_empty()).map(String::from).ok_or_else(|| err("Discord isn't connected right now"))
    }

    fn guild_of(&self, channel: &str) -> Option<String> {
        let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
        g.chans.get(channel).map(|c| c.guild.clone()).filter(|g| !g.is_empty())
    }

    async fn interact(&self, payload: Value) -> R<()> {
        // Chrome's boundary, as discord.com's FormData gets it.
        let boundary = crate::chrome_net::form_boundary();
        let (content_type, body) = dc_rich::payload_json_form(&payload, &boundary);
        let resp = self.request(wreq::Method::POST, "/interactions", true).header("content-type", content_type).body(body).send().await.map_err(err)?;
        let status = resp.status();
        if !status.is_success() {
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            let msg = v["message"].as_str().map(String::from).unwrap_or_else(|| format!("HTTP {status}"));
            return Err(err(format!("Discord: {msg}")));
        }
        Ok(())
    }

    /// The bots' commands that can be typed in a channel (see dc_rich::command_list).
    pub async fn commands(&self, channel: &str) -> R<Vec<Value>> {
        let key = (self.slot, channel.to_string());
        let now = crate::inbox::now_ms();
        if let Some((at, list)) = command_cache().get(&key) {
            if now - at < COMMANDS_FOR_MS {
                return Ok(list.clone());
            }
        }
        let path = match self.guild_of(channel) {
            Some(g) => format!("/guilds/{g}/application-command-index"),
            None => format!("/channels/{channel}/application-command-index"),
        };
        let index = self.call(wreq::Method::GET, &path, None).await?;
        let mut list = dc_rich::command_list(&index);
        // Apps the user added to their account work everywhere.
        if let Ok(mine) = self.call(wreq::Method::GET, "/users/@me/application-command-index", None).await {
            for c in dc_rich::command_list(&mine) {
                if !list.iter().any(|x| x["id"] == c["id"]) {
                    list.push(c);
                }
            }
        }
        command_cache().insert(key, (now, list.clone()));
        Ok(list)
    }

    /// Runs a command with what was typed after its name.
    pub async fn run_command(&self, channel: &str, command: &Value, args: &str) -> R<()> {
        let options = dc_rich::command_options(command, args).map_err(err)?;
        let session = self.gateway_session()?;
        let guild = self.guild_of(channel);
        let payload = dc_rich::command_interaction(command, options, channel, guild.as_deref(), &session, &Self::nonce());
        self.interact(payload).await
    }

    /// Presses a bot's button, or picks in its menu (`values`).
    pub async fn press(&self, channel: &str, message: &str, source: &Value, component_type: i64, custom_id: &str, values: Option<&[String]>) -> R<()> {
        let app = source["app"].as_str().filter(|a| !a.is_empty()).ok_or_else(|| err("this message's bot is unknown"))?;
        let session = self.gateway_session()?;
        let guild = self.guild_of(channel);
        let flags = source["flags"].as_i64().unwrap_or(0);
        let payload = dc_rich::component_interaction(channel, guild.as_deref(), message, app, flags, &session, &Self::nonce(), component_type, custom_id, values);
        self.interact(payload).await
    }

    /// What a bot's menu of people (5), roles (6), both (7) or channels (8) offers in a
    /// channel: the server's roles and channels, the people seen in the chat.
    pub fn select_choices(&self, channel: &str, kind: i64, channel_types: &[i64]) -> Vec<Value> {
        let me = self.me().unwrap_or_default();
        let (roles, chans) = {
            let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            match g.chans.get(channel).map(|c| c.guild.clone()).filter(|g| !g.is_empty()) {
                Some(guild) => {
                    let roles: Vec<(String, String, i64)> = g
                        .guilds
                        .get(&guild)
                        .map(|gd| gd.roles.iter().filter(|(id, _)| **id != guild).map(|(id, r)| (id.clone(), r.name.clone(), r.position)).collect())
                        .unwrap_or_default();
                    let cats: HashMap<&String, &String> = g.chans.iter().filter(|(_, c)| c.kind == 4 && c.guild == guild).map(|(id, c)| (id, &c.name)).collect();
                    let chans: Vec<(String, String, i64, i64, String)> = g
                        .chans
                        .iter()
                        .filter(|(id, c)| c.guild == guild && g.can_view(id, &me))
                        .map(|(id, c)| (id.clone(), c.name.clone(), c.kind, c.position, cats.get(&c.parent).map(|s| s.to_string()).unwrap_or_default()))
                        .collect();
                    (roles, chans)
                }
                None => (vec![], vec![]),
            }
        };
        // People: those the chat has seen (members are stored as "@discord_<id>:…").
        let users: Vec<(String, String)> = match self.room_of_channel(channel) {
            Some(room) => {
                let prefix = crate::inbox::Inbox::user_id(super::NET, "");
                let prefix = prefix.split(':').next().unwrap_or_default().to_string();
                let rows: Vec<(String, String)> = {
                    let db = self.inbox.db();
                    db.prepare("SELECT user_id, displayname FROM member WHERE room_id=? AND membership='join'")
                        .and_then(|mut st| {
                            st.query_map([&room], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1).unwrap_or_default())))
                                .map(|rows| rows.flatten().collect::<Vec<_>>())
                        })
                        .unwrap_or_default()
                };
                rows.into_iter()
                    .filter_map(|(uid, name)| Some((uid.strip_prefix(&prefix)?.split(':').next()?.to_string(), name)))
                    .filter(|(id, _)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
                    .collect()
            }
            None => vec![],
        };
        dc_rich::select_choices(kind, channel_types, &users, &roles, &chans)
    }

    // ---- Bots' forms ----

    /// A form a bot opened (INTERACTION_MODAL_CREATE): kept, and shown in its chat.
    pub(crate) fn on_modal(&self, d: &Value) {
        let Some(modal) = dc_rich::modal_of(d) else { return };
        let channel = modal["channel"].as_str().unwrap_or_default().to_string();
        let Some(room) = self.room_of_channel(&channel) else { return };
        let id = modal["id"].as_str().unwrap_or_default().to_string();
        let now = crate::inbox::now_ms();
        {
            let mut all = open_modals();
            all.retain(|_, (at, _)| now - *at < MODAL_FOR_MS);
            all.insert((self.slot, id), (now, modal.clone()));
        }
        self.inbox.emit("discord_modal", &room, "", super::NET, Some(modal));
    }

    /// Sends a form filled in (`values`: custom_id → text).
    pub async fn submit_modal(&self, channel: &str, modal_id: &str, values: &Value) -> R<()> {
        let modal = {
            let all = open_modals();
            match all.get(&(self.slot, modal_id.to_string())) {
                Some((at, m)) if crate::inbox::now_ms() - *at < MODAL_FOR_MS => m.clone(),
                _ => return Err(err("this form has expired; run the command again")),
            }
        };
        if modal["channel"].as_str() != Some(channel) {
            return Err(err("this form is from another chat"));
        }
        let session = self.gateway_session()?;
        let guild = self.guild_of(channel);
        let payload = dc_rich::modal_submit(&modal, values, guild.as_deref(), &session, &Self::nonce()).map_err(err)?;
        self.interact(payload).await?;
        open_modals().remove(&(self.slot, modal_id.to_string()));
        Ok(())
    }

    // ---- Stickers ----

    /// Stickers that can be sent in a channel: its server's, then Discord's own packs.
    /// `[{id, name, format, url, pack}]`.
    pub async fn stickers(&self, channel: &str) -> R<Vec<Value>> {
        let mut out = vec![];
        let item = |s: &Value, pack: &str| {
            let id = s["id"].as_str()?;
            let format = s["format_type"].as_i64().unwrap_or(1);
            let url = match format {
                3 => format!("https://cdn.discordapp.com/stickers/{id}.json"),
                4 => format!("https://media.discordapp.net/stickers/{id}.gif?size=160"),
                _ => format!("https://media.discordapp.net/stickers/{id}.webp?size=160"),
            };
            (s["available"].as_bool() != Some(false)).then(|| json!({ "id": id, "name": s["name"], "format": format, "url": url, "pack": pack }))
        };
        if let Some(g) = self.guild_of(channel) {
            let list = self.call(wreq::Method::GET, &format!("/guilds/{g}/stickers"), None).await.unwrap_or(Value::Null);
            out.extend(list.as_array().into_iter().flatten().filter_map(|s| item(s, "")));
        }
        let packs = self.call(wreq::Method::GET, "/sticker-packs", None).await.unwrap_or(Value::Null);
        for p in packs["sticker_packs"].as_array().into_iter().flatten() {
            let name = p["name"].as_str().unwrap_or_default();
            out.extend(p["stickers"].as_array().into_iter().flatten().filter_map(|s| item(s, name)));
        }
        Ok(out)
    }

    pub async fn send_sticker(&self, channel: &str, sticker: &str) -> R<String> {
        if sticker.is_empty() || !sticker.bytes().all(|b| b.is_ascii_digit()) {
            return Err(err("not a sticker"));
        }
        let body = json!({ "content": "", "nonce": Self::nonce(), "tts": false, "flags": 0, "sticker_ids": [sticker] });
        let v = self.call(wreq::Method::POST, &format!("/channels/{channel}/messages"), Some(body)).await?;
        Ok(v["id"].as_str().unwrap_or_default().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_is_in_voice() {
        let states: HashMap<String, InVoice> = [
            json!({ "user_id": "1", "channel_id": "50", "self_mute": true, "member": { "nick": "Zed", "user": { "id": "1", "username": "z", "avatar": "abc" } } }),
            json!({ "user_id": "2", "channel_id": "50", "member": { "user": { "id": "2", "global_name": "Amy" } } }),
            json!({ "user_id": "3", "channel_id": "51", "self_stream": true }),
            json!({ "user_id": "4", "channel_id": null }),
        ]
        .iter()
        .filter_map(in_voice)
        .collect();
        assert_eq!(states.len(), 3);
        let chans = vec![("51".to_string(), "Gaming".to_string(), 2, 2, "Voice".to_string()), ("50".to_string(), "Lounge".to_string(), 2, 1, String::new())];
        let list = voice_channel_list(chans, Some(&states), |u| (u == "3").then(|| "Kim".to_string()));
        assert_eq!(list[0]["name"], "Lounge");
        assert_eq!(list[0]["members"][0]["name"], "Amy");
        assert_eq!(list[0]["members"][1], json!({ "id": "1", "name": "Zed", "avatar": "https://cdn.discordapp.com/avatars/1/abc.png?size=64", "mute": true, "deaf": false, "video": false, "stream": false }));
        assert_eq!(list[1]["members"][0]["name"], "Kim");
        assert_eq!(list[1]["members"][0]["stream"], true);
        assert_eq!(list[1]["category"], "Voice");
    }
}
