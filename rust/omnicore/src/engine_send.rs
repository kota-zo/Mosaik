// Sending files, voice notes, stickers, GIFs and places: the message shows at once from a
// local copy, then the network takes it.

use std::path::Path;

use rusqlite::params;
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::wa::Outgoing;

type R<T> = Result<T, EngineError>;

// Never silently downgrade a disappearing attachment to a permanent upload.
fn supports_ephemeral_upload(network: &str) -> bool {
    matches!(network, "whatsapp" | "telegram" | "signal" | "snapchat")
}

#[uniffi::export]
impl Engine {
    pub fn send_file(&self, room_id: String, path: String, caption: String) -> R<String> {
        self.send_file_as(&room_id, &path, &caption, Value::Null)
    }

    /// Sends a file as the answer to a message (`reply_to`: its event ID, "" for none), in the
    /// chats whose caps say `reply_media` (Slack: the file goes to the message's thread).
    /// `mentions_json`: the members named "@Name" in the caption, `[{user_id, name}]`.
    /// `in_channel`: also shown in the channel itself (caps `reply_in_channel`).
    pub fn send_file_reply(&self, room_id: String, path: String, caption: String, reply_to: String, mentions_json: String, in_channel: bool) -> R<String> {
        let extra = self.sk_answer(&room_id, &caption, &reply_to, &mentions_json, in_channel)?;
        self.send_file_as(&room_id, &path, &caption, extra)
    }

    pub fn send_voice(&self, room_id: String, path: String, duration_ms: i64, waveform_json: String) -> R<String> {
        self.send_voice_as(&room_id, &path, duration_ms, &waveform_json, Value::Null)
    }

    /// Sends a voice note as the answer to a message, in the chats whose caps say `reply_media`
    /// (see `send_file_reply`).
    pub fn send_voice_reply(&self, room_id: String, path: String, duration_ms: i64, waveform_json: String, reply_to: String, in_channel: bool) -> R<String> {
        let extra = self.sk_answer(&room_id, "", &reply_to, "", in_channel)?;
        self.send_voice_as(&room_id, &path, duration_ms, &waveform_json, extra)
    }

    pub fn send_sticker(&self, room_id: String, path: String) -> R<String> {
        let content = json!({ "msgtype": "m.image", "type": "m.sticker", "body": "Sticker" });
        self.send_upload(&room_id, &path, content, Outgoing::Sticker, "")
    }

    /// The network's own theme of a chat (`{name, image, colors}`), "" when it has none.
    pub fn chat_theme(&self, room_id: String) -> String {
        self.inbox.setting(&format!("theme.{room_id}")).unwrap_or_default()
    }

