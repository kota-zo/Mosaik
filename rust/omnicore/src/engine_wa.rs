// What the app asks of a network beyond messages: own profile, contacts and new chats,
// groups, blocking, disappearing messages, polls and view once media. WhatsApp for now;
// the other networks answer "not available" until their modules are wired in.

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};
use crate::engine_send::{file_name, mime_of};
use crate::inbox::{Inbox, ME};
use crate::wa::Outgoing;

type R<T> = Result<T, EngineError>;

// Protect the read/check/commit sequence without holding a mutex during I/O.
static OPENING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(Default::default);

struct Opening(String);

impl Opening {
    fn begin(event: &str) -> R<Self> {
        if !OPENING.lock().unwrap().insert(event.to_owned()) {
            return Err(EngineError::msg("Already opening this message."));
        }
        Ok(Self(event.to_owned()))
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        OPENING.lock().unwrap().remove(&self.0);
    }
}

fn not_here(network: &str) -> EngineError {
    log::info!("not available on {network} yet");
    EngineError::msg("Not available on this network yet.")
}

/// The WhatsApp address of an app user ID (@whatsapp_336…_s.whatsapp.net:omni.local) or of
/// an address given as is.
pub(crate) fn wa_jid(user: &str) -> String {
    let Some(rest) = user.strip_prefix("@whatsapp_") else { return user.trim_start_matches('+').to_string() };
    let local = rest.rsplit_once(':').map(|(l, _)| l).unwrap_or(rest);
    for (tail, server) in [("_s.whatsapp.net", "@s.whatsapp.net"), ("_lid", "@lid"), ("_g.us", "@g.us")] {
        if let Some(id) = local.strip_suffix(tail) {
            return format!("{id}{server}");
        }
    }
    local.to_string()
}

#[uniffi::export]
impl Engine {
    /// Larger picture for the viewer only. An empty user selects the chat itself.
    /// Keep the thumbnail on screen when the network has no better picture.
    pub fn profile_photo(&self, room_id: String, user_id: String) -> R<String> {
        self.private_guard(&room_id)?;
        let (network, login, portal) = self.portal(&room_id)?;
        let uri = match network.as_str() {
            "telegram" => self.tg_profile_photo(&room_id, &user_id)?,
            "whatsapp" => {
                let wa = self.wa.of_room(&login);
                let Some(jid) = wa.photo_target(&room_id, &portal, &user_id) else { return Ok(String::new()) };
                self.rt.block_on(async {
                    tokio::time::timeout(std::time::Duration::from_secs(15), wa.full_picture(&jid, &portal)).await.ok().flatten().unwrap_or_default()
                })
            }
            _ => return Ok(String::new()),
        };
        self.private_guard(&room_id)?;
        Ok(uri)
    }

    // ---- Own profile ----

    pub fn my_profile(&self, network: String, login_id: String) -> R<String> {
        if network == "discord" {
            let dc = self.dc.of(&login_id);
            let me = dc.me().ok_or_else(|| EngineError::msg("Discord is not connected"))?;
            return Ok(json!({ "network": network, "login_id": me, "name": dc.my_name(), "can_edit": false }).to_string());
        }
        if network == "telegram" {
            let tg = self.tg.of(&login_id);
            let me = tg.me().ok_or_else(|| EngineError::msg("Telegram is not connected"))?;
            return Ok(json!({ "network": network, "login_id": me, "name": tg.my_name(), "can_edit": false }).to_string());
        }
        if network == "instagram" {
            let ig = self.ig.of(&login_id);
            let me = ig.me().ok_or_else(|| EngineError::msg("Instagram is not connected"))?;
            let name = ig.my_name();
            // The user's own photo (its links expire after a few days: read again daily).
            let saved: Value = self.inbox.setting(&ig.skey("mypic")).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
            let mut pic = saved["url"].as_str().unwrap_or_default().to_string();
            if pic.is_empty() || crate::inbox::now_ms() - saved["at"].as_i64().unwrap_or(0) > 86_400_000 {
                let (ig2, me2) = (ig.clone(), me.clone());
                if let Ok(d) = self.rt.block_on(async move { ig2.profile_data(&me2).await })
                    && let Some(u) = d.pointer("/user/hd_profile_pic_url_info/url").or_else(|| d.pointer("/user/profile_pic_url")).and_then(Value::as_str) {
                        pic = u.to_string();
                        self.inbox.set_setting(&ig.skey("mypic"), &json!({ "url": pic, "at": crate::inbox::now_ms() }).to_string());
                    }
            }
            // The edit form's fields when Instagram gives them (name, biography, website).
            let ig3 = ig.clone();
            let form = self.rt.block_on(async move { ig3.profile_form().await }).unwrap_or(Value::Null);
            let username = form["username"].as_str().map(str::to_string).unwrap_or(name.clone());
            return Ok(json!({
                "network": network, "login_id": me, "name": form["full_name"].as_str().unwrap_or(&name), "username": username, "avatar": pic,
                "biography": form["biography"], "website": form["external_url"], "can_edit": true,
            })
            .to_string());
        }
        if network != "whatsapp" {
            return Err(not_here(&network));
        }
        let wa = self.wa.of(&login_id);
        let me = wa.me().ok_or_else(|| EngineError::msg("WhatsApp is not connected"))?;
        let name = wa.my_name();
        let about = self.rt.block_on(async move { wa.about().await });
        let phone = me.split(['@', ':']).next().unwrap_or_default();
        Ok(json!({
            "network": network, "login_id": me.clone(),
            "name": name, "about": about, "phone": format!("+{phone}"), "can_edit": true,
        })
        .to_string())
    }

    pub fn set_my_name(&self, network: String, login_id: String, name: String) -> R<()> {
        if network == "instagram" {
            return self.instagram_edit_profile(login_id, json!({ "name": name }).to_string()).map(|_| ());
        }
        if network != "whatsapp" {
            return Err(not_here(&network));
        }
        let wa = self.wa.of(&login_id);
        self.rt.block_on(async move { wa.set_name(&name).await })
    }

    pub fn set_my_about(&self, network: String, login_id: String, about: String) -> R<()> {
        if network == "instagram" {
            return self.instagram_edit_profile(login_id, json!({ "biography": about }).to_string()).map(|_| ());
        }
        if network != "whatsapp" {
            return Err(not_here(&network));
        }
        let wa = self.wa.of(&login_id);
        self.rt.block_on(async move { wa.set_about(&about).await })
    }

