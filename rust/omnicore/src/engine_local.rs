// What the engine does on this phone alone, the same for every network: scheduled messages,
// a chat's media page, export as text, deleting a chat here, forwarding.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::inbox::{ME, now_ms};

type R<T> = Result<T, EngineError>;

#[uniffi::export]
impl Engine {
    // ---- Scheduled messages (Plus) ----

    pub fn schedule_message(&self, room_id: String, text: String, path: String, reply_to: String, send_at_ms: i64) -> R<i64> {
        if !crate::premium::plus(&self.dir) {
            return Err(EngineError::msg("premium feature"));
        }
        self.portal(&room_id)?;
        if text.is_empty() && path.is_empty() {
            return Err(EngineError::msg("nothing to send"));
        }
        if send_at_ms <= now_ms() {
            return Err(EngineError::msg("the time must be in the future"));
        }
        let kind = if path.is_empty() { "text" } else { "file" };
        let id = {
            let db = self.inbox.db();
            db.execute(
                "INSERT INTO scheduled (room_id, kind, body, path, reply_to, send_at, created) VALUES (?,?,?,?,?,?,?)",
                params![room_id, kind, text, path, reply_to, send_at_ms, now_ms()],
            )?;
            db.last_insert_rowid()
        };
        self.schedule_changed(&room_id);
        Ok(id)
    }

    pub fn edit_scheduled(&self, id: i64, text: String, send_at_ms: i64) -> R<()> {
        if send_at_ms != 0 && send_at_ms <= now_ms() {
            return Err(EngineError::msg("the time must be in the future"));
        }
        let n = self.inbox.db().execute(
            "UPDATE scheduled SET body=?, send_at=CASE WHEN ?=0 THEN send_at ELSE ? END, state='waiting', error='' WHERE id=? AND state IN ('waiting','failed')",
            params![text, send_at_ms, send_at_ms, id],
        )?;
        if n == 0 {
            return Err(EngineError::msg("this message was already sent or cancelled"));
        }
        let room = self.scheduled_room(id);
        self.schedule_changed(&room);
        Ok(())
    }

    pub fn cancel_scheduled(&self, id: i64) -> R<()> {
        let room = self.scheduled_room(id);
        self.inbox.db().execute("DELETE FROM scheduled WHERE id=? AND state IN ('waiting','failed')", [id])?;
        self.schedule_changed(&room);
        Ok(())
    }

    /// Sends what is due (the app's alarm calls it at nextScheduled).
    pub fn send_due_now(&self) {
        self.send_due(20);
    }