    /// The figures of the chats the user counts, over the last `days` days:
    /// `{days: [{day, in, out}], hours: [24 counts of received], networks: [{network, in, out}],
    ///   chats: [{room, in, out}], answer_ms (median time to answer), answered, waiting}`.
    /// `filter_json` says what counts (all optional): `{skip_networks: [network],
    /// skip_accounts: [{network, login}], skip_rooms: [room], only_rooms: [room] (a folder),
    /// groups: bool (default false: one-to-one chats only), archived: bool (default true)}`.
    /// Message requests and server channels never count.
    /// Premium only, checked here.
    pub fn activity_stats(&self, days: u32, filter_json: String) -> R<String> {
        if !crate::premium::premium(&self.dir) {
            return Err(EngineError::msg("premium feature"));
        }
        const DAY: i64 = 86_400_000;
        let now = crate::inbox::now_ms();
        let from = now - days as i64 * DAY;
        let filter = StatsFilter::parse(&filter_json);
        let rows: Vec<(String, String, bool, String, i64, i64)> = {
            let db = self.inbox.db();
            let mut st = db.prepare(
                // Days and hours in the phone's own time.
                "SELECT e.room_id, r.network, r.login_id, r.is_dm, r.tags, e.sender, e.ts,
                        CAST(strftime('%s', e.ts/1000, 'unixepoch', 'localtime') AS INTEGER)*1000
                 FROM event e JOIN room r USING (room_id)
                 WHERE e.type='m.room.message' AND e.redacted=0 AND e.ts>=?1 AND r.is_request=0
                   AND r.kind='chat' AND r.parent='' AND (r.is_dm=1 OR ?2)
                 ORDER BY e.room_id, e.ts",
            )?;
            
            st
                .query_map(params![from, filter.groups], |r| {
                    let (room, network, login, is_dm, tags): (String, String, String, bool, String) =
                        (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
                    Ok((room, network, login, is_dm, tags, r.get::<_, String>(5)?, r.get::<_, i64>(6)?, r.get::<_, i64>(7)?))
                })?
                .flatten()
                .filter(|(room, network, login, is_dm, tags, ..)| filter.counts(room, network, login, *is_dm, tags) && !self.inbox.private.has(room))
                .map(|(room, network, _, is_dm, _, sender, ts, local)| (room, network, is_dm, sender, ts, local))
                .collect()
        };
        let (mut per_day, mut per_net, mut per_chat) = (
            std::collections::BTreeMap::<i64, (u32, u32)>::new(),
            std::collections::BTreeMap::<String, (u32, u32)>::new(),
            std::collections::HashMap::<String, (u32, u32)>::new(),
        );
        let mut hours = [0u32; 24];
        let mut answers: Vec<i64> = vec![];
        let mut waiting = 0u32;
        let mut asked: Option<(String, i64)> = None;
        for (room, network, is_dm, sender, ts, local) in rows {
            let mine = sender == crate::inbox::ME;
            if asked.as_ref().is_some_and(|(r, _)| *r != room) {
                asked = None;
                waiting += 1;
            }
            let add = |c: &mut (u32, u32)| if mine { c.1 += 1 } else { c.0 += 1 };
            add(per_day.entry(local / DAY).or_default());
            add(per_net.entry(network).or_default());
            add(per_chat.entry(room.clone()).or_default());
            if mine {
                if let Some((_, since)) = asked.take() {
                    answers.push(ts - since);
                }
            } else {
                hours[((local / 3_600_000) % 24) as usize] += 1;
                // Time to answer and waiting people: one-to-one chats only (a group isn't asking you).
                if asked.is_none() && is_dm {
                    asked = Some((room, ts));
                }
            }
        }
        if asked.is_some() {
            waiting += 1;
        }
        answers.sort_unstable();
        let mut chats: Vec<_> = per_chat.into_iter().collect();
        chats.sort_by_key(|(_, c)| std::cmp::Reverse(c.0 + c.1));
        chats.truncate(10);
        Ok(json!({
            "days": per_day.iter().map(|(d, c)| json!({ "day": d, "in": c.0, "out": c.1 })).collect::<Vec<_>>(),
            "hours": hours,
            "networks": per_net.iter().map(|(n, c)| json!({ "network": n, "in": c.0, "out": c.1 })).collect::<Vec<_>>(),
            "chats": chats.iter().map(|(r, c)| json!({ "room": r, "in": c.0, "out": c.1 })).collect::<Vec<_>>(),
            "answer_ms": answers.get(answers.len() / 2).copied().unwrap_or(0),
            "answered": answers.len(),
            "waiting": waiting,
        })
        .to_string())
    }

    /// The latest stickers seen or sent, each once, for the sticker tray: `[{url, mime, network, mine}]`.
    pub fn recent_stickers(&self, limit: u32) -> R<String> {
        let rows: Vec<(String, String, String, String)> = {
            let db = self.inbox.db();
            let mut st = db.prepare(
                "SELECT e.sender, e.content, r.network, COALESCE(m.source, '') FROM event e JOIN room r USING (room_id)
                 LEFT JOIN rs_media m ON m.uri = json_extract(e.content, '$.url')
                 WHERE e.type='m.room.message' AND e.redacted=0 AND e.content LIKE '%\"m.sticker\"%' AND r.is_request=0
                 ORDER BY e.ts DESC LIMIT 600",
            )?;
            
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.flatten().collect()
        };
        let mut seen = std::collections::HashSet::new();
        let mut out: Vec<Value> = Vec::new();
        for (sender, content, network, source) in rows {
            let c: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
            let Some(url) = c["url"].as_str().filter(|u| !u.is_empty()) else { continue };
            let src: Value = serde_json::from_str(&source).unwrap_or(Value::Null);
            // The same sticker sent again has another address here, but the same file there.
            let same = ["sha", "snap_bolt", "url"].iter().find_map(|k| src[*k].as_str().filter(|s| !s.is_empty())).unwrap_or(url).to_string();
            if !seen.insert(same) {
                continue;
            }
            out.push(json!({ "url": url, "mime": c["info"]["mimetype"], "network": network, "mine": sender == crate::inbox::ME }));
            if out.len() >= limit.clamp(1, 300) as usize {
                break;
            }
        }
        Ok(Value::Array(out).to_string())
    }

    pub fn send_gif(&self, room_id: String, path: String, duration_ms: i64) -> R<String> {
        let content = json!({ "msgtype": "m.video", "body": "GIF", "info": { "duration": duration_ms, "fi.mau.gif": true } });
        self.send_upload(&room_id, &path, content, Outgoing::Video { secs: (duration_ms / 1000).max(1) as u32, gif: true }, "")
    }

    /// Sends an ephemeral Snapchat Snap (photo or video) via native Bolt upload.
    /// `duration_secs`: `0` = unlimited / no timer, `1..=10` = timer in seconds.
    pub fn send_snap(&self, room_id: String, path: String, duration_secs: u32) -> R<String> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network != crate::snap::NET {
            return Err(EngineError::msg("Snaps are only supported on Snapchat."));
        }
        let data = std::fs::read(&path).map_err(|e| {
            log::warn!("can't read the file: {e}");
            EngineError::msg("Can't read the file.")
        })?;
        let name = file_name(&path);
        let mime = mime_of(&name);
        let is_video = mime.starts_with("video/");
        let (w, h) = if is_video { (0, 0) } else { image_size(&data).unwrap_or((0, 0)) };
        let duration_ms = if duration_secs > 0 { u64::from(duration_secs.clamp(1, 10)) * 1000 } else { 0 };
        let mut content = json!({
            "msgtype": if is_video { "m.video" } else { "m.image" },
            "body": "Snap",
            "com.omnichat.view_once": "sent",
            "com.omnichat.snap": {
                "kind": if is_video { "video" } else { "photo" },
                "has_audio": is_video,
                "saved": false,
                "viewable": false,
                "opened": false,
                "duration_ms": duration_ms,
                // The timer chosen: 0 = no time limit (∞), as Snapchat shows it.
                "timer_secs": if duration_secs > 0 { duration_secs.clamp(1, 10) } else { 0 },
            },
            "info": { "mimetype": mime, "size": data.len() },
        });
        if w > 0 && h > 0 {
            content["info"]["w"] = json!(w);
            content["info"]["h"] = json!(h);
        }
        if let Ok((uri, _)) = self.inbox.clone().save_media("", &data, &mime, &name) {
            content["url"] = json!(uri);
        }
        let event = self.pending(&network, &room_id, content)?;
        let snap = self.snap_of(&room_id);
        let inbox = self.inbox.clone();
        let ev = event.clone();
        let kind = crate::snap::MediaKind::Snap {
            is_video,
            has_audio: is_video,
            duration_secs,
            duration_ms,
            width: w,
            height: h,
        };
        self.rt.spawn(async move {
            match snap.send_media_kind(&portal, &data, kind).await {
                Ok(id) => inbox.sent(&ev, Some(&id), None),
                Err(e) => {
                    log::warn!("snapchat snap send failed: {e}");
                    inbox.sent(&ev, None, Some(&e));
                }
            }
        });
        Ok(event)
    }