    pub fn set_my_avatar(&self, network: String, login_id: String, path: String) -> R<()> {
        if network == "instagram" {
            let img = image::open(&path).map_err(|_| EngineError::msg("a profile picture must be a photo (JPEG, PNG or WebP)"))?;
            // Square, in its middle, at most 1080: as Instagram shows it.
            let side = img.width().min(img.height());
            let img = img.crop_imm((img.width() - side) / 2, (img.height() - side) / 2, side, side);
            let img = if side > 1080 { img.resize(1080, 1080, image::imageops::FilterType::Lanczos3) } else { img };
            let (w, h) = (img.width(), img.height());
            let mut jpeg = Vec::new();
            img.to_rgb8().write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).map_err(|e| EngineError::msg(e.to_string()))?;
            let ig = self.ig.of(&login_id);
            let r = self.rt.block_on(async move { ig.set_profile_picture(jpeg, w, h).await });
            // The saved photo is read again next time.
            self.inbox.set_setting(&self.ig.of(&login_id).skey("mypic"), "");
            return r;
        }
        if network != "whatsapp" {
            return Err(not_here(&network));
        }
        let data = std::fs::read(&path).map_err(|e| EngineError::msg(e.to_string()))?;
        let wa = self.wa.of(&login_id);
        self.rt.block_on(async move { wa.set_avatar(data).await })
    }

    /// Changes the Instagram profile: any of `name`, `username`, `biography`, `website` in
    /// [changes_json]; the rest stays. Returns the profile as Instagram now has it.
    pub fn instagram_edit_profile(&self, login_id: String, changes_json: String) -> R<String> {
        let changes: Value = serde_json::from_str(&changes_json).map_err(|_| EngineError::msg("changes: a JSON object (name, username, biography, website)"))?;
        let known = ["name", "username", "biography", "website"];
        let Some(o) = changes.as_object().filter(|o| !o.is_empty()) else { return Err(EngineError::msg("changes: name, username, biography or website")) };
        if let Some(k) = o.keys().find(|k| !known.contains(&k.as_str())) {
            return Err(EngineError::msg(format!("changes: {k} can't be changed (name, username, biography, website)")));
        }
        if o.get("biography").and_then(Value::as_str).is_some_and(|b| b.chars().count() > 150) {
            return Err(EngineError::msg("biography: 150 characters at most"));
        }
        let ig = self.ig.of(&login_id);
        let u = self.rt.block_on(async move { ig.edit_profile(&changes).await })?;
        Ok(json!({ "name": u["full_name"], "username": u["username"], "biography": u["biography"], "website": u["external_url"] }).to_string())
    }

    // ---- Contacts and new chats ----

    /// The people this phone has chatted with on the network.
    pub fn contacts(&self, network: String) -> R<String> {
        self.contacts_as(network, String::new())
    }

    /// The people one account (`login_id`; "" for all of them) has chatted with.
    pub fn contacts_as(&self, network: String, login_id: String) -> R<String> {
        if network == "discord" {
            return self.dc_people(&login_id, "");
        }
        if network == crate::slack::NET {
            return self.sk_search_users(&login_id, "");
        }
        if network == crate::snap::NET {
            return self.snap_people(&login_id, "");
        }
        let Some(login) = self.login_or_all(&network, &login_id) else { return Ok("[]".into()) };
        let mut out = self.known_people(&network, "", &login)?;
        // Telegram: the account's own contact list too (contacts.getContacts).
        if network == crate::tg::NET {
            let tg = self.tg.of(&login_id);
            match self.rt.block_on(async move { tg.contacts().await }) {
                Ok(found) => merge_people(&mut out, found),
                Err(e) => log::warn!("telegram contacts: {e}"),
            }
        }
        Ok(Value::Array(out).to_string())
    }

    /// Known people matching the text; on WhatsApp a phone number is also looked up.
    pub fn search_users(&self, network: String, query: String) -> R<String> {
        self.search_users_as(network, String::new(), query)
    }

    /// `search_users` from one account (`login_id`; "" for the first one).
    pub fn search_users_as(&self, network: String, login_id: String, query: String) -> R<String> {
        let q = query.trim().to_string();
        if network == "discord" {
            return self.dc_people(&login_id, &q);
        }
        // LinkedIn (engine_li.rs).
        if network == crate::linkedin::NET {
            return self.li_search_users(&login_id, &q);
        }
        if network == crate::slack::NET {
            return self.sk_search_users(&login_id, &q);
        }
        if network == crate::snap::NET {
            return self.snap_people(&login_id, &q);
        }
        if network == "instagram" {
            let ig = self.ig.of(&login_id);
            let q2 = q.trim_start_matches('@').to_string();
            let ig1 = ig.clone();
            let mut found = self.rt.block_on(async move { ig1.search(&q2).await })?;
            // Whether each can be written to: the search doesn't say, the profile does (the first 5).
            let ids: Vec<String> = found.iter().take(5).map(|u| crate::ig::user_out(u)["id"].as_str().unwrap_or_default().to_string()).collect();
            let profiles: Vec<Option<Value>> = self.rt.block_on(async move {
                let asks = ids.iter().map(|id| {
                    let ig = ig.clone();
                    async move { if id.is_empty() { None } else { ig.graphql(crate::ig::DOC_PROFILE, crate::ig::profile_vars(id)).await.ok().and_then(|d| d.get("user").cloned()) } }
                });
                futures_util::future::join_all(asks).await
            });
            for (u, p) in found.iter_mut().zip(profiles) {
                if let (Some(p), Some(o)) = (p, u.as_object_mut()) {
                    for k in ["remove_message_entrypoint", "is_memorialized", "friendship_status"] {
                        if let Some(v) = p.get(k) {
                            o.insert(k.into(), v.clone());
                        }
                    }
                }
            }
            let out: Vec<Value> = found
                .iter()
                .map(|u| {
                    let u = crate::ig::user_out(u);
                    let username = u["username"].as_str().unwrap_or_default().to_string();
                    let full = u["full_name"].as_str().unwrap_or_default().to_string();
                    let mut o = json!({ "id": u["id"], "name": if full.is_empty() { username.clone() } else { full }, "avatar_url": u["pic"],
                            "identifiers": [format!("instagram:{username}")] });
                    if let Some(c) = u.get("can_message") {
                        o["can_message"] = c.clone();
                    }
                    o
                })
                .collect();
            return Ok(Value::Array(out).to_string());
        }
        let Some(login) = self.login_or_all(&network, &login_id) else { return Ok("[]".into()) };
        let mut out = self.known_people(&network, &q, &login)?;
        // Telegram: people found by name or username on Telegram itself (contacts.search).
        if network == crate::tg::NET {
            let (tg, q2) = (self.tg.of(&login_id), q.clone());
            match self.rt.block_on(async move { tg.search_people(&q2).await }) {
                Ok(found) => merge_people(&mut out, found),
                Err(e) => log::warn!("telegram search: {e}"),
            }
        }
        let digits: String = q.chars().filter(|c| c.is_ascii_digit()).collect();
        if network == "whatsapp" && digits.len() >= 8 && out.is_empty() {
            let wa = self.wa.of(&login_id);
            if let Some(jid) = self.rt.block_on(async move { wa.lookup(&digits).await })? {
                let user = Inbox::user_id("whatsapp", &jid);
                out.push(json!({ "id": jid, "name": format!("+{}", jid.split('@').next().unwrap_or_default()), "identifiers": [format!("tel:+{}", jid.split('@').next().unwrap_or_default())], "mxid": user }));
            }
        }
        Ok(Value::Array(out).to_string())
    }

    /// Opens (creating if needed) the chat with a contact, a phone number or an address,
    /// from the first account.
    pub fn start_chat(&self, network: String, identifier: String) -> R<String> {
        self.start_chat_as(network, String::new(), identifier)
    }

    /// Opens (creating if needed) the chat with someone from one account (`login_id`; "" for
    /// the first one).
    pub fn start_chat_as(&self, network: String, login_id: String, identifier: String) -> R<String> {
        if network == "instagram" {
            return self.ig_start_chat(&self.ig.of_room(&login_id), identifier.trim());
        }
        // LinkedIn (engine_li.rs).
        if network == crate::linkedin::NET {
            return self.li_start_chat(&login_id, &identifier);
        }
        if network == crate::slack::NET {
            return self.sk_start_chat(&login_id, &identifier);
        }
        if network == crate::snap::NET {
            return self.snap_start_chat(&login_id, &identifier);
        }
        if network == crate::signal::NET {
            return self.sg.of(&login_id).start_chat(&identifier).map_err(EngineError::msg);
        }
        let login = match network.as_str() {
            "discord" => self.dc.of(&login_id).me(),
            "telegram" => self.tg.of(&login_id).me(),
            _ => self.wa.of(&login_id).me(),
        }
        .unwrap_or_default();
        if network == "discord" {
            let who = identifier.trim().to_string();
            if let Some(id) = who.strip_prefix("discord:") {
                let dc = self.dc.of(&login_id);
                let id = id.to_string();
                return self.rt.block_on(async move { dc.open_dm(&id).await });
            }
            if let Ok(room) = self.inbox.db().query_row("SELECT r.room_id FROM room r JOIN member m ON m.room_id=r.room_id WHERE r.network='discord' AND r.is_dm=1 AND m.user_id=?1 AND r.login_id=?2 LIMIT 1", params![&who, &login], |r| r.get::<_, String>(0)) {
                return Ok(room);
            }
            let dc = self.dc.of(&login_id);
            let w = who.trim_start_matches("@discord_").split(':').next().unwrap_or(&who).to_string();
            return self.rt.block_on(async move { dc.open_dm(&w).await });
        }
        if network == "telegram" {
            let who = identifier.trim().to_string();
            // A member lookup is for a direct conversation, not for any group the person is in.
            if let Ok(room) = self.inbox.db().query_row("SELECT room_id FROM room WHERE network='telegram' AND login_id=?2 AND (portal_id=?1 OR (is_dm=1 AND room_id IN (SELECT room_id FROM member WHERE user_id=?1))) LIMIT 1", params![&who, &login], |r| r.get::<_, String>(0)) {
                return Ok(room);
            }
            let tg = self.tg.of(&login_id);
            return self.rt.block_on(async move { tg.resolve(&who).await });
        }
        if network != "whatsapp" {
            return Err(not_here(&network));
        }
        let id = identifier.trim().trim_start_matches("tel:").to_string();
        let jid = if id.starts_with("@whatsapp_") || id.contains('@') {
            wa_jid(&id)
        } else {
            let wa = self.wa.of(&login_id);
            let digits: String = id.chars().filter(|c| c.is_ascii_digit()).collect();
            self.rt.block_on(async move { wa.lookup(&digits).await })?.ok_or_else(|| EngineError::msg("this number is not on WhatsApp"))?
        };
        let name = self.inbox.db().query_row("SELECT displayname FROM profile WHERE user_id=?", [Inbox::user_id("whatsapp", &jid)], |r| r.get::<_, String>(0)).unwrap_or_default();
        self.wa.of(&login_id).room_for_chat(&jid, &name).ok_or_else(|| EngineError::msg("couldn't open a chat with this contact"))
    }

    pub fn direct_room(&self, network: String, user_id: String) -> R<String> {
        self.start_chat(network, user_id)
    }

    pub fn create_group(&self, network: String, name: String, participants_json: String) -> R<String> {
        self.create_group_as(network, String::new(), name, participants_json)
    }

    /// Creates a group from one account (`login_id`; "" for the first one).
    pub fn create_group_as(&self, network: String, login_id: String, name: String, participants_json: String) -> R<String> {
        if network == "discord" {
            let ids: Vec<String> = serde_json::from_str::<Vec<String>>(&participants_json)
                .map_err(|e| EngineError::msg(e.to_string()))?
                .iter()
                .map(|m| m.trim_start_matches("discord:").to_string())
                .collect();
            let dc = self.dc.of(&login_id);
            return self.rt.block_on(async move { dc.create_group(&name, &ids).await });
        }
        if network == crate::tg::NET {
            return self.tg_create_group(&login_id, &name, &participants_json);
        }
        // LinkedIn (engine_li.rs).
        if network == crate::linkedin::NET {
            return self.li_create_group(&login_id, &name, &participants_json);
        }
        if network == crate::slack::NET {
            return self.sk_create_group(&login_id, &participants_json);
        }
        if network == crate::snap::NET {
            return self.snap_create_group(&login_id, &name, &participants_json);
        }
        // Instagram (engine_ig.rs).
        if network == crate::ig::NET {
            let people: Vec<String> = serde_json::from_str(&participants_json).map_err(|e| EngineError::msg(e.to_string()))?;
            return self.ig_create_group(&login_id, &name, &people);
        }
        if network != "whatsapp" {
            return Err(not_here(&network));
        }
        let members: Vec<String> = serde_json::from_str::<Vec<String>>(&participants_json)
            .map_err(|e| EngineError::msg(e.to_string()))?
            .iter()
            .map(|m| wa_jid(m))
            .collect();
        let wa = self.wa.of(&login_id);
        self.rt.block_on(async move { wa.create_group(name.trim(), &members).await })
    }

    // ---- Chat settings ----

    pub fn set_room_name(&self, room_id: String, name: String) -> R<()> {
        if let Some(portal) = self.msgr_portal(&room_id) {
            return self.msgr_set_room_name(&room_id, portal, &name);
        }
        if self.tg_portal(&room_id).is_some() {
            return self.tg_set_room_name(&room_id, &name);
        }
        // Instagram (engine_ig.rs).
        if let Some(r) = self.ig_set_room_name(&room_id, &name) {
            return r;
        }
        // Signal groups (engine_signal.rs).
        if let Some(r) = self.sg_set_room_name(&room_id, &name) {
            return r;
        }
        // LinkedIn groups (engine_li.rs).
        if let Some(r) = self.li_set_room_name(&room_id, &name) {
            return r;
        }
        if let Some(r) = self.sk_set_room_name(&room_id, &name) {
            return r;
        }
        if let Some(r) = self.snap_set_room_name(&room_id, &name) {
            return r;
        }
        let chat = self.wa_chat(&room_id)?;
        let wa = self.wa_of(&room_id);
        let n = name.clone();
        self.rt.block_on(async move { wa.set_group_name(&chat, &n).await })?;
        self.inbox.set_room_field(&room_id, "name", &name);
        Ok(())
    }

    pub fn set_room_topic(&self, room_id: String, topic: String) -> R<()> {
        if self.tg_portal(&room_id).is_some() {
            return self.tg_set_room_topic(&room_id, &topic);
        }
        if let Some(r) = self.sg_set_room_topic(&room_id, &topic) {
            return r;
        }
        if let Some(r) = self.sk_set_room_topic(&room_id, &topic) {
            return r;
        }
        let chat = self.wa_chat(&room_id)?;
        let wa = self.wa_of(&room_id);
        let t = topic.clone();
        self.rt.block_on(async move { wa.set_group_topic(&chat, &t).await })?;
        self.inbox.set_room_field(&room_id, "topic", &topic);
        Ok(())
    }

    pub fn set_room_avatar(&self, room_id: String, path: String) -> R<()> {
        if let Some(portal) = self.msgr_portal(&room_id) {
            return self.msgr_set_room_avatar(&room_id, portal, &path);
        }
        if self.tg_portal(&room_id).is_some() {
            return self.tg_set_room_avatar(&room_id, &path);
        }
        if let Some(r) = self.sg_set_room_avatar(&room_id, &path) {
            return r;
        }
        let chat = self.wa_chat(&room_id)?;
        let data = std::fs::read(&path).map_err(|e| EngineError::msg(e.to_string()))?;
        let wa = self.wa_of(&room_id);
        let d = data.clone();
        self.rt.block_on(async move { wa.set_group_avatar(&chat, d).await })?;
        if let Ok((uri, _)) = self.inbox.save_media("", &data, "image/jpeg", "avatar.jpg") {
            self.inbox.set_room_field(&room_id, "avatar", &uri);
        }
        Ok(())
    }

    pub fn set_membership(&self, room_id: String, user_id: String, membership: String) -> R<()> {
        if let Some(portal) = self.msgr_portal(&room_id) {
            return self.msgr_set_membership(&room_id, portal, &user_id, &membership);
        }
        // Instagram (engine_ig.rs).
        if let Some(r) = self.ig_set_membership(&room_id, &user_id, &membership) {
            return r;
        }
        // Signal groups (engine_signal.rs).
        if let Some(r) = self.sg_set_membership(&room_id, &user_id, &membership) {
            return r;
        }
        // LinkedIn groups (engine_li.rs).
        if let Some(r) = self.li_set_membership(&room_id, &user_id, &membership) {
            return r;
        }
        if let Some(r) = self.sk_set_membership(&room_id, &user_id, &membership) {
            return r;
        }
        if let Some(r) = self.snap_set_membership(&room_id, &user_id, &membership) {
            return r;
        }
        // Leaving a group on Telegram or Discord (WhatsApp below also adds and removes people).
        let own = user_id.is_empty() || user_id == ME;
        if own && membership == "leave"
            && let Some((network, _, portal)) = self.inbox.portal(&room_id)
            && (network == "telegram" || network == "discord")
        {
            let res = if network == "telegram" {
                let tg = self.tg_of(&room_id);
                self.rt.block_on(async move { tg.leave(&portal).await })
            } else {
                let dc = self.dc_of(&room_id);
                self.rt.block_on(async move { dc.leave_group(&portal).await })
            };
            res.map_err(|e| EngineError::msg(e.to_string()))?;
            let _ = self.inbox.db().execute("UPDATE member SET membership='leave' WHERE room_id=? AND user_id=?", params![room_id, ME]);
            self.set_archived(room_id.clone(), true)?;
            self.inbox.emit("room", &room_id, "", "", None);
            return Ok(());
        }
        if !own && self.tg_portal(&room_id).is_some() {
            return self.tg_set_membership(&room_id, &user_id, &membership);
        }
        let chat = self.wa_chat(&room_id)?;
        let own = user_id.is_empty() || user_id == ME;
        let user = wa_jid(&user_id);
        let wa = self.wa_of(&room_id);
        // "leave" for someone else removes them: the user leaves only when it names them.
        let m = if !own && membership == "leave" { "kick".to_string() } else { membership.clone() };
        self.rt.block_on(async move { wa.set_member(&chat, &user, &m).await })?;
        // An admin made or unmade: still a member (the group's roles are read again by the
        // group's notification).
        if membership == "promote" || membership == "demote" {
            return Ok(());
        }
        let state = match membership.as_str() {
            "invite" | "join" => "join",
            _ => "leave",
        };
        let uid = if own { ME.to_string() } else { user_id };
        let _ = self.inbox.db().execute("UPDATE member SET membership=? WHERE room_id=? AND user_id=?", params![state, room_id, uid]);
        self.inbox.emit("room", &room_id, "", "", None);
        Ok(())
    }

    pub fn set_blocked(&self, room_id: String, block: bool) -> R<()> {
        if let Some(portal) = self.msgr_portal(&room_id) {
            return self.msgr_set_blocked(&room_id, portal, block);
        }
        if self.tg_portal(&room_id).is_some() {
            return self.tg_set_blocked(&room_id, block);
        }
        if let Some(r) = self.sg_set_blocked(&room_id, block) {
            return r; // Signal (engine_sg.rs)
        }
        // LinkedIn (engine_li.rs): kept for the chat's info like the others below.
        if let Some(r) = self.li_set_blocked(&room_id, block) {
            if r.is_ok() {
                self.inbox.set_setting(&format!("blocked.{room_id}"), "1");
            }
            return r;
        }
        // Instagram (engine_ig.rs).
        let r = match self.ig_set_blocked(&room_id, block) {
            Some(r) => r,
            None => {
                let chat = self.wa_chat(&room_id)?;
                let wa = self.wa_of(&room_id);
                self.rt.block_on(async move { wa.set_blocked(&chat, block).await })
            }
        };
        // Kept for the chat's info (room_info "blocked"), which then offers to unblock.
        if r.is_ok() {
            self.inbox.set_setting(&format!("blocked.{room_id}"), if block { "1" } else { "" });
        }
        r
    }

    pub fn set_disappearing(&self, room_id: String, ms: i64) -> R<()> {
        if self.tg_portal(&room_id).is_some() {
            return self.tg_set_disappearing(&room_id, ms);
        }
        if let Some(r) = self.sg_group_set_disappearing(&room_id, ms) {
            return r; // a Signal group (engine_signal.rs)
        }
        if let Some(r) = self.sg_set_disappearing(&room_id, ms) {
            return r; // Signal (engine_sg.rs)
        }
        let chat = self.wa_chat(&room_id)?;
        let wa = self.wa_of(&room_id);
        let secs = (ms / 1000).max(0) as u32;
        self.rt.block_on(async move { wa.set_disappearing(&chat, secs).await })?;
        self.inbox.set_setting(&format!("disappear:{room_id}"), &ms.to_string());
        self.inbox.emit("room", &room_id, "", "", None);
        Ok(())
    }

    /// Accepts a pending message request (e.g. Discord message requests).
    pub fn accept_request(&self, room_id: String) -> R<()> {
        if let Some((network, _, portal)) = self.inbox.portal(&room_id)
            && network == "discord" {
                let dc = self.dc_of(&room_id);
                self.rt.block_on(async move { dc.accept_request(&portal).await })?;
            }
        if let Some(portal) = self.msgr_portal(&room_id) {
            self.msgr_accept_request(&room_id, portal)?;
        }
        if let Some(r) = self.sg_accept_request(&room_id) {
            r?; // Signal (engine_sg.rs)
        }
        self.inbox.set_request(&room_id, false);
        self.inbox.emit("room", &room_id, "", "", None);
        Ok(())
    }

    // ---- Polls ----

    /// A poll with one answer or several (`max_selections` > 1); `create_poll` (engine_poll.rs)
    /// takes the rest of what a network offers.
    pub fn send_poll(&self, room_id: String, question: String, answers_json: String, max_selections: i64) -> R<String> {
        let answers: Vec<String> = serde_json::from_str(&answers_json).map_err(|e| EngineError::msg(e.to_string()))?;
        let spec = json!({ "question": question, "answers": answers, "multiple": max_selections > 1 });
        self.create_poll(room_id, spec.to_string())
    }

    /// A vote (the app's answer IDs; none takes it back), on any network.
    pub fn vote_poll(&self, room_id: String, poll_event_id: String, answer_i_ds_json: String) -> R<()> {
        let answers: Vec<String> = serde_json::from_str(&answer_i_ds_json).map_err(|e| EngineError::msg(e.to_string()))?;
        self.vote_any(&room_id, &poll_event_id, answers)
    }

    /// The tally: `{counts, mine, voters, closed}` (`poll_state` has the whole poll).
    pub fn poll_votes(&self, poll_event_id: String) -> R<String> {
        let (_, _, v) = self.poll_view(&poll_event_id)?;
        let counts: serde_json::Map<String, Value> =
            v["answers"].as_array().into_iter().flatten().map(|a| (a["id"].as_str().unwrap_or_default().to_string(), a["count"].clone())).collect();
        Ok(json!({ "counts": counts, "mine": v["mine"], "voters": v["total"], "closed": v["closed"] }).to_string())
    }

    // ---- View once ----

    pub fn send_view_once(&self, room_id: String, path: String) -> R<String> {
        let name = file_name(&path);
        let mime = mime_of(&name);
        let (msgtype, out) = if mime.starts_with("video/") {
            ("m.video", Outgoing::Video { secs: 0, gif: false })
        } else {
            ("m.image", Outgoing::Image { w: 0, h: 0 })
        };
        let content = json!({ "msgtype": msgtype, "body": name, "com.omnichat.view_once": "sent" });
        self.send_upload_with(&room_id, &path, content, out, "", true)
    }

    /// Opens view once media: the file and how many openings remain, or an error.
    pub fn view_once_open(&self, room_id: String, event_id: String) -> R<String> {
        let _opening = Opening::begin(&event_id)?;
        let started = std::time::Instant::now();
        let c = self.event_content(&room_id, &event_id)?;
        let ghost_vo = self.ghost_in(&room_id, "view_once");
        // A chat that keeps its photos, videos and Snaps: one whose views are over is shown
        // again from the file kept here, telling no one (it was opened already).
        if c["com.omnichat.view_once"].as_str() == Some("opened")
            && self.keeps_media(&room_id)
            && let Some(path) = c["url"].as_str().and_then(|u| self.inbox.media_file(u))
        {
            return Ok(json!({ "path": path, "remaining": 0, "kept": true }).to_string());
        }
        let allowed = view_once_allowed(c["com.omnichat.view_once"].as_str(), ghost_vo);
        let url = c["url"].as_str().unwrap_or_default().to_string();
        if allowed == 0 || url.is_empty() {
            return Err(EngineError::msg("this message cannot be opened here"));
        }
        let key = format!("vo:{event_id}");
        let opened: i64 = self.inbox.setting(&key).and_then(|v| v.parse().ok()).unwrap_or(0);
        if !ghost_vo && opened >= allowed {
            return Err(EngineError::msg("already opened"));
        }
        let lookup_ms = started.elapsed().as_millis();
        let file_started = std::time::Instant::now();
        let here = self.inbox.media_file(&url).is_some();
        let path = match self.media_path(url) {
            Ok(p) => p,
            Err(e) => {
                log::info!("snap open: lookup {lookup_ms} ms, file failed after {} ms", file_started.elapsed().as_millis());
                return Err(e);
            }
        };
        // Where the time goes between a tap and the picture (the app logs its decoding).
        log::info!(
            "snap open: lookup {lookup_ms} ms, file {} ms ({}), total {} ms",
            file_started.elapsed().as_millis(),
            if here { "already here" } else { "downloaded now" },
            started.elapsed().as_millis()
        );
        if ghost_vo {
            // Premium Ghost Mode: never consume the view, never delete the cached file,
            // and never notify the sender on WhatsApp, Instagram or Snapchat.
            return Ok(json!({ "path": path, "remaining": 99 }).to_string());
        }
        // The player already has the rendered frame. A rejected receipt must not
        // consume a replay locally or let close() delete an unconfirmed file.
        if c["com.omnichat.snap"].is_object() {
            let (network, _, portal) = self.portal(&room_id)?;
            if network != crate::snap::NET {
                return Err(not_here(&network));
            }
            let (_, remote, _) = self.inbox.remote_of(&event_id).ok_or_else(|| EngineError::msg("Unknown Snap."))?;
            let msg_id = remote.parse::<i64>().map_err(|_| EngineError::msg("Invalid Snap."))?;
            let kind = crate::snap::view_update(opened).ok_or_else(|| EngineError::msg("already opened"))?;
            let snap = self.snap_of(&room_id);
            if kind == crate::snap::UpdateKind::Read && self.saves_after_open(&room_id) {
                self.rt.block_on(snap.prepare_save(&portal, msg_id));
            }
            self.rt.block_on(snap.snap_viewed(&portal, msg_id, kind))
                .map_err(|_| EngineError::msg("Snapchat did not confirm the opening."))?;
        }
        self.inbox.set_setting(&key, &(opened + 1).to_string());
        // The sender sees "Opened", as with WhatsApp/Snapchat, unless ghost mode hides it (premium).
        if let (Ok((network, _, portal)), Some((_, remote, sender))) = (self.portal(&room_id), self.inbox.remote_of(&event_id)) {
            if network == "whatsapp" && opened == 0 {
                let wa = self.wa_of(&room_id);
                self.rt.spawn(async move { wa.mark_played(&portal, &remote, &sender).await });
            } else if network == crate::tg::NET && opened == 0 {
                self.tg_view_once_opened(&room_id, &remote);
            } else if network == crate::signal::NET && opened == 0 {
                self.sg_view_once_opened(&room_id, &remote);
            } else if network == crate::ig::NET {
                // The app's API (an account logged in as the app); the second watch is the replay.
                let ig = self.ig_of(&room_id);
                let replay = opened > 0 || c["com.omnichat.ig_replay_left"] == true;
                self.rt.spawn(async move { ig.native_visual_seen(&portal, &remote, replay).await });
            } else if network == "snapchat"
                && let Ok(msg_id) = remote.parse::<i64>()
                && let Some(kind) = crate::snap::view_update(opened)
            {
                let snap = self.snap_of(&room_id);
                let inbox = self.inbox.clone();
                let room = room_id.clone();
                let save_too = kind == crate::snap::UpdateKind::Read && self.saves_after_open(&room_id);
                inbox.update_content(&room, &remote, |v| {
                    let Some(obj) = v.get_mut("com.omnichat.snap").and_then(Value::as_object_mut) else { return false };
                    obj.insert("opened".into(), json!(true));
                    obj.insert("can_replay".into(), json!(opened + 1 < allowed));
                    true
                });
                self.rt.spawn(async move {
                    // Opened in a chat that saves in chat: saved now, as the save waited for it
                    // (if it fails, the chat keeper's next round saves it).
                    let saved = save_too && {
                        let r = snap.update_message(&portal, msg_id, crate::snap::UpdateKind::Save).await;
                        match &r {
                            Ok(()) => log::info!("snap open: saved in chat after its opening"),
                            Err(e) => log::warn!("snap open: save after opening failed, left to the chat keeper: {e}"),
                        }
                        r.is_ok()
                    };
                    if saved {
                        inbox.update_content(&room, &remote, |c| {
                            c["com.omnichat.snap"] = crate::snap::saved_after(&c["com.omnichat.snap"], true);
                            true
                        });
                    }
                });
            }
        }
        Ok(json!({ "path": path, "remaining": allowed - opened - 1 }).to_string())
    }

    /// Snapchat: saves or unsaves a chat message or Snap in the conversation (`UpdateKind::Save` / `Unsave`).
    pub fn snap_save_message(&self, room_id: String, event_id: String, save: bool) -> R<()> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network != "snapchat" {
            return Ok(());
        }
        let Some((_, remote, _)) = self.inbox.remote_of(&event_id) else {
            return Err(EngineError::msg("Message not found."));
        };
        let Some(msg_id) = crate::snap::message_id(&remote) else {
            return Err(EngineError::msg("Invalid Snapchat message ID."));
        };
        let snap = self.snap_of(&room_id);
        let kind = if save { crate::snap::UpdateKind::Save } else { crate::snap::UpdateKind::Unsave };
        self.rt
            .block_on(async move { snap.update_message(&portal, msg_id, kind).await })
            .map_err(|e| {
                // Auto-save runs unseen in the background: a refusal must at least be in the log.
                log::warn!("snapchat {}: {e}", kind.label());
                EngineError::msg(e)
            })?;
        // A message of several photos is saved whole.
        for part in crate::snap::stored_parts(&self.inbox, &room_id, msg_id) {
            let Some(event) = self.inbox.event_of(&room_id, &part) else { continue };
            // Taken out by the user: the chat keeper leaves it so (engine_chat.rs).
            let unsaved = crate::engine_chat::unsaved_key(&event);
            if save {
                let _ = self.inbox.db().execute("DELETE FROM setting WHERE key=?", [&unsaved]);
            } else {
                self.inbox.set_setting(&unsaved, "1");
            }
            self.inbox.update_content(&room_id, &part, |c| {
                if !c.is_object() {
                    return false;
                }
                c["com.omnichat.snap"] = crate::snap::saved_after(&c["com.omnichat.snap"], save);
                if save
                    && let Some(m) = c.as_object_mut() {
                        m.remove("com.omnichat.view_once");
                    }
                true
            });
        }
        Ok(())
    }

    /// Snapchat: marks every Snap of a chat not opened yet as viewed, as if each was watched
    /// (the sender sees "Opened"). Returns how many Snapchat took.
    pub fn snap_view_all(&self, room_id: String) -> R<u32> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network != "snapchat" {
            return Ok(0);
        }
        // Ghost mode never tells the sender a Snap was opened: one by one, here only.
        if self.ghost_in(&room_id, "view_once") {
            return Err(EngineError::msg("Ghost mode is on for Snaps: open them one by one."));
        }
        let snaps: Vec<(String, String)> = {
            let db = self.inbox.db();
            let mut st = db.prepare(
                "SELECT e.event_id, m.remote_id FROM event e JOIN rs_message m ON m.event_id = e.event_id
                 WHERE e.room_id=?1 AND e.sender<>?2
                   AND (e.content LIKE '%\"com.omnichat.view_once\":\"replayed\"%' OR e.content LIKE '%\"com.omnichat.view_once\":\"phone_only\"%')
                   AND e.content NOT LIKE '%\"opened\":true%' AND e.event_id NOT IN (SELECT event_id FROM hidden)
                 ORDER BY e.ts ASC LIMIT 50",
            )?;
            st.query_map(params![room_id, crate::inbox::ME], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
        };
        let mut done = 0u32;
        let mut refused = None;
        // At once (one authorization, oldest first), as Snapchat takes them in order; 50 at
        // most a time, not a whole history in one burst.
        let snaps: Vec<(String, String, i64)> = snaps.into_iter().filter_map(|(e, r)| r.parse::<i64>().ok().map(|id| (e, r, id))).collect();
        let ids: Vec<i64> = snaps.iter().map(|s| s.2).collect();
        let snap = self.snap_of(&room_id);
        let p = portal.clone();
        let results = self.rt.block_on(async move { snap.update_messages(&p, &ids, crate::snap::UpdateKind::Read).await }).map_err(|e| EngineError::msg(&e))?;
        for ((event_id, remote, _), result) in snaps.into_iter().zip(results) {
            match result {
                Ok(()) => {
                    done += 1;
                    // Viewed: what is left is the replay, as after watching it here.
                    self.inbox.set_setting(&format!("vo:{event_id}"), "1");
                    self.inbox.update_content(&room_id, &remote, |v| {
                        if let Some(obj) = v.get_mut("com.omnichat.snap").and_then(Value::as_object_mut) {
                            obj.insert("opened".into(), json!(true));
                            obj.insert("can_replay".into(), json!(true));
                        }
                        true
                    });
                }
                Err(e) => refused = Some(e),
            }
        }
        if done == 0
            && let Some(e) = refused {
                return Err(EngineError::msg(&e));
            }
        Ok(done)
    }

    /// After the last allowed opening the file is deleted (unless Ghost Mode view-once is on).
    pub fn view_once_closed(&self, room_id: String, event_id: String) -> R<()> {
        if self.ghost_in(&room_id, "view_once") {
            // Premium Ghost Mode: keep the Snap / view-once media locally and stay unseen.
            return Ok(());
        }
        let c = self.event_content(&room_id, &event_id)?;
        let allowed = if c["com.omnichat.view_once"].as_str() == Some("replayed") { 2 } else { 1 };
        let opened: i64 = self.inbox.setting(&format!("vo:{event_id}")).and_then(|v| v.parse().ok()).unwrap_or(0);
        if opened < allowed {
            // Only the accepted receipt above may set replay state.
            return Ok(());
        }
        // Kept by the chat's setting: the file stays (only the views are over).
        if let Some(path) = c["url"].as_str().and_then(|u| self.inbox.media_file(u)) {
            if self.keeps_media(&room_id) {
                self.mark_kept_here(&room_id, &event_id, &c);
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
        if let (Ok((network, _, _)), Some((_, remote, _))) = (self.portal(&room_id), self.inbox.remote_of(&event_id))
            && network == "snapchat" {
                self.inbox.update_content(&room_id, &remote, |v| {
                    v["com.omnichat.view_once"] = json!("opened");
                    if let Some(obj) = v.get_mut("com.omnichat.snap").and_then(Value::as_object_mut) {
                        obj.insert("opened".into(), json!(true));
                        obj.insert("can_replay".into(), json!(false));
                        obj.insert("viewable".into(), json!(false));
                    }
                    true
                });
            }
        Ok(())
    }

    // ---- Own WhatsApp status ----

    pub fn post_whats_app_status(&self, login_id: String, text: String, bg_argb: i64, path: String) -> R<String> {
        let media = if path.is_empty() {
            None
        } else {
            let data = std::fs::read(&path).map_err(|e| EngineError::msg(e.to_string()))?;
            Some((data, mime_of(&file_name(&path)), 0u32))
        };
        if media.is_none() && text.trim().is_empty() {
            return Err(EngineError::msg("nothing to post"));
        }
        let wa = self.wa.of(&login_id);
        self.rt.block_on(async move { wa.post_status(&text, bg_argb as u32, media).await })
    }

    // ---- Settings kept for networks still to come ----

    pub fn set_telegram_app(&self, api_id: String, api_hash: String) -> R<()> {
        self.inbox.set_setting("tg.api_id", api_id.trim());
        self.inbox.set_setting("tg.api_hash", api_hash.trim());
        Ok(())
    }
}

impl Engine {
    /// Discord friends (the people one can message), filtered by name.
    fn dc_people(&self, login_id: &str, q: &str) -> R<String> {
        let dc = self.dc.of(login_id);
        let friends = self.rt.block_on(async move { dc.friends().await })?;
        let q = q.to_lowercase();
        let out: Vec<Value> = friends
            .iter()
            .filter_map(|u| {
                let id = u["id"].as_str()?;
                let username = u["username"].as_str().unwrap_or_default();
                let name = u["global_name"].as_str().filter(|s| !s.is_empty()).unwrap_or(username);
                if !q.is_empty() && !name.to_lowercase().contains(&q) && !username.to_lowercase().contains(&q) {
                    return None;
                }
                let avatar = crate::dc::avatar_of(u);
                Some(json!({ "id": id, "name": name, "avatar_url": avatar, "identifiers": [format!("discord:{id}")] }))
            })
            .collect();
        Ok(Value::Array(out).to_string())
    }

    /// Opens the Instagram chat with an account (username, ID, a person of a chat, or a chat).
    fn ig_start_chat(&self, ig: &crate::ig::Ig, who: &str) -> R<String> {
        let login = ig.me().unwrap_or_default();
        // A chat already here: by its thread, or by a person in it.
        if who.contains('|')
            && let Ok(room) = self.inbox.db().query_row("SELECT room_id FROM room WHERE network='instagram' AND login_id=?2 AND portal_id=?1", params![who, &login], |r| r.get::<_, String>(0)) {
                return Ok(room);
            }
        if who.starts_with("@instagram_") {
            let room: Option<String> = self
                .inbox
                .db()
                .query_row("SELECT r.room_id FROM room r JOIN member m ON m.room_id=r.room_id WHERE r.network='instagram' AND r.is_dm=1 AND m.user_id=?1 AND r.login_id=?2 LIMIT 1", params![who, &login], |r| r.get(0))
                .optional()?;
            if let Some(r) = room {
                return Ok(r);
            }
        }
        let name = who.trim_start_matches("instagram:").trim_start_matches('@');
        let igid = if who.starts_with("@instagram_") {
            self.inbox.db().query_row("SELECT json_extract(extra, '$.igid') FROM profile WHERE user_id=?", [who], |r| r.get::<_, Option<String>>(0)).ok().flatten().unwrap_or_default()
        } else if !name.is_empty() && name.chars().all(|c| c.is_ascii_digit()) {
            // A search result: the account's numeric ID (people never talked to have no room yet).
            let (ig2, id) = (ig.clone(), name.to_string());
            if let Ok((key, long, title, pic)) = self.rt.block_on(async move { ig2.thread_with(&id).await }) {
                return Ok(self.ig_open_thread(ig, &key, &long, &title, &pic));
            }
            // Not an account ID after all: a username made of digits.
            self.ig_id(name)?
        } else {
            self.ig_id(name)?
        };
        if igid.is_empty() {
            return Err(EngineError::msg("couldn't open a chat with this account"));
        }
        let ig2 = ig.clone();
        let (key, long, title, pic) = self.rt.block_on(async move { ig2.thread_with(&igid).await })?;
        Ok(self.ig_open_thread(ig, &key, &long, &title, &pic))
    }

    /// The chat of a thread found through the API, filled at once (people, photo, messages)
    /// instead of waiting for the next sync.
    fn ig_open_thread(&self, ig: &crate::ig::Ig, key: &str, long: &str, title: &str, pic: &str) -> String {
        let room = ig.room_of_thread(key, long, title, pic);
        let (ig, r) = (ig.clone(), room.clone());
        // The thread's GraphQL ID: from the room (a known chat keeps the sync's IDs).
        let gkey = self.inbox.portal(&room).map(|p| p.2.split('|').next().unwrap_or_default().to_string()).unwrap_or_else(|| key.to_string());
        self.rt.spawn(async move { ig.backfill(&r, &gkey).await });
        room
    }

    /// The WhatsApp chat of a room (other networks: not yet).
    pub(crate) fn wa_chat(&self, room: &str) -> R<String> {
        let (network, _, portal) = self.portal(room)?;
        if network != "whatsapp" {
            return Err(not_here(&network));
        }
        Ok(portal)
    }

    pub(crate) fn event_content(&self, room: &str, event: &str) -> R<Value> {
        let c: Option<String> = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=? AND room_id=?", [event, room], |r| r.get(0)).optional()?;
        Ok(c.and_then(|c| serde_json::from_str(&c).ok()).unwrap_or(json!({})))
    }

    /// People of the network's one-to-one chats, as the app's contact list reads them.
    /// The account ID to filter people by: "" for every account; None for an account named
    /// but not logged in here, whose people are none (never every account's).
    fn login_or_all(&self, network: &str, login_id: &str) -> Option<String> {
        if login_id.is_empty() {
            return Some(String::new());
        }
        fn paired<T: crate::accounts::Account>(a: Option<T>) -> Option<String> {
            a.filter(|a| a.is_paired()).and_then(|a| a.login_id()).filter(|l| !l.is_empty())
        }
        match network {
            "whatsapp" => paired(self.wa.known(login_id)),
            "telegram" => paired(self.tg.known(login_id)),
            "instagram" => paired(self.ig.known(login_id)),
            // Chats are filed under the account's ID: that one only.
            _ => Some(login_id.to_string()),
        }
    }

    /// The people of the one-to-one chats, once each (two accounts may talk to the same
    /// person), the latest chat first; `login` ("" for all) keeps one account's. A chat of the
    /// private space gives nothing, open or not: not its name, picture or ID either.
    fn known_people(&self, network: &str, query: &str, login: &str) -> R<Vec<Value>> {
        let db = self.inbox.db();
        let mut st = db.prepare(
            "SELECT room_id, portal_id, name, avatar FROM room WHERE network=?1 AND is_dm=1 AND (?3='' OR login_id=?3)
               AND (?2='' OR name LIKE '%'||?2||'%' OR portal_id LIKE '%'||?2||'%')
             ORDER BY last_ts DESC LIMIT 500",
        )?;
        let rows = st.query_map(params![network, query, login], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))?;
        let mut seen = std::collections::HashSet::new();
        Ok(rows
            .flatten()
            // The private space's people are not suggested (whatever the session).
            .filter(|(room, portal, _, _)| !self.inbox.private.has(room) && seen.insert(portal.clone()))
            .map(|(room, portal, name, avatar)| {
                let phone = portal.split('@').next().unwrap_or_default().to_string();
                let ids = if portal.ends_with("@s.whatsapp.net") { json!([format!("tel:+{phone}")]) } else { json!([]) };
                json!({
                    "id": portal, "name": if name.is_empty() { format!("+{phone}") } else { name },
                    "avatar_url": avatar, "identifiers": ids, "mxid": Inbox::user_id(network, &portal), "dm_room_mxid": room,
                })
            })
            .collect())
    }
}

