//! The engine's side of paired devices (link/): pairing, the device list, and what happens
//! once a PC is paired with the phone (its accounts come over: see `link_paired_pc`).

use std::time::Duration;

use base64::Engine as _;
use serde_json::{Map, Value, json};

use crate::accounts::Account;
use crate::engine::{Engine, EngineError};

/// How a network's account reaches the paired computer.
fn mode_of(network: &str, snap_clone: bool) -> &'static str {
    match network {
        // The same login on both: its cookies are copied (and sent again when they change).
        "instagram" | "messenger" | "tiktok" => "clone",
        "snapchat" if snap_clone => "clone",
        // A login of the computer's own, which the phone approves (official QR logins).
        "telegram" | "discord" => "new",
        // Can't be shared or copied: the computer goes through the phone.
        _ => "hosted",
    }
}

/// Per-account settings copied with a cloned login, besides the cookies: the device IDs and
/// browser the network already knows, so the computer looks like the same device.
fn identity_keys(network: &str) -> &'static [&'static str] {
    match network {
        "instagram" => &["device", "browser", "username", "mypic"],
        "tiktok" => &["device", "browser", "username", "mypic"],
        "messenger" => &["browser", "region"],
        _ => &[],
    }
}

/// Snapchat's login files (cookies, and the Fidelius key that decrypts its messages).
const SNAP_FILES: &[&str] = &["snapchat-session.json", "snapchat-fidelius.json"];

/// One of SNAP_FILES as an account's slot keeps it ("snapchat-session-2.json" for slot 2).
fn snap_file(name: &str, slot: u32) -> String {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    crate::accounts::slot_file(stem, ext, slot)
}

type R<T> = Result<T, EngineError>;

fn err(e: impl Into<String>) -> EngineError {
    EngineError::Failed(e.into())
}

fn unhex32(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    if s.len() != 64 {
        return None;
    }
    let v: Option<Vec<u8>> = (0..64).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect();
    v?.try_into().ok()
}

#[uniffi::export]
impl Engine {
    /// This device's name, as the paired device shows it ("Pixel 8", "Office PC").
    pub fn link_set_name(&self, name: String) {
        self.link.set_name(&name);
    }

    /// Computer: the text of a QR code for the phone to scan, valid 60 seconds. What follows
    /// comes as "link" changes: `{state: "confirm", code, name}` (show the 6-digit code; the
    /// user confirms on the phone), `{state: "paired"}`, then the accounts coming over
    /// (`{state: "transfer", ...}`). A pairing can also end: `{state: "rejected", why}` (refused
    /// on the phone, expired, connection lost), `{state: "outdated"}` (the phone's Mosaik is too
    /// old: it must be updated) or `{state: "leaked"}` (a second device used the code: show a new
    /// one; a pairing made with the first is undone).
    pub fn link_pair_offer(&self) -> R<String> {
        self.link.pair_offer().map_err(err)
    }

    /// Phone: connects to the computer of a scanned QR code. Returns `{code, name}`: the
    /// 6-digit code ("123 456") to compare with the computer's screen, and the computer's name.
    /// Nothing is stored yet. If the computer ends it meanwhile: `{state: "rejected", why}`.
    pub fn link_pair_scan(&self, qr: String) -> R<String> {
        let (code, name) = self.link.pair_scan(&qr).map_err(err)?;
        Ok(json!({ "code": code, "name": name }).to_string())
    }

    /// The user compared the codes. Phone: yes confirms, and returns once the computer took it
    /// (only then is the computer stored, and it gets this phone's accounts); no ends the
    /// pairing on both. Computer: no ("not my phone") ends it on both; yes is the phone's.
    pub fn link_pair_confirm(&self, ok: bool) -> R<()> {
        self.link.pair_confirm(ok).map_err(err)
    }

    /// The paired devices: `[{id, name, platform, online, via ("lan"/"relay"), added_ms, last_ms}]`.
    pub fn link_devices(&self) -> String {
        self.link.devices_json()
    }

    /// Removes a paired device. On the phone, the computer loses the accounts it got from it
    /// and its Telegram login; on the computer, the same as the phone removing it.
    pub fn link_unpair(&self, device_id: String) -> R<()> {
        if !self.link.devices().iter().any(|d| d.id == device_id) {
            return Err(err("no such device"));
        }
        if self.link.role().as_deref() == Some("phone") {
            self.link_revoke_on_phone(&device_id);
        }
        self.link.forget(&device_id, true);
        Ok(())
    }

    /// The relay's address (`wss://…`, or `ws://127.0.0.1:8787` for a local test); "" for the
    /// default one.
    pub fn link_set_relay(&self, url: String) {
        self.inbox.set_setting("link.relay", url.trim());
    }

    /// Whether to look for the other device on the local network (off: the relay only).
    pub fn link_set_lan(&self, on: bool) {
        self.inbox.set_setting("link.lan", if on { "" } else { "off" });
    }

    /// The network changed or the app came to the front: reconnect the paired device now.
    pub fn link_wake(&self) {
        self.link.wake();
    }

    /// Computer: calls a method of the paired phone's engine by name (arguments as JSON),
    /// waiting up to `timeout_ms`. Fails at once when the phone is offline.
    pub fn link_call(&self, method: String, args_json: String, timeout_ms: i64) -> R<String> {
        let args: serde_json::Value = serde_json::from_str(&args_json).map_err(|e| err(e.to_string()))?;
        let t = std::time::Duration::from_millis(timeout_ms.clamp(1_000, 600_000) as u64);
        self.link.call(&method, args, t).map(|v| v.to_string()).map_err(err)
    }