    pub fn send_location(&self, room_id: String, lat: f64, lon: f64, name: String) -> R<String> {
        let (network, _, portal) = self.portal(&room_id)?;
        let content = json!({
            "msgtype": "m.location", "body": if name.is_empty() { "Location".to_string() } else { name.clone() },
            "geo_uri": format!("geo:{lat},{lon}"),
        });
        let event = self.pending(&network, &room_id, content)?;
        match network.as_str() {
            "whatsapp" => {
                let wa = self.wa_of(&room_id);
                let inbox = self.inbox.clone();
                let ev = event.clone();
                self.rt.spawn(async move {
                    match wa.send_location(&portal, lat, lon, &name).await {
                        Ok(id) => inbox.sent(&ev, Some(&id), None),
                        Err(e) => inbox.sent(&ev, None, Some(&e.to_string())),
                    }
                });
            }
            // Telegram: its own location (a venue when named), as its apps share one.
            "telegram" => {
                let (tg, inbox, ev) = (self.tg_of(&room_id), self.inbox.clone(), event.clone());
                self.rt.spawn(async move {
                    match tg.send_location(&portal, lat, lon, &name).await {
                        Ok(id) => inbox.sent(&ev, Some(&id), None),
                        Err(e) => inbox.sent(&ev, None, Some(&e.to_string())),
                    }
                });
            }
            // Networks without places of their own get a map link, as their apps show a shared place.
            "instagram" | "discord" | "snapchat" | "signal" => {
                let link = if name.is_empty() { format!("https://maps.google.com/?q={lat},{lon}") } else { format!("{name}\nhttps://maps.google.com/?q={lat},{lon}") };
                let inbox = self.inbox.clone();
                let ev = event.clone();
                let (ig, dc, snap, sg) = (self.ig_of(&room_id), self.dc_of(&room_id), self.snap_of(&room_id), self.sg_of(&room_id));
                let net = network.clone();
                self.rt.spawn(async move {
                    let res: Result<String, String> = match net.as_str() {
                        "instagram" => ig.send_text(&portal, &link, None).await.map_err(|e| e.to_string()),
                        "snapchat" => snap.send_text(&portal, &link, None).await,
                        "signal" => sg.send_text(&portal, &link, None).await,
                        _ => dc.send_text(&portal, &link, None).await.map_err(|e| e.to_string()),
                    };
                    match res {
                        Ok(id) => inbox.sent(&ev, Some(&id), None),
                        Err(e) => inbox.sent(&ev, None, Some(&e)),
                    }
                });
            }
            "slack" => {
                let link = if name.is_empty() { format!("https://maps.google.com/?q={lat},{lon}") } else { format!("{name}\nhttps://maps.google.com/?q={lat},{lon}") };
                self.sk_dispatch_text(&room_id, &event, portal, link, None);
            }
            _ => self.inbox.clone().sent(&event, None, Some("network not available")),
        }
        Ok(event)
    }
}