/// Adds the people a network found to a list, leaving out those already in it (same ID).
fn merge_people(out: &mut Vec<Value>, found: Vec<Value>) {
    for p in found {
        if !out.iter().any(|o| o["id"] == p["id"]) {
            out.push(p);
        }
    }
}

/// How many times view once media may be opened here, from its `com.omnichat.view_once`:
/// once, or twice for a Snap (its one replay); an opened one only in Premium Ghost Mode.
pub(crate) fn view_once_allowed(state: Option<&str>, ghost: bool) -> i64 {
    match state {
        Some("viewed") => 1,
        Some("replayed") => 2,
        Some("opened") if ghost => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn concurrent_openings_are_rejected_per_message_and_released_on_drop() {
        let first = super::Opening::begin("test-first").unwrap();
        assert!(super::Opening::begin("test-first").is_err());
        assert!(super::Opening::begin("test-other").is_ok());
        drop(first);
        assert!(super::Opening::begin("test-first").is_ok());
    }

    #[test]
    fn jids() {
        assert_eq!(super::wa_jid("@whatsapp_33611111111_s.whatsapp.net:omni.local"), "33611111111@s.whatsapp.net");
        assert_eq!(super::wa_jid("@whatsapp_1234_lid:omni.local"), "1234@lid");
        assert_eq!(super::wa_jid("33611111111@s.whatsapp.net"), "33611111111@s.whatsapp.net");
    }
}