    /// Computer: takes the paired phone's settings. The engine's own (ghost mode, Snapchat's
    /// automatic saving, Labs) apply here at once, those this computer's plan allows; the app's
    /// (theme, Snaps in "All"…, as `set_shared_prefs` keeps them on the phone) come back for the
    /// app to apply: `{app: {...}, applied: ["ghost", ...]}`.
    pub fn link_import_settings(&self) -> R<String> {
        if self.link.role().as_deref() != Some("pc") {
            return Err(err("no phone is paired with this computer"));
        }
        let v = self.link.call("link_settings", json!({}), Duration::from_secs(30)).map_err(err)?;
        let s: Value = serde_json::from_str(v.as_str().unwrap_or("{}")).unwrap_or_default();
        let mut applied = Vec::new();
        if s["ghost"].is_object() && self.set_ghost(s["ghost"].to_string()).is_ok() {
            applied.push("ghost");
        }
        if s["snap_auto_save"].is_object() && self.set_snap_auto_save(s["snap_auto_save"].to_string()).is_ok() {
            applied.push("snap_auto_save");
        }
        if let Some(labs) = s["labs"].as_object() {
            for (name, on) in labs {
                let _ = self.set_lab(name.clone(), on.as_bool() == Some(true));
            }
            applied.push("labs");
        }
        let app = if s["app"].is_object() { s["app"].clone() } else { json!({}) };
        log::info!("link: the phone's settings taken ({})", applied.join(", "));
        Ok(json!({ "app": app, "applied": applied }).to_string())
    }

    /// Computer: gets the phone's accounts again (those already here are kept).
    pub fn link_transfer(&self) -> R<()> {
        if self.link.role().as_deref() != Some("pc") {
            return Err(err("no phone is paired with this computer"));
        }
        self.link_transfer_all()
    }

    /// Computer: the Telegram password the "telegram_password" change asked for (the account
    /// has two-step verification). Ends that Telegram login.
    pub fn link_telegram_password(&self, slot: u32, password: String) -> R<()> {
        let tg = self.tg.slot(slot).ok_or_else(|| err("no such Telegram login"))?;
        let t2 = tg.clone();
        match self.rt.block_on(async move { t2.login_password(&password).await })? {
            crate::tg::Step::Done => {
                let id = self.finish_login("telegram", slot)?;
                self.link_remember("telegram", &id, "new");
                self.inbox.emit("accounts", "", "", "telegram", None);
                Ok(())
            }
            _ => Err(err("Telegram asked for something else")),
        }
    }

    /// Computer: the key (64 hex digits, kept in the system's keyring) that seals the
    /// logins stored here. Call it right after opening the engine, before `start`.
    pub fn link_set_vault_key(&self, key_hex: String) -> R<()> {
        let k = unhex32(&key_hex).ok_or_else(|| err("the vault key must be 64 hex digits"))?;
        self.inbox.set_vault(k);
        Ok(())
    }
}

// Not exported to the app: the computer's own shell (desktop/src-tauri) calls it.
impl Engine {
    /// Computer: whether logins sealed with the keyring's key are stored here. Without the key
    /// they can't be opened, so the engine must not run on them (every account would look
    /// logged out, and new logins would be kept in the clear).
    pub fn has_sealed_logins(&self) -> bool {
        self.inbox.has_sealed()
    }
}

// ---- The phone's side: what the paired computer asks for ----

#[uniffi::export]
impl Engine {
    /// Phone: the app's settings a paired computer may take (its theme, Snaps in "All"…), as
    /// JSON; the app sets them again when they change. Engine settings aren't in it.
    pub fn set_shared_prefs(&self, prefs_json: String) {
        if serde_json::from_str::<Value>(&prefs_json).is_ok_and(|v| v.is_object()) {
            self.inbox.set_setting("link.shared_prefs", &prefs_json);
        }
    }

    /// Phone: the settings the paired computer takes (`link_import_settings`): the app's
    /// (`set_shared_prefs`), ghost mode, Snapchat's automatic saving and Labs.
    pub fn link_settings(&self) -> R<String> {
        let parsed = |k: &str| self.inbox.setting(k).and_then(|s| serde_json::from_str::<Value>(&s).ok()).unwrap_or(Value::Null);
        let labs: Value = serde_json::from_str(&self.labs()).unwrap_or_default();
        Ok(json!({
            "app": parsed("link.shared_prefs"),
            "ghost": parsed("ghost"),
            "snap_auto_save": parsed("snap_auto_save"),
            "labs": labs,
        })
        .to_string())
    }