#[uniffi::export]
impl Engine {
    /// Shares a live location for `minutes` (Telegram; WhatsApp shares one only from the phone
    /// it runs on, not from a linked device). Returns its event ID; [Engine::move_live_location]
    /// moves it, [Engine::stop_live_location] ends it.
    pub fn send_live_location(&self, room_id: String, lat: f64, lon: f64, minutes: u32) -> R<String> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network == "whatsapp" {
            return Err(EngineError::msg("WhatsApp shares a live location only from the phone it runs on."));
        }
        if network != crate::tg::NET {
            return Err(EngineError::msg("Not available on this network."));
        }
        let secs = (minutes.clamp(1, 1440) * 60) as i32;
        let content = json!({
            "msgtype": "m.location", "body": "Live location", "geo_uri": format!("geo:{lat},{lon}"),
            "com.omnichat.live_location": { "seq": 1, "until": crate::inbox::now_ms() + secs as i64 * 1000, "mine": true },
        });
        let event = self.pending(&network, &room_id, content)?;
        let (tg, inbox, ev) = (self.tg_of(&room_id), self.inbox.clone(), event.clone());
        self.rt.spawn(async move {
            match tg.send_live_location(&portal, lat, lon, secs).await {
                Ok(id) => inbox.sent(&ev, Some(&id), None),
                Err(e) => inbox.sent(&ev, None, Some(&e.to_string())),
            }
        });
        Ok(event)
    }

    /// A newer position of a live location shared here.
    pub fn move_live_location(&self, room_id: String, event_id: String, lat: f64, lon: f64) -> R<()> {
        self.live_location_change(room_id, event_id, lat, lon, false)
    }

    /// Ends a live location shared here (where it last was).
    pub fn stop_live_location(&self, room_id: String, event_id: String) -> R<()> {
        let content: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&event_id], |r| r.get(0))?;
        let c: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
        let geo = c["geo_uri"].as_str().unwrap_or("geo:0,0").trim_start_matches("geo:").to_string();
        let mut it = geo.split(',').map(|x| x.parse::<f64>().unwrap_or(0.0));
        let (lat, lon) = (it.next().unwrap_or(0.0), it.next().unwrap_or(0.0));
        self.live_location_change(room_id, event_id, lat, lon, true)
    }
}

impl Engine {
    /// The message shown while it is sent, stored before anything goes to the network: one that
    /// can't be stored is not sent (it would leave no trace here, and sending it again would
    /// send it twice).
    pub(crate) fn pending(&self, network: &str, room: &str, content: Value) -> R<String> {
        let event = self.inbox.add_pending(network, room, content);
        if event.is_empty() {
            return Err(EngineError::msg("The message couldn't be saved on this device, so it wasn't sent."));
        }
        Ok(event)
    }

    fn live_location_change(&self, room_id: String, event_id: String, lat: f64, lon: f64, stop: bool) -> R<()> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network != crate::tg::NET {
            return Err(EngineError::msg("Not available on this network."));
        }
        let (_, remote, _) = self.inbox.remote_of(&event_id).ok_or_else(|| EngineError::msg("message not found"))?;
        let id: i32 = remote.parse().map_err(|_| EngineError::msg("not sent yet"))?;
        // Telegram first: the chat shows the share moved or ended only once Telegram took it
        // (a stop that failed stays a share still going, to be stopped again).
        let tg = self.tg_of(&room_id);
        self.rt.block_on(async move { tg.move_live_location(&portal, id, lat, lon, stop).await })?;
        self.inbox.update_content(&room_id, &remote, |c| {
            if c.get("com.omnichat.live_location").is_none() {
                return false;
            }
            c["geo_uri"] = json!(format!("geo:{lat},{lon}"));
            let seq = c["com.omnichat.live_location"]["seq"].as_i64().unwrap_or(0) + 1;
            c["com.omnichat.live_location"]["seq"] = json!(seq);
            if stop {
                c["com.omnichat.live_location"]["until"] = json!(crate::inbox::now_ms());
            }
            true
        });
        Ok(())
    }
}

/// What the statistics count: the user leaves out what isn't work (a personal network, one
/// account, a chat), or keeps to one folder.
#[derive(Debug, Default)]
struct StatsFilter {
    skip_networks: std::collections::HashSet<String>,
    skip_accounts: std::collections::HashSet<(String, String)>,
    skip_rooms: std::collections::HashSet<String>,
    only_rooms: Option<std::collections::HashSet<String>>,
    groups: bool,
    archived: bool,
}

impl StatsFilter {
    /// Anything missing or unreadable keeps its default: every account, one-to-one chats, archived ones too.
    fn parse(json: &str) -> Self {
        let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
        let strings = |k: &str| -> std::collections::HashSet<String> {
            v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default()
        };
        let only = strings("only_rooms");
        StatsFilter {
            skip_networks: strings("skip_networks"),
            skip_accounts: v["skip_accounts"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| Some((x["network"].as_str()?.to_owned(), x["login"].as_str()?.to_owned())))
                        .collect()
                })
                .unwrap_or_default(),
            skip_rooms: strings("skip_rooms"),
            // A folder with no chat counts nothing, unlike no folder at all.
            only_rooms: v["only_rooms"].is_array().then_some(only),
            groups: v["groups"].as_bool().unwrap_or(false),
            archived: v["archived"].as_bool().unwrap_or(true),
        }
    }

    fn counts(&self, room: &str, network: &str, login: &str, is_dm: bool, tags: &str) -> bool {
        if !is_dm && !self.groups {
            return false;
        }
        if self.skip_networks.contains(network) || self.skip_rooms.contains(room) {
            return false;
        }
        if self.skip_accounts.contains(&(network.to_owned(), login.to_owned())) {
            return false;
        }
        if self.only_rooms.as_ref().is_some_and(|only| !only.contains(room)) {
            return false;
        }
        !(!self.archived && tags.contains(crate::engine::TAG_ARCHIVED))
    }
}