    /// Sends at most `max` of the scheduled messages that are due (the oldest first): mosaik-mcp
    /// sends them one at a time, at a person's pace. Returns how many it took.
    pub fn send_due(&self, max: u32) -> u32 {
        let due: Vec<(i64, String, String, String, String, String)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT id, room_id, kind, body, path, reply_to FROM scheduled WHERE state='waiting' AND send_at <= ? ORDER BY send_at LIMIT ?",
            ) else {
                return 0;
            };
            st.query_map(params![now_ms(), max], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
                .map(|rows| rows.flatten().collect())
                .unwrap_or_default()
        };
        let mut taken = 0;
        for (id, room, kind, body, path, reply) in due {
            // Claim it first, so a second call cannot send it twice.
            let claimed = self.inbox.db().execute("UPDATE scheduled SET state='sending' WHERE id=? AND state='waiting'", [id]).unwrap_or(0);
            if claimed == 0 {
                continue;
            }
            let res = if kind == "file" { self.send_file(room.clone(), path, body) } else { self.send_text(room.clone(), body, reply) };
            let (state, msg, ev) = match res {
                Ok(ev) => ("sent", String::new(), ev),
                Err(e) => ("failed", e.to_string(), String::new()),
            };
            let _ = self.inbox.db().execute("UPDATE scheduled SET state=?, error=?, event_id=? WHERE id=?", params![state, msg, ev, id]);
            self.schedule_changed(&room);
            taken += 1;
        }
        taken
    }

    // ---- Saving media (Premium) ----

    /// A copy of a received photo, video or Snap to put in the phone's gallery (the app copies
    /// it there, then deletes it). Premium only, checked here.
    pub fn media_export(&self, path: String, name: String) -> R<String> {
        if !crate::premium::premium(&self.dir) {
            return Err(EngineError::msg("premium feature"));
        }
        let dir = std::path::Path::new(&self.dir).join("export");
        std::fs::create_dir_all(&dir).map_err(|e| EngineError::msg(e.to_string()))?;
        let out = dir.join(export_name(&name));
        std::fs::copy(&path, &out).map_err(|e| EngineError::msg(e.to_string()))?;
        Ok(out.to_string_lossy().into_owned())
    }

    // ---- Reminders (Plus) ----

    /// Remembers a reminder about a message; the app's alarm shows it at `at_ms`.
    pub fn reminder_add(&self, room_id: String, room_name: String, text: String, at_ms: i64) -> R<i64> {
        if !crate::premium::plus(&self.dir) {
            return Err(EngineError::msg("premium feature"));
        }
        let mut list = self.reminder_list();
        let id = now_ms();
        let text: String = text.chars().take(300).collect();
        list.push(json!({ "id": id, "room": room_id, "name": room_name, "text": text, "at": at_ms }));
        self.inbox.set_setting("reminders", &Value::Array(list).to_string());
        Ok(id)
    }

    /// The reminders waiting, as JSON (`[{id, room, name, text, at}]`).
    pub fn reminders(&self) -> String {
        Value::Array(self.reminder_list()).to_string()
    }

    pub fn reminder_remove(&self, id: i64) {
        let list: Vec<Value> = self.reminder_list().into_iter().filter(|r| r["id"].as_i64() != Some(id)).collect();
        self.inbox.set_setting("reminders", &Value::Array(list).to_string());
    }

    /// A reminder that is due: taken out of the list and given back to be shown ("" when it is
    /// gone, or without Plus).
    pub fn reminder_take(&self, id: i64) -> String {
        let list = self.reminder_list();
        let Some(r) = list.iter().find(|r| r["id"].as_i64() == Some(id)).cloned() else { return String::new() };
        self.reminder_remove(id);
        if !crate::premium::plus(&self.dir) {
            return String::new();
        }
        r.to_string()
    }

    // ---- A chat's media, links and docs ----

    pub fn room_media(&self, room_id: String, kind: String, before_ts: i64, limit: i64) -> R<String> {
        self.private_guard(&room_id)?;
        let limit = if limit <= 0 || limit > 500 { 100 } else { limit };
        let before = if before_ts <= 0 { i64::MAX } else { before_ts };
        let cond = match kind.as_str() {
            "media" => "(json_extract(content,'$.msgtype') IN ('m.image','m.video') OR type='m.sticker' OR json_extract(content,'$.type')='m.sticker')",
            "files" => "json_extract(content,'$.msgtype')='m.file'",
            "audio" => "json_extract(content,'$.msgtype')='m.audio'",
            "links" => "json_extract(content,'$.msgtype') IN ('m.text','m.notice') AND (json_extract(content,'$.body') LIKE '%http://%' OR json_extract(content,'$.body') LIKE '%https://%')",
            _ => "json_extract(content,'$.msgtype') IN ('m.image','m.video','m.file','m.audio')",
        };
        let rows: Vec<(String, String, String, i64, String)> = {
            let db = self.inbox.db();
            let mut st = db.prepare(&format!(
                "SELECT event_id, sender, type, ts, content FROM event WHERE room_id=? AND state_key IS NULL AND redacted=0 AND ts < ?
                   AND type IN ('m.room.message','m.sticker') AND {cond} ORDER BY ts DESC LIMIT ?"
            ))?;
            
            st.query_map(params![room_id, before, limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.flatten().collect()
        };
        let out: Vec<Value> = rows
            .into_iter()
            .map(|(id, sender, ty, ts, content)| {
                json!({
                    "id": id, "sender": sender, "mine": sender == ME, "type": ty, "ts": ts,
                    "content": serde_json::from_str::<Value>(&content).unwrap_or(json!({})),
                    "sender_name": self.display_name(&room_id, &sender),
                })
            })
            .collect();
        Ok(Value::Array(out).to_string())
    }

    // ---- Export as text, WhatsApp's format ----

    pub fn export_chat(&self, room_id: String) -> R<String> {
        // The private space's chats are never exported.
        if self.inbox.private.has(&room_id) {
            return Err(EngineError::msg("no such chat"));
        }
        let name: String = self.inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [&room_id], |r| r.get(0))?;
        let lines: Vec<(String, i64, String, bool)> = {
            let db = self.inbox.db();
            let mut st = db.prepare(
                "SELECT sender, ts, content, redacted FROM event WHERE room_id=? AND state_key IS NULL AND type IN ('m.room.message','m.sticker')
                   AND event_id NOT IN (SELECT event_id FROM hidden) ORDER BY ts, stream_order",
            )?;
            
            st.query_map([&room_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.flatten().collect()
        };
        let mut names = std::collections::HashMap::new();
        let mut text = String::new();
        for (sender, ts, content, redacted) in lines {
            let who = names.entry(sender.clone()).or_insert_with(|| self.display_name(&room_id, &sender)).clone();
            let c: Value = serde_json::from_str(&content).unwrap_or(json!({}));
            let body = c["body"].as_str().unwrap_or_default();
            let line = if redacted {
                "This message was deleted".to_string()
            } else {
                match c["msgtype"].as_str().unwrap_or_default() {
                    "m.image" => "<photo omitted>".into(),
                    "m.video" => "<video omitted>".into(),
                    "m.audio" => "<audio omitted>".into(),
                    "m.file" => format!("<file omitted: {}>", c["filename"].as_str().unwrap_or(body)),
                    _ => body.to_string(),
                }
            };
            text.push_str(&format!("{} - {}: {}\n", export_time(ts), who, line));
        }
        let dir = self.dir.join("exports");
        std::fs::create_dir_all(&dir).map_err(|e| EngineError::msg(e.to_string()))?;
        let safe: String = name.chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { '_' }).collect();
        let stem = safe.trim();
        let stem = if stem.is_empty() { "chat" } else { stem };
        let path = dir.join(format!("Chat with {stem}.txt"));
        std::fs::write(&path, text).map_err(|e| EngineError::msg(e.to_string()))?;
        Ok(path.to_string_lossy().to_string())
    }

    // ---- Deleting a chat (here) and forwarding ----

    /// Hides the chat here (archived and emptied); networks keep their own copy.
    pub fn delete_chat(&self, room_id: String, for_everyone: bool) -> R<()> {
        // On WhatsApp the chat also goes from the phone and the other linked devices.
        if let Some((network, _, portal)) = self.inbox.portal(&room_id) {
            if network == "whatsapp" && for_everyone {
                let wa = self.wa_of(&room_id);
                self.rt.spawn(async move { let _ = wa.delete_chat(&portal).await; });
            } else if network == crate::messenger::NET && (for_everyone || self.inbox.is_request(&room_id)) {
                // Deleted on Messenger too (how a message request is declined).
                self.msgr_delete_chat(&room_id, portal);
                self.inbox.set_request(&room_id, false);
            } else if network == crate::tg::NET {
                self.tg_delete_chat(&room_id, for_everyone);
            } else if network == "discord" && self.inbox.is_request(&room_id) {
                let dc = self.dc_of(&room_id);
                self.rt.spawn(async move { let _ = dc.decline_request(&portal).await; });
                self.inbox.set_request(&room_id, false);
            } else if network == crate::ig::NET {
                // Instagram: the conversation goes from the account too (engine_ig.rs).
                self.ig_delete_chat(&room_id);
            } else if network == crate::signal::NET {
                // Signal: deleted on the phone too, for the user only (engine_sg.rs).
                self.sg_delete_chat(&room_id);
                self.inbox.set_request(&room_id, false);
            } else if network == crate::linkedin::NET && (for_everyone || self.inbox.is_request(&room_id)) {
                // LinkedIn: deleted for the user there too (how a message request is declined).
                self.li_delete_chat(&room_id, portal);
                self.inbox.set_request(&room_id, false);
            }
        }
        self.hide_chat_here(room_id)
    }

    /// Empties a chat on this device only and archives it: nothing is sent to the network, the
    /// conversation stays on the account and the other devices (unlike delete_chat, which
    /// deletes it on Instagram, Signal, Telegram… too).
    pub fn hide_chat_here(&self, room_id: String) -> R<()> {
        {
            let db = self.inbox.db();
            db.execute("INSERT OR IGNORE INTO hidden (event_id) SELECT event_id FROM event WHERE room_id=? AND state_key IS NULL", [&room_id])?;
        }
        self.set_archived(room_id.clone(), true)?;
        self.inbox.emit("room", &room_id, "", "", None);
        Ok(())
    }

    /// Sends a copy of a message to another chat: its text, or its file from this phone.
    pub fn forward_message(&self, event_id: String, to_room_id: String) -> R<String> {
        let content: String = self
            .inbox
            .db()
            .query_row("SELECT content FROM event WHERE event_id=?", [&event_id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| EngineError::msg("unknown message"))?;
        let c: Value = serde_json::from_str(&content).unwrap_or(json!({}));
        // A view-once photo or a Snap is seen where it was sent, never passed on.
        if !c["com.omnichat.view_once"].is_null() || !c["com.omnichat.snap"].is_null() {
            return Err(EngineError::msg("A view-once message can't be forwarded."));
        }
        let msgtype = c["msgtype"].as_str().unwrap_or_default();
        if matches!(msgtype, "m.text" | "m.notice" | "m.emote") || c["url"].as_str().unwrap_or_default().is_empty() {
            return self.send_text(to_room_id, c["body"].as_str().unwrap_or_default().to_string(), String::new());
        }
        let uri = c["url"].as_str().unwrap_or_default().to_string();
        let path = self.media_path(uri)?;
        if path.is_empty() {
            return Err(EngineError::msg("the file is not on this phone yet: open it once, then forward it"));
        }
        let caption = if msgtype == "m.file" { String::new() } else { c["body"].as_str().unwrap_or_default().to_string() };
        self.send_file(to_room_id, path, caption)
    }
}

impl Engine {
    /// Scheduled messages that were due before `before_ms` and never went: kept as failed, with
    /// why, for the user to send again or remove. How many.
    pub fn miss_scheduled(&self, before_ms: i64, why: &str) -> u32 {
        let n = self.inbox.db().execute("UPDATE scheduled SET state='failed', error=? WHERE state='waiting' AND send_at < ?", params![why, before_ms]).unwrap_or(0);
        if n > 0 {
            self.schedule_changed("");
        }
        n as u32
    }

    fn scheduled_room(&self, id: i64) -> String {
        self.inbox.db().query_row("SELECT room_id FROM scheduled WHERE id=?", [id], |r| r.get(0)).unwrap_or_default()
    }

    fn schedule_changed(&self, room: &str) {
        self.inbox.emit("scheduled", room, "", "", Some(json!({ "next": self.next_scheduled() })));
    }
}

/// "dd/mm/yyyy, hh:mm" in UTC (the export has no timezone database).
fn export_time(ms: i64) -> String {
    let secs = ms / 1000;
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{d:02}/{m:02}/{y}, {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

#[cfg(test)]
mod tests {
    #[test]
    fn export_time() {
        assert_eq!(super::export_time(0), "01/01/1970, 00:00");
        assert_eq!(super::export_time(1_763_683_200_000), "21/11/2025, 00:00");
    }
}

impl Engine {
    fn reminder_list(&self) -> Vec<Value> {
        self.inbox.setting("reminders").and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok()).unwrap_or_default()
    }
}

#[uniffi::export]
impl Engine {
    /// Made-up chats on every network (texts and voice notes), to look at the screens on an
    /// emulator. Refused once an account is connected, so it never mixes with real chats.
    pub fn seed_demo(&self) -> R<()> {
        let nets: Value = serde_json::from_str(&self.networks()?).unwrap_or_default();
        if nets.as_array().is_some_and(|a| a.iter().any(|n| n["logins"].as_array().is_some_and(|l| !l.is_empty()))) {
            return Err(EngineError::msg("An account is connected: no demo data."));
        }
        let now = crate::inbox::now_ms();
        let voice = |secs: i64, seed: u32| {
            // A speech-like shape: louder in the middle of words, quiet between them.
            let wave: Vec<u32> = (0..64u32).map(|i| {
                let x = (i * 7 + seed * 13) % 23;
                let word = if (i / 6 + seed) % 4 == 3 { 0.15 } else { 1.0 };
                ((200 + x * 36) as f64 * word) as u32
            }).collect();
            json!({ "msgtype": "m.audio", "body": "Voice message", "url": format!("mxc://omni.local/demo-voice-{seed}"),
                    "info": { "mimetype": "audio/ogg", "duration": secs * 1000 },
                    "org.matrix.msc3245.voice": {}, "org.matrix.msc1767.audio": { "duration": secs * 1000, "waveform": wave } })
        };
        let text = |t: &str| json!({ "msgtype": "m.text", "body": t });
        let chats: [(&str, &str, &str); 5] = [
            ("whatsapp", "41790000001@s.whatsapp.net", "Alice Martin"),
            ("telegram", "1000001", "Bruno"),
            ("instagram", "2000001", "chloe.design"),
            ("discord", "3000001", "Dario"),
            ("snapchat", "4000001", "Emma"),
        ];
        for (i, (net, peer, name)) in chats.iter().enumerate() {
            let (room, _) = self.inbox.room_for(net, "demo", peer, true, name);
            self.inbox.set_profile(&crate::inbox::Inbox::user_id(net, peer), name, "");
            let t0 = now - (i as i64 + 1) * 3_600_000;
            let msgs = [
                (false, text("Salut ! Tu as deux minutes ?")),
                (true, text("Oui, dis-moi")),
                (false, voice(4 + i as i64 * 9, i as u32)),
                (true, voice(23, i as u32 + 7)),
                (false, text("Merci, à plus tard 👋")),
            ];
            for (k, (mine, content)) in msgs.into_iter().enumerate() {
                let id = format!("demo-{net}-{k}");
                let _ = self.inbox.add_message(net, crate::inbox::NewMessage {
                    room: &room, remote_id: &id, remote_sender: if mine { "" } else { peer }, mine,
                    ts: t0 + k as i64 * 60_000, content, status: "", live: false,
                });
            }
            // Discord: custom emojis among the reactions ("name:id"), drawn from Discord's CDN.
            if *net == "discord" {
                let last = format!("demo-{net}-4");
                for key in ["e_bruh:1449975704073535582", "og_super:1442939456880644200", "👍"] {
                    self.inbox.react_emoji(net, &room, &last, peer, false, key, true, t0 + 300_000);
                }
            }
        }
        self.seed_demo_groups(now, &text);
        self.inbox.set_setting("demo", "1");
        Ok(())
    }
}

impl Engine {
    /// The demo's WhatsApp community and Discord servers (long lists, categories, threads,
    /// mentions), to check those screens' layout.
    fn seed_demo_groups(&self, now: i64, text: &dyn Fn(&str) -> Value) {
        let say = |net: &str, room: &str, k: usize, from: &str, body: &str, ts: i64| {
            let id = format!("demo-{room}-{k}");
            let _ = self.inbox.add_message(net, crate::inbox::NewMessage {
                room, remote_id: &id, remote_sender: from, mine: from.is_empty(), ts, content: text(body), status: "", live: false,
            });
        };
        self.inbox.set_profile(&crate::inbox::Inbox::user_id("whatsapp", "41790000002@s.whatsapp.net"), "Coach Karim", "");
        self.inbox.set_profile(&crate::inbox::Inbox::user_id("discord", "3000002"), "Lina", "");
        // WhatsApp: a community, its announcements and two groups.
        let parent = "120363000000000001@g.us";
        let (community, _) = self.inbox.room_for("whatsapp", "demo", parent, false, "Club de foot du quartier");
        let _ = self.inbox.db().execute("UPDATE room SET kind='community' WHERE room_id=?", [&community]);
        for (i, (jid, name, role)) in [
            ("120363000000000002@g.us", "Club de foot du quartier", "announcement"),
            ("120363000000000003@g.us", "Entraînements du mardi", ""),
            ("120363000000000004@g.us", "Covoiturage matchs", ""),
        ].iter().enumerate() {
            let (room, _) = self.inbox.room_for("whatsapp", "demo", jid, false, name);
            self.inbox.set_setting(&format!("wa.community.{room}"), &format!("{parent}|{role}"));
            say("whatsapp", &room, 0, "41790000002@s.whatsapp.net", "Rendez-vous samedi 10 h au stade", now - (i as i64 + 2) * 1_800_000);
        }
        // Discord: servers enough to fill the rail, one with categories, an announcement
        // channel, a thread and mentions.
        let servers = ["Mosaik Lab", "Rust France", "Jeux du vendredi", "Photographie", "Musique", "Cuisine", "Randonnée", "Lecture", "Cinéma", "Code & café"];
        for (g, server) in servers.iter().enumerate() {
            let gid = format!("90000{g}");
            let channels: &[(&str, i32, &str, i32)] = if g == 0 {
                &[("bienvenue", 0, "Infos", 0), ("annonces", 5, "Infos", 0), ("général", 0, "Salons textuels", 1), ("aide-installation-et-premiers-pas-avec-une-tres-longue-description", 0, "Salons textuels", 1),
                  ("bugs", 0, "Développement", 2), ("Crash au démarrage sur Android 16", 11, "Développement", 2), ("idées", 0, "Développement", 2), ("hors-sujet", 0, "", -1)]
            } else {
                &[("général", 0, "", -1), ("photos", 0, "", -1)]
            };
            for (c, (name, kind, cat, cat_pos)) in channels.iter().enumerate() {
                let portal = format!("{gid}{c:02}");
                let (room, _) = self.inbox.room_for("discord", "demo", &portal, false, &format!("#{name} · {server}"));
                self.inbox.set_server(&room, server, &gid);
                self.inbox.set_setting(&format!("demo.meta.{room}"), &json!({
                    "channel": name, "channel_type": kind, "channel_pos": c, "category": cat, "category_pos": cat_pos, "server_pos": g, "has_new": c % 3 == 0,
                }).to_string());
                let ts = now - (g * 10 + c) as i64 * 600_000;
                say("discord", &room, 0, "3000002", "Quelqu'un a testé la dernière version ?", ts);
                if c % 4 == 1 {
                    self.inbox.server_bump(&room, ts, true, true);
                }
            }
        }
    }
}

#[cfg(test)]
mod demo_tests {
    use super::*;

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    /// The demo: its WhatsApp community heads its groups, its Discord channels sit in their
    /// servers, and its networks show as connected.
    #[test]
    fn demo_lists_communities_and_servers() {
        let dir = std::env::temp_dir().join(format!("omnicore-demo-{}-{}", std::process::id(), crate::inbox::now_ms()));
        let e = Engine::open(dir.to_string_lossy().into(), std::sync::Arc::new(Quiet)).unwrap();
        e.seed_demo().unwrap();
        let nets: Value = serde_json::from_str(&e.networks().unwrap()).unwrap();
        let wa = nets.as_array().unwrap().iter().find(|n| n["id"] == "whatsapp").unwrap();
        assert_eq!(wa["logins"][0]["id"], "demo");
        let wa_rooms: Vec<Value> = serde_json::from_str(&e.list_rooms("whatsapp".into(), 100, false).unwrap()).unwrap();
        let grouped: Vec<&Value> = wa_rooms.iter().filter(|r| r["community"] == "Club de foot du quartier").collect();
        assert_eq!(grouped.len(), 3, "{wa_rooms:#?}");
        assert!(grouped.iter().any(|r| r["community_role"] == "announcement"));
        let cid = grouped[0]["community_id"].as_str().unwrap().to_string();
        assert!(wa_rooms.iter().all(|r| r["id"] != cid.as_str()), "the community itself is not a chat");
        let info: Value = serde_json::from_str(&e.room_info(cid).unwrap()).unwrap();
        assert_eq!(info["children"].as_array().unwrap().len(), 3);
        let all: Vec<Value> = serde_json::from_str(&e.list_rooms(String::new(), 100, false).unwrap()).unwrap();
        assert!(all.iter().any(|r| r["community_role"] == "announcement"));
        let dc: Vec<Value> = serde_json::from_str(&e.list_rooms("discord".into(), 100, false).unwrap()).unwrap();
        assert!(dc.iter().any(|r| r["category"] == "Développement" && r["channel_type"] == 11), "{:#?}", &dc[..3.min(dc.len())]);
        assert!(dc.iter().filter(|r| r["server"].as_str().is_some_and(|s| !s.is_empty())).count() >= 26);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A file name for `media_export` (it may be a peer's): one plain name in the export folder,
/// never a path, "." or "..", control characters or an over-long name.
fn export_name(name: &str) -> String {
    let safe: String = name.chars().filter(|c| !c.is_control()).map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    let safe = safe.trim().trim_start_matches('.').trim();
    let safe: String = safe.chars().rev().take(120).collect::<Vec<_>>().into_iter().rev().collect();
    if safe.is_empty() { format!("media-{}", now_ms()) } else { safe }
}

#[cfg(test)]
mod export_name_tests {
    #[test]
    fn exported_files_stay_in_the_export_folder() {
        for bad in ["..", ".", "../../x", "..\\evil.jpg", "/etc/passwd", "a\nb", ""] {
            let n = super::export_name(bad);
            assert!(!n.is_empty() && !n.contains('/') && !n.contains('\\') && !n.starts_with('.') && !n.chars().any(char::is_control), "{bad:?} -> {n:?}");
        }
        assert_eq!(super::export_name("photo 1.jpg"), "photo 1.jpg");
        assert!(super::export_name(&format!("{}.jpg", "a".repeat(500))).ends_with(".jpg"));
    }
}