    /// Phone: its Premium for the paired computer (`install`: the computer's install ID), as JSON
    /// `{key?, gift?}`: its licence key while it works here, and a token of its given Premium
    /// (welcome days, rewards) the server made for the computer (premium::share_with). A licence
    /// the computer holds (`key`), when this phone has none, is activated here too: one bought
    /// on the computer reaches the phone. The server keeps the limits (devices per licence,
    /// devices sharing the given Premium).
    pub fn link_premium(&self, install: String, key: String) -> R<String> {
        self.link_phone_only()?;
        if install.len() != 32 || !install.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(err("bad install ID"));
        }
        let key = key.trim().to_string();
        if !key.is_empty() && key.len() <= 40 && crate::premium::own_key(&self.dir).is_empty() {
            match self.premium_activate(key) {
                Ok(()) => self.inbox.emit("premium", "", "", "", None),
                Err(e) => log::info!("premium: the computer's licence didn't open here: {e}"),
            }
        }
        Ok(self.rt.block_on(crate::premium::share_with(&self.dir, &install)).to_string())
    }

    /// Phone: the accounts a paired computer gets, and how: `[{network, login_id, name, mode}]`
    /// (mode "clone", "new" or "hosted").
    pub fn link_accounts(&self) -> R<String> {
        self.link_phone_only()?;
        let snap_clone = crate::link::snap_clone(&self.inbox);
        let nets: Value = serde_json::from_str(&self.networks()?).unwrap_or(Value::Null);
        let mut out = vec![];
        for n in nets.as_array().into_iter().flatten() {
            let net = n["id"].as_str().unwrap_or("");
            for l in n["logins"].as_array().into_iter().flatten() {
                let id = l["id"].as_str().unwrap_or("");
                let mode = mode_of(net, snap_clone);
                // Demo data (an emulator): its chats show on the computer, nothing else comes.
                if (net == "sms" || !id.is_empty()) && (id != "demo" || mode == "hosted") {
                    out.push(json!({ "network": net, "login_id": id, "name": l["name"], "mode": mode, "state": l["state"] }));
                }
            }
        }
        Ok(Value::Array(out).to_string())
    }

    /// Phone: a login to copy to the paired computer (`{settings, files}`), for the networks
    /// whose login is shared ("clone").
    pub fn link_export_session(&self, network: String, login_id: String) -> R<String> {
        self.link_phone_only()?;
        if login_id.is_empty() || self.hidden_account(&network, &login_id) {
            return Err(err("no such account"));
        }
        let snap_clone = crate::link::snap_clone(&self.inbox);
        // Snapchat goes through the phone unless the computer asks for the phone's own login
        // ("Log in here", `link_snap_here`): a login of the computer's own would hold another
        // key, and the two would take the chats' key from each other.
        if mode_of(&network, snap_clone) != "clone" && network != "snapchat" {
            return Err(err(format!("{network} is not copied to the computer")));
        }
        let mut settings = Map::new();
        let mut files = Map::new();
        let key = |name: &str| -> String {
            match network.as_str() {
                "instagram" => self.ig.of(&login_id).skey(name),
                "tiktok" => self.tt.of(&login_id).key(name),
                _ => self.msgr.of(&login_id).key(name),
            }
        };
        if network == "snapchat" {
            // Sent under the first account's names, read from this account's own files.
            let slot = self.snap.of(&login_id).slot();
            for f in SNAP_FILES {
                let b = crate::at_rest::read_file(&self.dir.join(snap_file(f, slot))).map_err(|e| err(format!("{f}: {e}")))?;
                files.insert(f.to_string(), Value::String(base64::engine::general_purpose::STANDARD.encode(b)));
            }
        } else {
            let cookies = self.inbox.setting(&key("cookies")).filter(|c| !c.is_empty()).ok_or_else(|| err(format!("{network} is not logged in")))?;
            settings.insert("cookies".into(), Value::String(cookies));
            for k in identity_keys(&network) {
                if let Some(v) = self.inbox.setting(&key(k)).filter(|v| !v.is_empty()) {
                    settings.insert(k.to_string(), Value::String(v));
                }
            }
        }
        Ok(json!({ "network": network, "settings": settings, "files": files }).to_string())
    }

    /// Computer: Snapchat here without the phone, with the phone's own login and key (copied),
    /// never a login of its own: Snapchat keeps one key for reading the chats outside the
    /// phone app, and two would take it from each other. Returns the account's ID.
    pub fn link_snap_here(&self, login_id: String) -> R<String> {
        if self.link.role().as_deref() != Some("pc") {
            return Err(err("this computer isn't paired with a phone"));
        }
        let id = self.link_clone("snapchat", &login_id)?;
        self.link_remember("snapchat", &id, "clone");
        self.link_unhost("snapchat");
        self.inbox.emit("accounts", "", "", "snapchat", None);
        Ok(id)
    }

    /// Phone: lets the paired computer into Telegram with its login token (base64). Returns
    /// nothing; the new login is ended when the computer is removed.
    pub fn link_accept_telegram(&self, login_id: String, token_b64: String, device_id: String) -> R<()> {
        self.link_phone_only()?;
        if login_id.is_empty() || self.hidden_account("telegram", &login_id) {
            return Err(err("no such account"));
        }
        // Kept under the computer's own ID, to end that login when it is removed.
        if !self.link.devices().iter().any(|d| d.id == device_id) {
            return Err(err("no such computer"));
        }
        let token = base64::engine::general_purpose::STANDARD.decode(token_b64.trim()).map_err(|e| err(e.to_string()))?;
        let tg = self.tg.of(&login_id);
        let hash = self.rt.block_on(async move { tg.accept_login_token(&token).await })?;
        // Kept to end that login when the computer is removed.
        let k = format!("link.tg_auth.{device_id}");
        let mut list: Vec<(String, i64)> = self.inbox.setting(&k).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        list.retain(|(l, _)| l != &login_id);
        list.push((login_id, hash));
        self.inbox.set_setting(&k, &serde_json::to_string(&list).unwrap_or_default());
        Ok(())
    }

    /// Phone: the chats of the networks it runs for the computer: `[[room_id, network, last_ts]]`.
    pub fn link_hosted_rooms(&self) -> R<String> {
        self.link_phone_only()?;
        Ok(serde_json::to_string(&self.link_rooms_shared()).unwrap_or_default())
    }

    /// Phone: a hosted chat's rows for the computer's copy (see `Inbox::export_room_rows`).
    pub fn link_room_rows(&self, room_id: String, before_ts: i64, limit: i64, event_id: String) -> R<String> {
        self.link_phone_only()?;
        match self.inbox.shared_network_of(&room_id, &event_id) {
            Some(n) if crate::link::hosted_networks(&self.inbox).contains(&n.as_str()) => {}
            None => return Err(err("no such chat")),
            Some(n) => return Err(err(format!("{n} chats are not shared this way"))),
        }
        Ok(self.inbox.export_room_rows(&room_id, before_ts, limit, &event_id).to_string())
    }

    /// Phone: a picture, video or voice note of a hosted chat for the computer:
    /// `{data (base64), mime, name}`.
    pub fn link_media(&self, uri: String) -> R<String> {
        self.link_phone_only()?;
        if self.inbox.private_media(&uri) {
            return Err(err("no such file"));
        }
        let path = self.media_path(uri)?;
        let data = std::fs::read(&path).map_err(|e| err(e.to_string()))?;
        if data.len() > 60 << 20 {
            return Err(err("too large to send to the computer"));
        }
        let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        Ok(json!({ "data": base64::engine::general_purpose::STANDARD.encode(data), "name": name }).to_string())
    }

    /// Phone: lets the paired computer into Discord (the fingerprint of its discord.com/ra/ code).
    pub fn link_accept_discord(&self, login_id: String, fingerprint: String) -> R<()> {
        self.link_phone_only()?;
        if login_id.is_empty() || self.hidden_account("discord", &login_id) {
            return Err(err("no such account"));
        }
        let dc = self.dc.of(&login_id);
        self.rt.block_on(async move { dc.approve_remote_auth(&fingerprint).await })
    }
}