impl Engine {
    /// `extra`: fields added to the message's content (what it answers).
    fn send_file_as(&self, room_id: &str, path: &str, caption: &str, extra: Value) -> R<String> {
        let name = file_name(path);
        let mime = mime_of(&name);
        let (msgtype, out) = if mime.starts_with("image/") && mime != "image/gif" {
            ("m.image", Outgoing::Image { w: 0, h: 0 })
        } else if mime.starts_with("video/") || mime == "image/gif" {
            ("m.video", Outgoing::Video { secs: 0, gif: mime == "image/gif" })
        } else if mime.starts_with("audio/") {
            ("m.audio", Outgoing::Audio { secs: 0, voice: false, waveform: vec![] })
        } else {
            ("m.file", Outgoing::Document { name: name.clone() })
        };
        let body = if caption.is_empty() { name.clone() } else { caption.to_string() };
        let mut content = json!({ "msgtype": msgtype, "body": body, "filename": name });
        crate::engine::merge_caps(&mut content, if extra.is_object() { extra } else { json!({}) });
        self.send_upload(room_id, path, content, out, caption)
    }

    fn send_voice_as(&self, room_id: &str, path: &str, duration_ms: i64, waveform_json: &str, extra: Value) -> R<String> {
        // The app's waveform: values 0..1024 (as Matrix); WhatsApp wants 64 values 0..100.
        let wave: Vec<i64> = serde_json::from_str(waveform_json).unwrap_or_default();
        let mut content = json!({
            "msgtype": "m.audio", "body": "Voice message",
            "org.matrix.msc3245.voice": {},
            "org.matrix.msc1767.audio": { "duration": duration_ms, "waveform": wave },
            "info": { "duration": duration_ms },
        });
        crate::engine::merge_caps(&mut content, if extra.is_object() { extra } else { json!({}) });
        let out = Outgoing::Audio { secs: (duration_ms / 1000).max(1) as u32, voice: true, waveform: wa_waveform(&wave) };
        self.send_upload(room_id, path, content, out, "")
    }

    fn send_upload(&self, room_id: &str, path: &str, content: Value, out: Outgoing, caption: &str) -> R<String> {
        self.send_upload_with(room_id, path, content, out, caption, false)
    }