/// The pause between two logins the computer takes from the phone: 8 to 20 s.
fn link_pause() -> Duration {
    crate::client_id::jitter(Duration::from_secs(14), 0.43)
}

impl Engine {
    /// Computer: takes the paired phone's Premium (`link_premium`): its licence key when this
    /// computer's own doesn't work, and the token of its given Premium (dropped when the phone
    /// has no days left). Gives the phone this computer's licence key the same way. At most
    /// every 6 hours once it worked (the tokens last two weeks).
    pub(crate) fn link_premium_sync(&self) {
        static LAST: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
        if self.link.role().as_deref() != Some("pc") || !self.link.host_online() {
            return;
        }
        if LAST.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| t.elapsed() < Duration::from_secs(6 * 3600)) {
            return;
        }
        let mine = crate::premium::own_key(&self.dir);
        let args = json!({ "install": crate::premium::install_id(&self.dir), "key": if crate::premium::paid_active(&self.dir) { mine.clone() } else { String::new() } });
        let v = match self.link.call("link_premium", args, Duration::from_secs(60)) {
            Ok(v) => v,
            Err(e) => {
                log::info!("premium: the phone's Premium wasn't read: {e}");
                return;
            }
        };
        let Some(v) = v.as_str().and_then(|s| serde_json::from_str::<Value>(s).ok()) else { return };
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
        if let Some(k) = v["key"].as_str().filter(|k| !k.is_empty())
            && k != mine
            && !crate::premium::paid_active(&self.dir)
            && let Err(e) = self.premium_activate(k.to_string())
        {
            log::info!("premium: the phone's licence didn't open here: {e}");
        }
        match (v["gift"].as_str(), v.get("gift_error")) {
            (Some(t), _) => {
                if let Err(e) = crate::premium::keep_shared(&self.dir, t) {
                    log::warn!("premium: the phone's shared Premium was refused: {e}");
                }
            }
            // Refused by the server (too many devices…): the token kept stays until it ends.
            (None, Some(e)) => log::info!("premium: the phone's Premium wasn't shared: {e}"),
            (None, None) => {
                let _ = crate::premium::keep_shared(&self.dir, "");
            }
        }
        self.inbox.emit("premium", "", "", "", None);
    }

    fn link_phone_only(&self) -> R<()> {
        if self.link.role().as_deref() != Some("phone") || self.link.devices().is_empty() {
            return Err(err("no computer is paired with this phone"));
        }
        Ok(())
    }

    fn link_progress(&self, network: &str, login: &str, status: &str, detail: &str) {
        self.inbox.emit("link", "", "", network, Some(json!({ "state": "transfer", "network": network, "login_id": login, "status": status, "detail": detail })));
    }

    /// The computer was just paired with the phone: its accounts come over.
    pub(crate) fn link_paired_pc(&self, phone: &str) {
        log::info!("link: paired with {phone}, getting its accounts");
        if let Err(e) = self.link_transfer_all() {
            self.link_progress("", "", "error", &e.to_string());
        }
    }

    /// Computer: gets every account of the phone, each the way its network allows.
    pub(crate) fn link_transfer_all(&self) -> R<()> {
        let call = |m: &str, a: Value| self.link.call(m, a, Duration::from_secs(60)).map_err(err);
        let list = call("link_accounts", json!({}))?;
        let list: Vec<Value> = serde_json::from_str(list.as_str().unwrap_or("[]")).unwrap_or_default();
        let mut hosted = vec![];
        // Accounts this computer has already (a second transfer keeps them).
        let nets: Value = serde_json::from_str(&self.networks()?).unwrap_or(Value::Null);
        let here: Vec<(String, String)> = nets
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|n| {
                let net = n["id"].as_str().unwrap_or("").to_string();
                n["logins"].as_array().cloned().unwrap_or_default().into_iter().filter(|l| l["via_phone"] != true).map(move |l| (net.clone(), l["id"].as_str().unwrap_or("").to_string()))
            })
            .collect();
        let mut logged_in = false;
        for a in &list {
            let (net, login, mode) = (a["network"].as_str().unwrap_or(""), a["login_id"].as_str().unwrap_or(""), a["mode"].as_str().unwrap_or(""));
            if mode != "hosted" && here.iter().any(|(n, id)| n == net && id == login) {
                self.link_progress(net, login, "done", "already");
                continue;
            }
            // Logins one after the other from the same address look automated: a pause first.
            if mode != "hosted" && std::mem::replace(&mut logged_in, true) {
                std::thread::sleep(link_pause());
            }
            self.link_progress(net, login, "working", mode);
            let r = match mode {
                "clone" => self.link_clone(net, login),
                "new" if net == "telegram" => self.link_telegram(login),
                "new" if net == "discord" => self.link_discord(login),
                _ => {
                    hosted.push(net.to_string());
                    Ok(String::new())
                }
            };
            match r {
                Ok(id) => {
                    if mode != "hosted" {
                        self.link_remember(net, &id, mode);
                    }
                    self.link_progress(net, login, "done", mode);
                }
                Err(e) => {
                    log::warn!("link: {net} not transferred: {e}");
                    self.link_progress(net, login, "error", &e.to_string());
                }
            }
        }
        hosted.sort();
        hosted.dedup();
        self.inbox.set_setting("link.hosted", &hosted.join(","));
        let hosted_accounts: Vec<&Value> = list.iter().filter(|a| a["mode"] == "hosted").collect();
        self.inbox.set_setting("link.hosted_accounts", &serde_json::to_string(&hosted_accounts).unwrap_or_default());
        self.link_hosted_sync();
        for n in ["instagram", "messenger", "tiktok", "snapchat", "telegram", "discord"] {
            self.inbox.emit("accounts", "", "", n, None);
        }
        self.inbox.emit("link", "", "", "", Some(json!({ "state": "transfer_done", "count": list.len() })));
        Ok(())
    }

    /// The accounts this computer got from the phone, to remove them with it.
    /// A copied account the user logged out of on this computer: no longer taken again.
    pub(crate) fn link_forget_copied(&self, network: &str, login: &str) {
        let Some(s) = self.inbox.setting("link.copied").filter(|s| !s.is_empty()) else { return };
        let mut l: Vec<(String, String, String)> = serde_json::from_str(&s).unwrap_or_default();
        let n = l.len();
        l.retain(|(net, id, _)| !(net == network && id == login));
        if l.len() != n {
            self.inbox.set_setting("link.copied", &serde_json::to_string(&l).unwrap_or_default());
        }
    }

    /// Computer: a shared login (the phone's cookies) that its network logged out is taken
    /// again from the phone. At most once an hour per account, and only while the phone's own
    /// login works: a checkpoint is the user's to clear, never something to retry.
    pub(crate) fn link_heal(&self) {
        if self.link.role().as_deref() != Some("pc") || !self.link.host_online() {
            return;
        }
        let copied: Vec<(String, String, String)> = self.inbox.setting("link.copied").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let nets: Value = self.networks().ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        let alive = |net: &str, id: &str| {
            nets.as_array().into_iter().flatten().filter(|n| n["id"] == net).flat_map(|n| n["logins"].as_array().cloned().unwrap_or_default()).any(|l| {
                let st = l["state"].as_str().unwrap_or("").to_uppercase();
                l["id"] == id && !st.contains("LOGGED_OUT") && !st.contains("BAD_CREDENTIALS")
            })
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let stale: Vec<(String, String)> = copied
            .into_iter()
            .filter(|(net, id, mode)| mode == "clone" && !alive(net, id))
            .filter(|(net, id, _)| {
                let k = format!("link.heal.{net}.{id}");
                let last: u64 = self.inbox.setting(&k).and_then(|s| s.parse().ok()).unwrap_or(0);
                now.saturating_sub(last) >= 3600
            })
            .map(|(net, id, _)| (net, id))
            .collect();
        if stale.is_empty() {
            return;
        }
        let Ok(list) = self.link.call("link_accounts", json!({}), Duration::from_secs(30)) else { return };
        let list: Vec<Value> = serde_json::from_str(list.as_str().unwrap_or("[]")).unwrap_or_default();
        let mut logged_in = false;
        for (net, id) in stale {
            self.inbox.set_setting(&format!("link.heal.{net}.{id}"), &now.to_string());
            let ok_on_phone = list.iter().any(|a| a["network"] == net.as_str() && a["login_id"] == id.as_str() && a["state"] == "CONNECTED");
            if !ok_on_phone {
                log::info!("link: {net} logged out here and not connected on the phone: left as it is");
                continue;
            }
            if std::mem::replace(&mut logged_in, true) {
                std::thread::sleep(link_pause());
            }
            log::info!("link: {net} logged out here, taking the phone's login again");
            self.link_progress(&net, &id, "working", "clone");
            match self.link_clone(&net, &id) {
                Ok(new_id) => {
                    self.link_remember(&net, &new_id, "clone");
                    self.link_progress(&net, &id, "done", "clone");
                }
                Err(e) => {
                    log::warn!("link: {net} not taken again: {e}");
                    self.link_progress(&net, &id, "error", &e.to_string());
                }
            }
            self.inbox.emit("accounts", "", "", &net, None);
        }
    }

    fn link_remember(&self, network: &str, login: &str, mode: &str) {
        let mut l: Vec<(String, String, String)> = self.inbox.setting("link.copied").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        l.retain(|(n, id, _)| !(n == network && id == login));
        l.push((network.into(), login.into(), mode.into()));
        self.inbox.set_setting("link.copied", &serde_json::to_string(&l).unwrap_or_default());
    }

    /// A shared login: the phone's cookies and device identity, then connect as usual.
    fn link_clone(&self, network: &str, login: &str) -> R<String> {
        let blob = self.link.call("link_export_session", json!({ "network": network, "login_id": login }), Duration::from_secs(60)).map_err(err)?;
        let blob: Value = serde_json::from_str(blob.as_str().unwrap_or("{}")).map_err(|e| err(e.to_string()))?;
        let get = |k: &str| blob["settings"][k].as_str().unwrap_or("").to_string();
        let cookies = get("cookies");
        match network {
            "instagram" => {
                let slot = self.login_slot("instagram")?;
                let ig = self.ig.slot(slot).ok_or_else(|| err("no Instagram slot"))?;
                for k in identity_keys(network) {
                    self.inbox.set_setting(&ig.skey(k), &get(k));
                }
                let ig2 = ig.clone();
                self.rt.block_on(async move { ig2.connect(Some(cookies)).await })?;
                self.finish_login("instagram", slot)
            }
            "tiktok" => {
                let slot = self.login_slot("tiktok")?;
                let tt = self.tt.slot(slot).ok_or_else(|| err("no TikTok slot"))?;
                for k in identity_keys(network) {
                    self.inbox.set_setting(&tt.key(k), &get(k));
                }
                self.rt.block_on(async move { tt.connect(Some(cookies)).await })?;
                self.finish_login("tiktok", slot)
            }
            "messenger" => {
                if self.msgr.paired().iter().any(|a| a.me().as_deref() == Some(login)) {
                    return Err(err("This account is already connected."));
                }
                let slot = self.login_slot("messenger")?;
                let msgr = self.msgr.slot(slot).ok_or_else(|| err("no Messenger slot"))?;
                for k in identity_keys(network) {
                    self.inbox.set_setting(&msgr.key(k), &get(k));
                }
                // The encrypted chats get a device of this computer's own (registered on connect).
                let m2 = msgr.clone();
                self.rt.block_on(async move { m2.connect(Some(cookies)).await })?;
                self.inbox.emit("accounts", "", "", "messenger", None);
                Ok(msgr.me().unwrap_or_default())
            }
            "snapchat" => {
                // Taken again into the slot it had here, else into a new one.
                let slot = match self.snap.all().into_iter().find(|a| a.login_id().as_deref() == Some(login)) {
                    Some(a) => a.slot(),
                    None => self.login_slot("snapchat")?,
                };
                for f in SNAP_FILES {
                    let b64 = blob["files"][*f].as_str().ok_or_else(|| err(format!("{f} missing")))?;
                    let b = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| err(e.to_string()))?;
                    crate::at_rest::write_file(&self.dir.join(snap_file(f, slot)), &b).map_err(|e| err(e.to_string()))?;
                }
                self.snap_reload(slot)
            }
            _ => Err(err(format!("{network} can't be copied"))),
        }
    }

    // ---- Computer: the chats the phone runs ----

    fn hosted(&self) -> Vec<String> {
        if self.link.role().as_deref() != Some("pc") {
            return vec![];
        }
        self.inbox.setting("link.hosted").unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(String::from).collect()
    }

    fn copy_room(&self, room: &str, before_ts: i64, limit: i64, event: &str) -> R<()> {
        let args = json!({ "room_id": room, "before_ts": before_ts, "limit": limit, "event_id": event });
        let rows = self.link.call("link_room_rows", args, Duration::from_secs(60)).map_err(err)?;
        let rows: Value = serde_json::from_str(rows.as_str().unwrap_or("null")).map_err(|e| err(e.to_string()))?;
        self.inbox.import_room_rows(room, &rows);
        Ok(())
    }

    /// Brings the copy of the phone's hosted chats up to date (after pairing, after reconnecting).
    pub(crate) fn link_hosted_sync(&self) {
        let hosted = self.hosted();
        if hosted.is_empty() || !self.link.host_online() {
            return;
        }
        let Ok(list) = self.link.call("link_hosted_rooms", json!({}), Duration::from_secs(60)) else { return };
        // A list that doesn't read is not an empty one: nothing is forgotten on it.
        let Some(list) = list.as_str().and_then(|l| serde_json::from_str::<Vec<(String, String, i64)>>(l).ok()) else {
            log::warn!("link: the phone's chat list did not read");
            return;
        };
        let nets: Vec<&str> = hosted.iter().map(String::as_str).collect();
        let here: std::collections::HashMap<String, i64> = self.inbox.rooms_of(&nets).into_iter().map(|(r, _, t)| (r, t)).collect();
        for (room, _, ts) in &list {
            if here.get(room) != Some(ts) {
                if let Err(e) = self.copy_room(room, 0, 30, "") {
                    log::info!("link: chat copy stopped: {e}");
                    return;
                }
                self.inbox.emit("room", room, "", "", None);
            }
        }
        // Chats the phone no longer has.
        for room in here.keys().filter(|r| !list.iter().any(|(x, _, _)| x == *r)) {
            self.inbox.forget_room(room);
            self.inbox.emit("room", room, "", "", None);
        }
    }

    /// A change from the phone in a hosted chat: copy what changed, then tell the app.
    pub(crate) fn link_remote_change(&self, change: &str) {
        let Ok(v) = serde_json::from_str::<Value>(change) else { return };
        if v["kind"] == "call"
            && let Some(id) = v["data"]["id"].as_str()
        {
            self.link.voice.seen(id, v["data"]["state"] == "ended");
        }
        let room = v["room_id"].as_str().unwrap_or("");
        // A chat the phone no longer shares (deleted, or moved to its private space): its copy goes.
        if !room.is_empty() && v["kind"] == "room_deleted" {
            self.inbox.forget_room(room);
            self.inbox.emit_raw(change);
            return;
        }
        if !room.is_empty() && v["kind"] != "typing" && v["kind"] != "presence" {
            let ev = v["event_id"].as_str().unwrap_or("");
            if let Err(e) = self.copy_room(room, 0, 20, ev) {
                log::info!("link: change not copied: {e}");
            }
        }
        self.inbox.emit_raw(change);
    }

    /// Computer: a network the phone ran for it now has a login of this computer's own (the
    /// user logged in here rather than through the phone): the phone no longer runs it. The
    /// chats copied from the phone stay: the computer's own login keeps them up to date.
    pub(crate) fn link_unhost(&self, network: &str) {
        let mut hosted = self.hosted();
        if !hosted.iter().any(|n| n == network) {
            return;
        }
        hosted.retain(|n| n != network);
        self.inbox.set_setting("link.hosted", &hosted.join(","));
        let accounts: Vec<Value> = self.inbox.setting("link.hosted_accounts").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let kept: Vec<&Value> = accounts.iter().filter(|a| a["network"] != network).collect();
        self.inbox.set_setting("link.hosted_accounts", &serde_json::to_string(&kept).unwrap_or_default());
        log::info!("link: {network} now logged in here, no longer through the phone");
    }

    /// The hosted chats' copy goes (the phone was removed).
    fn link_hosted_forget(&self) {
        // The role is already gone: the setting says which networks were the phone's.
        let hosted: Vec<String> = self.inbox.setting("link.hosted").unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(String::from).collect();
        let nets: Vec<&str> = hosted.iter().map(String::as_str).collect();
        for (room, _, _) in self.inbox.rooms_of(&nets) {
            self.inbox.forget_room(&room);
        }
    }

    /// Computer: a call of the app about a hosted chat goes to the phone; reads are served
    /// from the copy (filled from the phone first when it lacks them). None: run it here.
    pub fn link_route(&self, method: &str, args: &Value) -> Option<Result<Value, String>> {
        let hosted = self.hosted();
        if hosted.is_empty() {
            return None;
        }
        // A call the phone runs: its controls go to it; answered here, its sound is here.
        if crate::link::CALL_CONTROLS.contains(&method) {
            let id = args["id"].as_str().unwrap_or("");
            if !self.link.voice.is_hosted(id) {
                return None;
            }
            if !self.link.host_online() {
                return Some(Err("Your phone is offline: this chat goes through it.".into()));
            }
            if method == "answer_call" {
                self.link.voice.mine(id);
            }
            return Some(self.link.call(method, args.clone(), Duration::from_secs(30)));
        }
        let room = args["room_id"].as_str().unwrap_or("");
        let net = if !room.is_empty() || args["event_id"].is_string() {
            self.inbox.network_of(room, args["event_id"].as_str().unwrap_or(""))
        } else {
            args["network"].as_str().map(String::from)
        };
        // A chat not copied yet (just made on the phone): get it first.
        let net = match net {
            None if !room.is_empty() && self.link.host_online() => {
                let _ = self.copy_room(room, 0, 30, "");
                self.inbox.network_of(room, "")
            }
            n => n,
        }?;
        if !hosted.contains(&net) {
            return None;
        }
        match method {
            "timeline" => {
                let (before, limit) = (args["before_ts"].as_i64().unwrap_or(0), args["limit"].as_i64().unwrap_or(30));
                if before > 0 && self.inbox.count_events(room, before) < limit && self.link.host_online() {
                    let _ = self.copy_room(room, before, limit, "");
                }
                None
            }
            "get_room" | "list_rooms" | "set_viewing" | "draft" | "set_draft" => None,
            _ if !self.link.host_online() => Some(Err("Your phone is offline: this chat goes through it.".into())),
            "start_call" | "start_video_call" => {
                let r = self.link.call(method, args.clone(), Duration::from_secs(120));
                // Placed from here: its sound plays here.
                if let Ok(id) = &r
                    && let Some(id) = id.as_str()
                {
                    self.link.voice.mine(id);
                }
                Some(r)
            }
            _ => Some(self.link.call(method, args.clone(), Duration::from_secs(120))),
        }
    }

    /// Computer: a hosted chat's picture or voice note, fetched from the phone the first time.
    pub(crate) fn link_media_path(&self, uri: &str) -> Option<R<String>> {
        if self.hosted().is_empty() || !self.link.host_online() {
            return None;
        }
        let r = self.link.call("link_media", json!({ "uri": uri }), Duration::from_secs(300)).map_err(err);
        Some(r.and_then(|v| {
            let v: Value = serde_json::from_str(v.as_str().unwrap_or("{}")).map_err(|e| err(e.to_string()))?;
            let data = base64::engine::general_purpose::STANDARD.decode(v["data"].as_str().unwrap_or("")).map_err(|e| err(e.to_string()))?;
            let (path, _) = self.inbox.save_media(uri, &data, "", v["name"].as_str().unwrap_or("")).map_err(|e| err(e.to_string()))?;
            Ok(path)
        }))
    }

    /// Computer: the phone's hosted accounts, shown with this computer's own (`networks`).
    pub(crate) fn link_hosted_logins(&self, out: &mut [Value]) {
        let hosted = self.hosted();
        if hosted.is_empty() {
            return;
        }
        let accounts: Vec<Value> = self.inbox.setting("link.hosted_accounts").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let state = if self.link.host_online() { "CONNECTED" } else { "PHONE_OFFLINE" };
        for n in out.iter_mut() {
            let id = n["id"].as_str().unwrap_or("").to_string();
            if !hosted.contains(&id) {
                continue;
            }
            let mine: Vec<Value> = accounts
                .iter()
                .filter(|a| a["network"] == id)
                .map(|a| json!({ "id": a["login_id"], "name": a["name"], "state": state, "via_phone": true }))
                .collect();
            if let Some(l) = n["logins"].as_array_mut() {
                l.extend(mine);
            } else {
                n["logins"] = Value::Array(mine);
            }
        }
    }

    fn snap_reload(&self, slot: u32) -> R<String> {
        let snap = self.snap.slot(slot).ok_or_else(|| err("no Snapchat slot"))?;
        let id = snap.reload().map_err(err)?;
        snap.connect(self.rt.handle());
        self.inbox.emit("accounts", "", "", "snapchat", None);
        Ok(id)
    }

    /// Telegram: a login of this computer's own, accepted by the phone.
    fn link_telegram(&self, login: &str) -> R<String> {
        let slot = self.login_slot("telegram")?;
        let tg = self.tg.slot(slot).ok_or_else(|| err("no Telegram slot"))?;
        let t2 = tg.clone();
        let token = self.rt.block_on(async move { t2.qr_token().await })?;
        let me = self.link.my_id();
        let args = json!({ "login_id": login, "token_b64": base64::engine::general_purpose::STANDARD.encode(&token), "device_id": me });
        self.link.call("link_accept_telegram", args, Duration::from_secs(60)).map_err(err)?;
        let t2 = tg.clone();
        match self.rt.block_on(async move { t2.qr_finish().await })? {
            crate::tg::Step::Done => self.finish_login("telegram", slot),
            crate::tg::Step::Password(hint) => {
                // Telegram asks for the account's password on every new login: once, here.
                self.inbox.emit("link", "", "", "telegram", Some(json!({ "state": "telegram_password", "slot": slot, "hint": hint })));
                Err(err("Telegram asks for your password on this computer"))
            }
            crate::tg::Step::Code => Err(err("Telegram asked for a code")),
        }
    }

    /// Discord: a login of this computer's own, approved by the phone (Discord's QR login).
    fn link_discord(&self, login: &str) -> R<String> {
        let slot = self.login_slot("discord")?;
        let dc = self.dc.slot(slot).ok_or_else(|| err("no Discord slot"))?;
        let d2 = dc.clone();
        let url = match self.rt.block_on(async move { d2.login_qr_start().await })? {
            crate::dc::Step::Qr(u) => u,
            _ => return Err(err("Discord did not give a QR login")),
        };
        let fingerprint = url.rsplit('/').next().unwrap_or("").to_string();
        self.link.call("link_accept_discord", json!({ "login_id": login, "fingerprint": fingerprint }), Duration::from_secs(60)).map_err(err)?;
        let d2 = dc.clone();
        match self.rt.block_on(async move { d2.login_qr_next().await })? {
            crate::dc::Step::Done => self.finish_login("discord", slot),
            _ => Err(err("Discord did not finish the login")),
        }
    }

    /// The phone dropped this computer: the accounts that came from it go. Shared logins are
    /// only forgotten here (logging them out would log the phone out too); the computer's own
    /// logins (Telegram, Discord, Messenger's encrypted device) are ended.
    pub(crate) fn link_unpaired_pc(&self) {
        let copied: Vec<(String, String, String)> = self.inbox.setting("link.copied").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        for (net, login, _mode) in copied {
            if let Err(e) = self.logout(net.clone(), login) {
                log::warn!("link: {net} not removed: {e}");
            }
        }
        self.inbox.set_setting("link.copied", "");
        self.link_hosted_forget();
        self.inbox.set_setting("link.hosted", "");
        log::info!("link: unpaired, accounts from the phone removed");
    }

    /// The phone drops a computer: ends the Telegram logins it let in.
    fn link_revoke_on_phone(&self, device_id: &str) {
        let k = format!("link.tg_auth.{device_id}");
        let list: Vec<(String, i64)> = self.inbox.setting(&k).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        for (login, hash) in list {
            let tg = self.tg.of(&login);
            if let Err(e) = self.rt.block_on(async move { tg.end_authorization(hash).await }) {
                log::warn!("link: the computer's Telegram login not ended: {e}");
            }
        }
        self.inbox.set_setting(&k, "");
    }
}

impl Engine {
    /// The hosted chats the computer may copy: never the private space's.
    pub(crate) fn link_rooms_shared(&self) -> Vec<(String, String, i64)> {
        let mut rooms = self.inbox.rooms_of(&crate::link::hosted_networks(&self.inbox));
        rooms.retain(|(r, _, _)| self.inbox.shared_room(r));
        rooms
    }
}