    pub(crate) fn send_upload_with(&self, room_id: &str, path: &str, mut content: Value, out: Outgoing, caption: &str, view_once: bool) -> R<String> {
        let (network, _, portal) = self.portal(room_id)?;
        // View once where the network has it; elsewhere it would arrive as an ordinary photo.
        if view_once && !supports_ephemeral_upload(&network) {
            return Err(EngineError::msg("View-once media can't be sent on this network: nothing was sent."));
        }
        // The caption as this network takes it (links written out where it has no hidden ones).
        let caption_wire = crate::engine::text_for_network(&network, caption.to_string());
        let caption = caption_wire.as_str();
        let unreadable = |e: std::io::Error| {
            log::warn!("can't read the file: {e}");
            EngineError::msg("Can't read the file.")
        };
        // Telegram uploads from the file itself, part by part (grammers' upload_file): it is
        // never read whole into memory here (videos can be large).
        let streamed = network == "telegram";
        let data = if streamed { Vec::new() } else { std::fs::read(path).map_err(unreadable)? };
        let size = if streamed { std::fs::metadata(path).map_err(unreadable)?.len() } else { data.len() as u64 };
        let name = file_name(path);
        let mime = mime_of(&name);
        let out = match out {
            Outgoing::Image { .. } => {
                let head = if streamed { file_head(path, IMAGE_HEAD) } else { Vec::new() };
                let (w, h) = image_size(if streamed { &head } else { &data }).unwrap_or((0, 0));
                if w > 0 {
                    content["info"]["w"] = json!(w);
                    content["info"]["h"] = json!(h);
                }
                Outgoing::Image { w, h }
            }
            o => o,
        };
        // A local copy first, so the message shows at once.
        let local = if streamed {
            self.inbox.save_media_file("", std::path::Path::new(path), &mime, &name, false)
        } else {
            self.inbox.clone().save_media("", &data, &mime, &name)
        };
        if let Ok((uri, _)) = local {
            content["url"] = json!(uri);
        }
        content["info"]["mimetype"] = json!(mime);
        content["info"]["size"] = json!(size);
        let event = self.pending(&network, room_id, content)?;
        match network.as_str() {
            "whatsapp" => {
                let wa = self.wa_of(room_id);
                let inbox = self.inbox.clone();
                let ev = event.clone();
                let caption = caption.to_string();
                self.rt.spawn(async move {
                    match wa.send_media_once(&portal, data, &mime, out, &caption, view_once).await {
                        Ok(id) => inbox.sent(&ev, Some(&id), None),
                        Err(e) => inbox.sent(&ev, None, Some(&e.to_string())),
                    }
                });
            }
            "discord" => {
                let dc = self.dc_of(room_id);
                let inbox = self.inbox.clone();
                let ev = event.clone();
                let voice = match &out {
                    Outgoing::Audio { voice: true, secs, waveform } => {
                        use base64::Engine as _;
                        Some((*secs as f64, base64::engine::general_purpose::STANDARD.encode(waveform)))
                    }
                    _ => None,
                };
                let caption = caption.to_string();
                self.rt.spawn(async move {
                    match dc.send_file(&portal, data, &name, &caption, voice).await {
                        Ok(id) => inbox.sent(&ev, Some(&id), None),
                        Err(e) => inbox.sent(&ev, None, Some(&e.to_string())),
                    }
                });
            }
            "telegram" => {
                let tg = self.tg_of(room_id);
                let inbox = self.inbox.clone();
                let ev = event.clone();
                let (kind, ms) = match &out {
                    Outgoing::Image { .. } => ("photo", 0),
                    Outgoing::Audio { voice: true, secs, .. } => ("voice", *secs as i64 * 1000),
                    Outgoing::Audio { voice: false, secs, .. } => ("audio", *secs as i64 * 1000),
                    Outgoing::Video { gif: true, secs } => ("gif", *secs as i64 * 1000),
                    Outgoing::Video { gif: false, secs } => ("video", *secs as i64 * 1000),
                    _ => ("document", 0),
                };
                let caption = caption.to_string();
                let path = path.to_string();
                let waveform = match &out {
                    Outgoing::Audio { voice: true, waveform, .. } => waveform.clone(),
                    _ => vec![],
                };
                let sticker = matches!(out, Outgoing::Sticker);
                drop(data);
                self.rt.spawn(async move {
                    // A sticker goes as Telegram's sticker, not as a file (tg/send_media.rs).
                    let sent = if sticker { tg.send_sticker(&portal, &path).await } else { tg.send_file_once(&portal, &path, &caption, kind, ms, view_once, &waveform).await };
                    match sent {
                        Ok(id) => inbox.sent(&ev, Some(&id), None),
                        Err(e) => inbox.sent(&ev, None, Some(&e.to_string())),
                    }
                });
            }
            "instagram" => {
                let ig = self.ig_of(room_id);
                let inbox = self.inbox.clone();
                let ev = event.clone();
                let voice = matches!(out, Outgoing::Audio { voice: true, .. });
                let caption = caption.to_string();
                self.rt.spawn(async move {
                    let res = ig.send_media(&portal, data, &name, &mime, voice).await;
                    // Instagram has no captions: the text follows as its own message.
                    if res.is_ok() && !caption.is_empty() {
                        let _ = ig.send_text(&portal, &caption, None).await;
                    }
                    match res {
                        Ok(id) => inbox.sent(&ev, Some(&id), None),
                        Err(e) => {
                            log::warn!("instagram media send failed: {e}");
                            inbox.sent(&ev, None, Some(&e.to_string()))
                        }
                    }
                });
            }
            crate::messenger::NET => {
                use crate::msgr::e2ee_proto::MediaKind;
                let msgr = self.msgr_of(room_id);
                let inbox = self.inbox.clone();
                let ev = event.clone();
                let caption = caption.to_string();
                let (kind, size, secs, file) = match &out {
                    Outgoing::Image { w, h } => (MediaKind::Image, (*w, *h), 0, String::new()),
                    Outgoing::Video { secs, .. } => (MediaKind::Video, (0, 0), *secs, String::new()),
                    Outgoing::Audio { voice: true, secs, .. } => (MediaKind::Voice, (0, 0), *secs, String::new()),
                    Outgoing::Audio { secs, .. } => (MediaKind::Audio, (0, 0), *secs, String::new()),
                    Outgoing::Sticker => (MediaKind::Sticker, (0, 0), 0, String::new()),
                    Outgoing::Document { name } => (MediaKind::Document, (0, 0), 0, name.clone()),
                };
                self.rt.spawn(async move {
                    match msgr.send_media(&portal, data, &mime, kind, &caption, &file, size, secs).await {
                        Ok(id) => inbox.sent(&ev, Some(&id), None),
                        Err(e) => {
                            log::warn!("messenger media send failed: {e}");
                            inbox.sent(&ev, None, Some(&e.to_string()))
                        }
                    }
                });
            }
            crate::signal::NET => {
                let sg = self.sg_of(room_id);
                let inbox = self.inbox.clone();
                let ev = event.clone();
                let caption = caption.to_string();
                let (size, voice, secs) = match &out {
                    Outgoing::Image { w, h } => ((*w, *h), false, 0),
                    Outgoing::Video { secs, .. } => ((0, 0), false, *secs),
                    Outgoing::Audio { voice, secs, .. } => ((0, 0), *voice, *secs),
                    _ => ((0, 0), false, 0),
                };
                // A sticker of a Signal pack goes as that pack's sticker; view once as such.
                let sticker = matches!(out, Outgoing::Sticker);
                self.rt.spawn(async move {
                    let sent = if sticker {
                        sg.send_sticker(&portal, data, &mime).await
                    } else {
                        sg.send_media_as(&portal, data, &mime, &name, &caption, size, voice, secs, view_once).await
                    };
                    match sent {
                        Ok(id) => inbox.sent(&ev, Some(&id), None),
                        Err(e) => {
                            log::warn!("signal media send failed: {e}");
                            inbox.sent(&ev, None, Some(&e))
                        }
                    }
                });
            }
            crate::slack::NET => self.sk_send_media(room_id, &event, portal, data, name, mime, matches!(out, Outgoing::Audio { voice: true, .. }), caption.to_string()),
            crate::linkedin::NET => {
                let (voice, ms) = match &out {
                    Outgoing::Audio { voice: true, secs, .. } => (true, *secs as i64 * 1000),
                    _ => (false, 0),
                };
                self.li_send_media(room_id, &event, portal, data, name, mime, voice, ms, caption.to_string());
            }
            "snapchat" => {
                let snap = self.snap_of(room_id);
                let inbox = self.inbox.clone();
                let ev = event.clone();
                let caption = caption.to_string();
                let kind = match &out {
                    Outgoing::Image { w, h } => {
                        if view_once {
                            crate::snap::MediaKind::Snap {
                                is_video: false,
                                has_audio: false,
                                duration_secs: 0,
                                duration_ms: 0,
                                width: *w,
                                height: *h,
                            }
                        } else {
                            crate::snap::MediaKind::ChatMedia { is_video: false, width: *w, height: *h, duration_ms: 0 }
                        }
                    }
                    Outgoing::Video { secs, .. } => {
                        let ms = u64::from(*secs) * 1000;
                        if view_once {
                            crate::snap::MediaKind::Snap {
                                is_video: true,
                                has_audio: true,
                                duration_secs: 0,
                                duration_ms: ms,
                                width: 0,
                                height: 0,
                            }
                        } else {
                            crate::snap::MediaKind::ChatMedia { is_video: true, width: 0, height: 0, duration_ms: ms }
                        }
                    }
                    Outgoing::Audio { secs, .. } => {
                        crate::snap::MediaKind::VoiceNote { duration_ms: u64::from((*secs).max(1)) * 1000 }
                    }
                    Outgoing::Sticker => {
                        let (w, h) = image_size(&data).unwrap_or((350, 350));
                        crate::snap::MediaKind::Sticker { width: w, height: h }
                    }
                    _ => {
                        inbox.sent(&ev, None, Some("Snapchat only supports photos, videos, and voice notes."));
                        return Ok(event);
                    }
                };
                self.rt.spawn(async move {
                    let res = snap.send_media_kind(&portal, &data, kind).await;
                    if res.is_ok() && !caption.is_empty() {
                        let _ = snap.send_text(&portal, &caption, None).await;
                    }
                    match res {
                        Ok(id) => inbox.sent(&ev, Some(&id), None),
                        Err(e) => {
                            log::warn!("snapchat media send failed: {e}");
                            inbox.sent(&ev, None, Some(&e));
                        }
                    }
                });
            }
            crate::gm::NET => self.gm_send_media(room_id, &event, data, name, mime, caption.to_string(), None),
            _ => self.inbox.clone().sent(&event, None, Some("network not available")),
        }
        Ok(event)
    }
}

pub(crate) fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into())
}

/// The media type of a file, from its extension.
pub fn mime_of(name: &str) -> String {
    let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "heic" => "image/heic",
        "mp4" | "m4v" => "video/mp4",
        "3gp" => "video/3gpp",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "ogg" | "opus" | "oga" => "audio/ogg; codecs=opus",
        "m4a" | "aac" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "txt" => "text/plain",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "apk" => "application/vnd.android.package-archive",
        _ => "application/octet-stream",
    }
    .to_string()
}

/// WhatsApp's waveform: 64 values from 0 to 100, from the app's 0..1024 samples.
fn wa_waveform(wave: &[i64]) -> Vec<u8> {
    if wave.is_empty() {
        return vec![];
    }
    (0..64)
        .map(|i| {
            let v = wave[i * wave.len() / 64];
            (v.clamp(0, 1024) * 100 / 1024) as u8
        })
        .collect()
}

/// How much of a picture's file is read for its size (a JPEG's metadata comes before it).
const IMAGE_HEAD: usize = 256 * 1024;

/// The first `max` bytes of a file (fewer when it is shorter; none when unreadable).
fn file_head(path: &str, max: usize) -> Vec<u8> {
    use std::io::Read;
    let mut head = Vec::new();
    if let Ok(f) = std::fs::File::open(path) {
        let _ = f.take(max as u64).read_to_end(&mut head);
    }
    head
}

/// Width and height of a PNG or JPEG, read from its header.
/// A JPEG's width and height (or any picture's the app reads).
pub(crate) fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    image_size(b)
}

fn image_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() > 24 && &b[..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes(b[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(b[20..24].try_into().ok()?);
        return Some((w, h));
    }
    if b.len() > 4 && b[0] == 0xFF && b[1] == 0xD8 {
        let mut i = 2;
        while i + 9 < b.len() {
            if b[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = b[i + 1];
            let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
            // Start of frame (baseline, progressive…), not DHT/JPG/DAC.
            if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                let h = u16::from_be_bytes([b[i + 5], b[i + 6]]) as u32;
                let w = u16::from_be_bytes([b[i + 7], b[i + 8]]) as u32;
                return Some((w, h));
            }
            i += 2 + len;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_ephemeral_upload_never_falls_back_to_a_normal_attachment() {
        assert!(!supports_ephemeral_upload("instagram"));
        assert!(!supports_ephemeral_upload("discord"));
        assert!(supports_ephemeral_upload("snapchat"));
    }

    #[test]
    fn activity_stats_counts_what_the_filter_keeps() {
        use crate::inbox::NewMessage;
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("omnicore-stats-{}-{}", std::process::id(), crate::inbox::now_ms()));
        let e = Engine::open(dir.to_string_lossy().into(), std::sync::Arc::new(Quiet)).unwrap();
        let now = crate::inbox::now_ms();
        let msg = |net: &str, login: &str, peer: &str, id: &str, mine: bool, dm: bool| {
            let (room, _) = e.inbox.room_for(net, login, peer, dm, "Someone");
            e.inbox
                .add_message(net, NewMessage { room: &room, remote_id: id, remote_sender: peer, mine, ts: now - 60_000, content: json!({"msgtype": "m.text", "body": "x"}), status: "", live: true })
                .unwrap();
            room
        };
        msg("whatsapp", "1@s.whatsapp.net", "2@s.whatsapp.net", "A", false, true);
        msg("whatsapp", "1@s.whatsapp.net", "2@s.whatsapp.net", "B", true, true);
        let snap = msg("snapchat", "me", "friend", "C", false, true);
        msg("whatsapp", "1@s.whatsapp.net", "3@g.us", "D", false, false);
        let stats = |f: &str| -> Value { serde_json::from_str(&e.activity_stats(7, f.into()).unwrap()).unwrap() };
        let total = |v: &Value| v["networks"].as_array().unwrap().iter().map(|n| n["in"].as_u64().unwrap() + n["out"].as_u64().unwrap()).sum::<u64>();
        assert_eq!(total(&stats("")), 3, "one-to-one chats only by default");
        assert_eq!(total(&stats(r#"{"groups":true}"#)), 4);
        assert_eq!(total(&stats(r#"{"skip_networks":["snapchat"]}"#)), 2);
        assert_eq!(total(&stats(r#"{"skip_accounts":[{"network":"snapchat","login":"me"}]}"#)), 2);
        assert_eq!(total(&stats(&format!(r#"{{"only_rooms":["{snap}"]}}"#))), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stats_filter_defaults_and_skips() {
        let all = StatsFilter::parse("");
        assert!(all.counts("!a", "whatsapp", "1", true, "[]"));
        assert!(!all.counts("!g", "whatsapp", "1", false, "[]"), "groups are off by default");
        assert!(all.counts("!a", "whatsapp", "1", true, r#"["fi.omnichat.archived"]"#));

        let f = StatsFilter::parse(
            r#"{"skip_networks":["snapchat"],"skip_accounts":[{"network":"instagram","login":"7"}],
                "skip_rooms":["!x"],"groups":true,"archived":false}"#,
        );
        assert!(!f.counts("!a", "snapchat", "1", true, "[]"));
        assert!(!f.counts("!a", "instagram", "7", true, "[]"));
        assert!(f.counts("!a", "instagram", "8", true, "[]"), "only the left-out account");
        assert!(!f.counts("!x", "whatsapp", "1", true, "[]"));
        assert!(f.counts("!g", "whatsapp", "1", false, "[]"));
        assert!(!f.counts("!a", "whatsapp", "1", true, r#"["fi.omnichat.archived"]"#));

        let folder = StatsFilter::parse(r#"{"only_rooms":["!a"]}"#);
        assert!(folder.counts("!a", "whatsapp", "1", true, "[]"));
        assert!(!folder.counts("!b", "whatsapp", "1", true, "[]"));
        let empty_folder = StatsFilter::parse(r#"{"only_rooms":[]}"#);
        assert!(!empty_folder.counts("!a", "whatsapp", "1", true, "[]"));
    }

    #[test]
    fn waveform_and_types() {
        assert_eq!(wa_waveform(&[0, 512, 1024]).len(), 64);
        assert_eq!(wa_waveform(&[1024; 100])[0], 100);
        assert_eq!(mime_of("a.JPG"), "image/jpeg");
        assert_eq!(mime_of("voice.ogg"), "audio/ogg; codecs=opus");
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        png.extend_from_slice(&[0; 8]);
        assert_eq!(image_size(&png), Some((640, 480)));
        // From the head of a file, as for a Telegram upload.
        let f = std::env::temp_dir().join(format!("omni-head-{}.png", std::process::id()));
        png.extend_from_slice(&[7; 4096]);
        std::fs::write(&f, &png).unwrap();
        let head = file_head(f.to_str().unwrap(), 64);
        assert_eq!(head.len(), 64);
        assert_eq!(image_size(&head), Some((640, 480)));
        assert!(file_head("/nonexistent/omni", 64).is_empty());
        let _ = std::fs::remove_file(&f);
    }
}
