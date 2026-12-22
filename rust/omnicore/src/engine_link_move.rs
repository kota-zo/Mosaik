//! Accounts going from one paired device to the other: the phone's to its computer (all of
//! them, by themselves), and the computer's own to the phone (one by one, when the user says so
//! on the phone).
//!
//! The computer keeps where each of the phone's accounts is (`link.accounts`), so a transfer cut
//! short (the phone left, either app closed) goes on where it stopped at the next connection.
//! What a network refused is never tried again by itself: that is the user's to do.

use std::sync::{Mutex, TryLockError};
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::accounts::{Account, Slots, slot_key};
use crate::engine::{Engine, EngineError};
use crate::engine_link::err;
use crate::link::cut_short;

type R<T> = Result<T, EngineError>;

/// Snapchat's login files (cookies, and the Fidelius key that decrypts its messages).
const SNAP_FILES: &[&str] = &["snapchat-session.json", "snapchat-fidelius.json"];
/// How many times what was cut short is done again by itself.
const MAX_TRIES: u32 = 4;

// What the user reads (translated by the apps).
const ENDED: &str = "Logged out on this device: try again to take the login once more.";
const OLD_PHONE: &str = "Update Mosaik on your phone to use this network here.";
const TG_PASSWORD: &str = "Telegram asks for your password on this computer";
const ALREADY: &str = "This account is already connected.";

/// How a network's account reaches the paired device.
pub(crate) fn mode_of(network: &str, snap_clone: bool) -> &'static str {
    match network {
        // The same login on both: its session is copied (and again when the phone has a new one).
        "instagram" | "messenger" | "tiktok" | "linkedin" | "slack" => "clone",
        "snapchat" if snap_clone => "clone",
        // A login of the computer's own, which the phone approves (official QR logins).
        "telegram" | "discord" => "new",
        // Can't be shared or copied: the computer goes through the phone (`hosted_networks`).
        _ => "hosted",
    }
}

/// What a copied login is made of, among its account's settings (accounts.rs `slot_key`).
struct Kept {
    prefix: &'static str,
    /// The account's ID on the network.
    id: &'static str,
    /// The session itself: without it there is nothing to copy.
    session: &'static str,
    /// The rest: the device and browser the network already knows, so the copy looks like the
    /// same device, and the account's name and picture.
    with: &'static [&'static str],
}

/// `native`: an Instagram account logged in as its Android app, not on its website.
fn kept(network: &str, native: bool) -> Option<Kept> {
    Some(match network {
        "instagram" if native => Kept {
            prefix: "ig",
            id: "user_id",
            session: "native.token",
            with: &["mode", "native.device", "native.mid", "native.rur", "native.www_claim", "native.fbid", "fbid_v2", "browser", "username", "mypic"],
        },
        "instagram" => Kept { prefix: "ig", id: "user_id", session: "cookies", with: &["device", "browser", "username", "mypic"] },
        "tiktok" => Kept { prefix: "tt", id: "user_id", session: "cookies", with: &["device", "browser", "username", "mypic"] },
        "messenger" => Kept { prefix: "msgr", id: "fbid", session: "cookies", with: &["browser", "region", "name", "mypic"] },
        // Not its page instance nor its sync state: each device has its own.
        "linkedin" => Kept { prefix: "li", id: "me", session: "cookies", with: &["track", "browser", "name", "pic"] },
        "slack" => Kept { prefix: crate::slack::NET, id: "me", session: "cookies", with: &["teams", "browser", "name"] },
        _ => return None,
    })
}

/// Whether the key of this file is one Snapchat has among the account's devices.
fn snap_key_registered(file: &[u8]) -> bool {
    serde_json::from_slice::<Value>(file).is_ok_and(|v| v["registered_at_ms"].as_i64().unwrap_or(0) > 0)
}

/// One of SNAP_FILES as an account's slot keeps it ("snapchat-session-2.json" for slot 2).
fn snap_file(name: &str, slot: u32) -> String {
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, ""));
    crate::accounts::slot_file(stem, ext, slot)
}

/// A session, told apart from the next one without keeping it (`link.mark.…`).
fn mark_of(session: &str) -> String {
    // A cookie header: what identifies the login, not what changes with each visit.
    let id = ["sessionid", "xs", "li_at"].iter().find_map(|name| session.split(';').find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('=')));
    Sha256::digest(id.unwrap_or(session).as_bytes())[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// Who asks for the phone's accounts.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Ask {
    /// The pairing was just made.
    Paired,
    /// The user: what failed or was turned down is tried again.
    User,
    /// A connection, or the phone's accounts changed: what is new, and what was cut short.
    Auto,
}

/// Why an account didn't come.
#[derive(Debug)]
enum Fail {
    /// Nothing was refused (no connection to the phone, or to the network): again later.
    Later(String),
    /// Telegram waits for the account's password.
    Password,
    No(String),
}

impl From<EngineError> for Fail {
    fn from(e: EngineError) -> Self {
        let e = e.to_string();
        if cut_short(&e) { Fail::Later(e) } else { Fail::No(e) }
    }
}

impl From<Fail> for EngineError {
    fn from(f: Fail) -> Self {
        match f {
            Fail::Later(e) | Fail::No(e) => err(e),
            Fail::Password => err(TG_PASSWORD),
        }
    }
}

/// One of the phone's accounts, as this computer has it (`Engine::link_transfer_state`).
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
struct Moved {
    network: String,
    login_id: String,
    #[serde(default)]
    name: String,
    mode: String,
    status: String,
    #[serde(default)]
    detail: String,
    #[serde(default)]
    tries: u32,
}

/// Reading then writing `link.accounts` or `link.copied`, one at a time.
static LISTS: Mutex<()> = Mutex::new(());

/// The pause between two logins from the same address: 8 to 20 s (one after the other they look
/// automated).
fn link_pause() -> Duration {
    crate::client_id::jitter(Duration::from_secs(14), 0.43)
}

fn out(state: &str) -> bool {
    let s = state.to_uppercase();
    s.contains("LOGGED_OUT") || s.contains("BAD_CREDENTIALS")
}

impl Engine {
    // ---- What goes out ----

    /// Whether the paired device may have this account's login: any but a private one of the
    /// phone's; on the computer, only one it offered the phone.
    pub(crate) fn link_may_share(&self, network: &str, login: &str) -> R<()> {
        if self.link.role().as_deref() == Some("pc") {
            return if self.link_offered(network, login) { Ok(()) } else { Err(err("no such account")) };
        }
        self.link_phone_only()?;
        if login.is_empty() || self.hidden_account(network, login) { Err(err("no such account")) } else { Ok(()) }
    }

    /// A login as it is copied: `{network, login_id, settings, files}`.
    pub(crate) fn link_session_of(&self, network: &str, login: &str) -> R<String> {
        let mut settings = Map::new();
        let mut files = Map::new();
        // Snapchat goes through the phone unless the computer asks for the phone's own login
        // ("Log in here", `link_snap_here`): a login of the computer's own would hold another
        // key, and the two would take the chats' key from each other.
        if network == "snapchat" {
            // Sent under the first account's names, read from this account's own files.
            let slot = self.snap.of(login).slot();
            for f in SNAP_FILES {
                let b = crate::at_rest::read_file(&self.dir.join(snap_file(f, slot))).map_err(|e| err(format!("{f}: {e}")))?;
                // A key Snapchat doesn't have yet, or no longer: the computer would register it.
                if f.contains("fidelius") && (!snap_key_registered(&b) || self.snap.of(login).key_elsewhere()) {
                    return Err(err("Snapchat on the phone can't read its chats yet: open them there first."));
                }
                files.insert(f.to_string(), Value::String(base64::engine::general_purpose::STANDARD.encode(b)));
            }
        } else {
            let gone = || err(format!("{network} is not logged in"));
            let slot = self.link_slot_of(network, login).ok_or_else(gone)?;
            let native = network == "instagram" && self.ig.slot(slot).is_some_and(|a| a.native_mode());
            let k = kept(network, native).ok_or_else(|| err(format!("{network} is not copied to the computer")))?;
            let read = |name: &str| self.inbox.setting(&slot_key(k.prefix, slot, name)).filter(|v| !v.is_empty());
            settings.insert(k.session.into(), Value::String(read(k.session).ok_or_else(gone)?));
            for name in k.with {
                if let Some(v) = read(name) {
                    settings.insert(name.to_string(), Value::String(v));
                }
            }
        }
        Ok(json!({ "network": network, "login_id": login, "settings": settings, "files": files }).to_string())
    }

    /// The slot that holds this account, logged in or not any more.
    fn link_slot_of(&self, network: &str, login: &str) -> Option<u32> {
        fn of<T: Account>(s: &Slots<T>, login: &str) -> Option<u32> {
            let all = s.all();
            let mine = |a: &&T| a.login_id().as_deref() == Some(login);
            all.iter().filter(mine).find(|a| a.is_paired()).or_else(|| all.iter().find(mine)).map(|a| a.slot())
        }
        match network {
            "instagram" => of(&self.ig, login),
            "tiktok" => of(&self.tt, login),
            "messenger" => of(&self.msgr, login),
            "linkedin" => of(&self.li, login),
            "slack" => of(&self.sk, login),
            "snapchat" => of(&self.snap, login),
            _ => None,
        }
    }

    // ---- What comes in ----

    /// Asks the paired phone, or (`from`) a computer of this phone's.
    fn link_ask(&self, from: Option<&str>, method: &str, args: Value) -> R<Value> {
        let t = Duration::from_secs(60);
        match from {
            Some(d) => self.link.call_to(d, method, args, t),
            None => self.link.call(method, args, t),
        }
        .map_err(err)
    }

    /// A shared login: the other device's session and device identity, then connect as usual.
    pub(crate) fn link_clone(&self, network: &str, login: &str, from: Option<&str>) -> R<String> {
        Ok(self.link_copy(network, login, from, None)?)
    }

    /// `link_clone`; `unless`: the mark of a session its network already ended here, not to be
    /// tried again.
    fn link_copy(&self, network: &str, login: &str, from: Option<&str>, unless: Option<&str>) -> Result<String, Fail> {
        let blob = self.link_ask(from, "link_export_session", json!({ "network": network, "login_id": login }))?;
        let blob: Value = serde_json::from_str(blob.as_str().unwrap_or("{}")).map_err(|e| Fail::No(e.to_string()))?;
        if network == "snapchat" {
            return Ok(self.link_take_snapchat(login, &blob)?);
        }
        let get = |k: &str| blob["settings"][k].as_str().unwrap_or("").to_string();
        let native = network == "instagram" && !get("native.token").is_empty();
        let Some(k) = kept(network, native) else { return Err(Fail::No(format!("{network} can't be copied"))) };
        let session = get(k.session);
        if session.is_empty() {
            return Err(Fail::No(format!("{network} is not logged in")));
        }
        let mark = mark_of(&session);
        if unless == Some(mark.as_str()) {
            return Err(Fail::No(ENDED.into()));
        }
        // Taken again into the slot it had here (its chats and what it synced), else a new one.
        let had = self.link_slot_of(network, login);
        if had.is_some_and(|n| self.link_slot_paired(network, n)) {
            return Err(Fail::No(ALREADY.into()));
        }
        let fresh = self.login_slot(network)?;
        let slot = had.unwrap_or(fresh);
        if fresh != slot {
            self.link_drop_slot(network, fresh);
        }
        self.link_forget_session(network, slot, had.is_none());
        let put = |name: &str, v: &str| self.inbox.set_setting(&slot_key(k.prefix, slot, name), v);
        for name in k.with {
            let v = get(name);
            if !v.is_empty() {
                put(name, &v);
            }
        }
        put(k.id, login);
        if native {
            // Its realtime connection is another one than the phone's: under the same name, each
            // would close the other's.
            put("native.rt_phone", &crate::instagram::uuid4());
        }
        put(k.session, &session);
        self.inbox.set_setting(&format!("link.mark.{network}.{login}"), &mark);
        // Made again from what was just written: its connections are the copied browser's.
        self.link_remake(network, slot);
        if let Err(e) = self.link_connect(network, slot) {
            let still = self.link_slot_paired(network, slot);
            // Instagram connects again by itself; the login wasn't refused.
            if !(still && network == "instagram") {
                self.link_forget_session(network, slot, had.is_none());
                self.link_remake(network, slot);
                if had.is_none() {
                    self.link_drop_slot(network, slot);
                }
                self.inbox.emit("accounts", "", "", network, None);
                return Err(if still { Fail::Later(e.to_string()) } else { Fail::No(e.to_string()) });
            }
            log::info!("link: {network} copied, connecting later: {e}");
        }
        Ok(self.finish_login(network, slot).map(|id| if id.is_empty() { login.to_string() } else { id })?)
    }

    fn link_connect(&self, network: &str, slot: u32) -> R<()> {
        #[cfg(test)]
        if self.link.dry.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(());
        }
        let none = || err("no account slot");
        match network {
            "instagram" => {
                let a = self.ig.slot(slot).ok_or_else(none)?;
                self.rt.block_on(async move { a.connect(None).await })
            }
            "tiktok" => {
                let a = self.tt.slot(slot).ok_or_else(none)?;
                self.rt.block_on(async move { a.connect(None).await })
            }
            // (The encrypted chats get a device of this computer's own, registered on connect.)
            "messenger" => {
                let a = self.msgr.slot(slot).ok_or_else(none)?;
                self.rt.block_on(async move { a.connect(None).await })
            }
            "linkedin" => {
                let a = self.li.slot(slot).ok_or_else(none)?;
                self.rt.block_on(async move { a.connect(None, None).await })
            }
            "slack" => {
                let a = self.sk.slot(slot).ok_or_else(none)?;
                self.rt.block_on(async move { a.connect_copied().await })
            }
            _ => Err(none()),
        }
    }

    fn link_slot_paired(&self, network: &str, n: u32) -> bool {
        fn is<T: Account>(s: &Slots<T>, n: u32) -> bool {
            s.slot(n).is_some_and(|a| a.is_paired())
        }
        match network {
            "instagram" => is(&self.ig, n),
            "tiktok" => is(&self.tt, n),
            "messenger" => is(&self.msgr, n),
            "linkedin" => is(&self.li, n),
            "slack" => is(&self.sk, n),
            _ => false,
        }
    }

    /// The slot's account made again from its settings; the one before stops first.
    fn link_remake(&self, network: &str, n: u32) {
        match network {
            "instagram" => {
                self.ig.slot(n).inspect(|a| a.disconnect());
                self.ig.remake(n);
            }
            "tiktok" => {
                self.tt.slot(n).inspect(|a| a.disconnect());
                self.tt.remake(n);
            }
            "messenger" => {
                self.msgr.slot(n).inspect(|a| a.disconnect());
                self.msgr.remake(n);
            }
            "linkedin" => {
                self.li.slot(n).inspect(|a| a.disconnect());
                self.li.remake(n);
            }
            "slack" => {
                self.sk.slot(n).inspect(|a| a.disconnect());
                self.sk.remake(n);
            }
            _ => {}
        }
    }

    /// Clears a slot's session before another is written, or when the one written didn't work
    /// (nothing is sent to the network). `whose`: whose it was goes too.
    fn link_forget_session(&self, network: &str, slot: u32, whose: bool) {
        let db = self.inbox.db();
        for k in [kept(network, false), kept(network, true)].into_iter().flatten() {
            for name in k.with.iter().chain([&k.session]).chain(whose.then_some(&k.id)) {
                let _ = db.execute("DELETE FROM setting WHERE key=?", [slot_key(k.prefix, slot, name)]);
            }
        }
    }

    /// Forgets a slot nobody's account is in.
    fn link_drop_slot(&self, network: &str, n: u32) {
        fn drop_of<T: Account>(s: &Slots<T>, n: u32) {
            if s.slot(n).is_some_and(|a| a.login_id().is_none()) {
                s.drop_unpaired(n);
            }
        }
        match network {
            "instagram" => drop_of(&self.ig, n),
            "tiktok" => drop_of(&self.tt, n),
            "messenger" => drop_of(&self.msgr, n),
            "linkedin" => drop_of(&self.li, n),
            "slack" => drop_of(&self.sk, n),
            _ => {}
        }
    }

    fn link_take_snapchat(&self, login: &str, blob: &Value) -> R<String> {
        // Taken again into the slot it had here, else into a new one.
        let slot = match self.link_slot_of("snapchat", login) {
            Some(n) => n,
            None => self.login_slot("snapchat")?,
        };
        for f in SNAP_FILES {
            let b64 = blob["files"][*f].as_str().ok_or_else(|| err(format!("{f} missing")))?;
            let b = base64::engine::general_purpose::STANDARD.decode(b64).map_err(|e| err(e.to_string()))?;
            crate::at_rest::write_file(&self.dir.join(snap_file(f, slot)), &b).map_err(|e| err(e.to_string()))?;
        }
        let snap = self.snap.slot(slot).ok_or_else(|| err("no Snapchat slot"))?;
        let id = snap.reload().map_err(err)?;
        snap.connect(self.rt.handle());
        self.inbox.emit("accounts", "", "", "snapchat", None);
        Ok(id)
    }

    /// Telegram: a login of this device's own, accepted by the other.
    fn link_telegram(&self, login: &str, from: Option<&str>) -> Result<String, Fail> {
        let slot = self.login_slot("telegram")?;
        let tg = self.tg.slot(slot).ok_or_else(|| err("no Telegram slot"))?;
        let t2 = tg.clone();
        let token = self.rt.block_on(async move { t2.qr_token().await })?;
        let args = json!({ "login_id": login, "token_b64": base64::engine::general_purpose::STANDARD.encode(&token), "device_id": self.link.my_id() });
        self.link_ask(from, "link_accept_telegram", args)?;
        let t2 = tg.clone();
        match self.rt.block_on(async move { t2.qr_finish().await })? {
            crate::tg::Step::Done => Ok(self.finish_login("telegram", slot)?),
            crate::tg::Step::Password(hint) => {
                // Telegram asks for the account's password on every new login: once, here.
                self.inbox.set_setting("link.tg_password", &json!({ "login_id": login, "slot": slot }).to_string());
                self.inbox.emit("link", "", "", "telegram", Some(json!({ "state": "telegram_password", "slot": slot, "hint": hint, "login_id": login })));
                Err(Fail::Password)
            }
            crate::tg::Step::Code => Err(Fail::No("Telegram asked for a code".into())),
        }
    }

    /// Discord: a login of this device's own, approved by the other (Discord's QR login).
    fn link_discord(&self, login: &str, from: Option<&str>) -> Result<String, Fail> {
        let slot = self.login_slot("discord")?;
        let dc = self.dc.slot(slot).ok_or_else(|| err("no Discord slot"))?;
        let d2 = dc.clone();
        let crate::dc::Step::Qr(url) = self.rt.block_on(async move { d2.login_qr_start().await })? else {
            return Err(Fail::No("Discord did not give a QR login".into()));
        };
        let fingerprint = url.rsplit('/').next().unwrap_or("").to_string();
        self.link_ask(from, "link_accept_discord", json!({ "login_id": login, "fingerprint": fingerprint }))?;
        let d2 = dc.clone();
        match self.rt.block_on(async move { d2.login_qr_next().await })? {
            crate::dc::Step::Done => Ok(self.finish_login("discord", slot)?),
            _ => Err(Fail::No("Discord did not finish the login".into())),
        }
    }

    fn link_get(&self, network: &str, login: &str, mode: &str, from: Option<&str>) -> Result<String, Fail> {
        match mode {
            "clone" => self.link_copy(network, login, from, None),
            "new" if network == "telegram" => self.link_telegram(login, from),
            "new" if network == "discord" => self.link_discord(login, from),
            _ => Err(Fail::No(format!("{network} can't be copied"))),
        }
    }

    // ---- The computer: where each of the phone's accounts is ----

    fn moved(&self) -> Vec<Moved> {
        self.inbox.setting("link.accounts").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    /// Whether some of the phone's accounts were left on the way.
    pub(crate) fn link_unfinished(&self) -> bool {
        self.moved().iter().any(|m| m.status == "pending" || m.status == "working")
    }

    fn save_moved(&self, l: &[Moved]) {
        self.inbox.set_setting("link.accounts", &serde_json::to_string(l).unwrap_or_default());
    }

    fn set_moved(&self, network: &str, login: &str, f: impl FnOnce(&mut Moved)) {
        let _one = LISTS.lock().unwrap_or_else(|e| e.into_inner());
        let mut l = self.moved();
        if let Some(m) = l.iter_mut().find(|m| m.network == network && m.login_id == login) {
            f(m);
            self.save_moved(&l);
        }
    }

    /// The accounts this computer is logged in to itself: (network, ID).
    fn link_own(&self) -> Vec<(String, String)> {
        let nets: Value = self.networks().ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let mut own = vec![];
        for n in nets.as_array().into_iter().flatten() {
            for l in n["logins"].as_array().into_iter().flatten() {
                if l["via_phone"] != true && !out(l["state"].as_str().unwrap_or("")) {
                    own.push((n["id"].as_str().unwrap_or("").to_string(), l["id"].as_str().unwrap_or("").to_string()));
                }
            }
        }
        own
    }

    fn link_copied(&self) -> Vec<(String, String, String)> {
        self.inbox.setting("link.copied").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub(crate) fn link_state_now(&self) -> String {
        if self.link.role().as_deref() != Some("pc") {
            return "[]".into();
        }
        let (own, copied, hosted) = (self.link_own(), self.link_copied(), self.hosted());
        let moving = matches!(self.link.moving.try_lock(), Err(TryLockError::WouldBlock));
        let mut l = self.moved();
        for m in &mut l {
            let here = own.iter().any(|(n, id)| *n == m.network && *id == m.login_id);
            if m.mode == "hosted" && m.status == "done" && (here || !hosted.contains(&m.network)) || m.mode != "hosted" && here {
                // Logged in here meanwhile, or copied: as it came.
                let how = copied.iter().find(|(n, id, _)| *n == m.network && *id == m.login_id).map(|c| c.2.clone());
                (m.mode, m.status, m.detail) = (how.unwrap_or_else(|| "here".into()), "done".into(), String::new());
            } else if m.mode != "hosted" && m.status == "done" {
                (m.status, m.detail) = ("error".into(), ENDED.into());
            } else if m.status == "working" && !moving {
                m.status = "pending".into();
            } else if m.status == "password" && self.link_tg_waits().is_none() {
                m.status = "error".into();
            }
        }
        let mut l = serde_json::to_value(&l).unwrap_or_else(|_| json!([]));
        if let Some(slot) = self.link_tg_waits() {
            for m in l.as_array_mut().into_iter().flatten().filter(|m| m["status"] == "password") {
                m["slot"] = json!(slot);
            }
        }
        l.to_string()
    }

    /// The slot of the Telegram login that waits for its password. The app closed meanwhile:
    /// none, that login starts over when the user tries again.
    fn link_tg_waits(&self) -> Option<u32> {
        let v: Value = serde_json::from_str(&self.inbox.setting("link.tg_password")?).ok()?;
        let slot = v["slot"].as_u64()? as u32;
        self.tg.slot(slot).filter(|t| t.asks_password()).map(|_| slot)
    }

    /// The user tries one account again.
    pub(crate) fn link_retry_one(&self, network: &str, login: &str) {
        self.inbox.set_setting(&format!("link.mark.{network}.{login}"), "");
        self.set_moved(network, login, |m| (m.status, m.detail, m.tries) = ("pending".into(), String::new(), 0));
    }

    /// Telegram's password was right: that account is here, and the others waiting for it follow.
    pub(crate) fn link_password_done(&self, id: &str) {
        self.inbox.set_setting("link.tg_password", "");
        if self.link.role().as_deref() != Some("pc") {
            return;
        }
        self.link_remember("telegram", id, "new");
        self.set_moved("telegram", id, |m| (m.status, m.detail) = ("done".into(), String::new()));
        self.link_progress("telegram", id, "done", "new");
        self.link_move_soon(Ask::Auto);
    }

    pub(crate) fn link_move_soon(&self, ask: Ask) {
        if let Some(e) = self.link.engine() {
            self.link.run_blocking(move || {
                if let Err(e) = e.link_move(ask) {
                    log::info!("link: the accounts are not all here: {e}");
                    // Goes on when the phone is there again, or after a while.
                }
            });
        }
    }

    /// The computer was just paired with the phone: its accounts come over.
    pub(crate) fn link_paired_pc(&self, phone: &str) {
        log::info!("link: paired with {phone}, getting its accounts");
        if let Err(e) = self.link_move(Ask::Paired) {
            log::warn!("link: the phone's accounts are not all here: {e}");
            self.link.catch_up();
        }
    }

    /// Computer: gets the phone's accounts, each the way its network allows. Err when something
    /// is left that can go on later.
    pub(crate) fn link_move(&self, ask: Ask) -> R<()> {
        let _one = match self.link.moving.try_lock() {
            Ok(g) => g,
            // The one under way looks at the phone's list again before it ends.
            Err(TryLockError::WouldBlock) if ask == Ask::Auto => {
                self.link.look_again.store(true, std::sync::atomic::Ordering::SeqCst);
                return Ok(());
            }
            Err(_) => self.link.moving.lock().unwrap_or_else(|e| e.into_inner()),
        };
        let mut r = self.link_move_once(ask);
        while r.is_ok() && self.link.look_again.swap(false, std::sync::atomic::Ordering::SeqCst) {
            r = self.link_move_once(Ask::Auto);
        }
        r
    }

    fn link_move_once(&self, ask: Ask) -> R<()> {
        if self.link.role().as_deref() != Some("pc") {
            return Ok(());
        }
        let list = self.link_ask(None, "link_accounts", json!({})).inspect_err(|e| {
            if ask != Ask::Auto {
                self.link_progress("", "", "error", &e.to_string());
            }
        })?;
        // A list that doesn't read is not an empty one.
        let list: Vec<Value> = list.as_str().and_then(|l| serde_json::from_str(l).ok()).ok_or_else(|| err("the phone's accounts did not read"))?;
        let (own, copied) = (self.link_own(), self.link_copied());
        let served = crate::link::hosted_networks(&self.inbox);
        let first = self.moved().is_empty();
        let now: Vec<Moved> = {
            let _one = LISTS.lock().unwrap_or_else(|e| e.into_inner());
            let was = self.moved();
            let now: Vec<Moved> = list
                .iter()
                .map(|a| {
                    let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
                    let (network, login_id) = (s("network"), s("login_id"));
                    let old = was.iter().find(|m| m.network == network && m.login_id == login_id);
                    let mut m = Moved { network, login_id, name: s("name"), mode: s("mode"), ..old.cloned().unwrap_or_default() };
                    let set = |m: &mut Moved, status: &str, detail: &str| (m.status, m.detail, m.tries) = (status.into(), detail.into(), 0);
                    let mine = own.iter().any(|(n, id)| *n == m.network && *id == m.login_id);
                    if m.mode == "hosted" {
                        if mine {
                            // Logged in here: not through the phone too, which would show it twice.
                            m.mode = "here".into();
                            set(&mut m, "done", "");
                        } else if served.contains(&m.network.as_str()) || m.network == "snapchat" {
                            set(&mut m, "done", "");
                        } else {
                            set(&mut m, "error", OLD_PHONE);
                        }
                    } else if ask == Ask::Auto && m.status == "declined" {
                        // Logged out here on purpose, maybe since `own` was read: only the user
                        // brings it back. (Logged in here again: `link_state_now` says so.)
                    } else if mine {
                        m.mode = copied.iter().find(|(n, id, _)| *n == m.network && *id == m.login_id).map_or("here".into(), |c| c.2.clone());
                        set(&mut m, "done", "");
                    } else if ask != Ask::Auto || old.is_none() {
                        set(&mut m, "pending", "");
                    } else if m.status == "working" || old.is_some_and(|o| o.mode == "hosted") {
                        // Cut short by the app closing; or a phone that can share it by now.
                        m.status = "pending".into();
                    } else if m.status == "password" && self.link_tg_waits().is_none() {
                        m.status = "error".into();
                    } else if m.status == "done" && m.mode != "clone" {
                        // Ended from the network's own list of devices, maybe: not done again
                        // unasked. (A copied login: `link_heal`.)
                        set(&mut m, "error", ENDED);
                    }
                    m
                })
                .collect();
            if now != was {
                self.save_moved(&now);
            }
            now
        };

        // The chats that go through the phone need no login: they come first.
        let hosted: Vec<&Moved> = now.iter().filter(|m| m.mode == "hosted" && m.status == "done").collect();
        let changed = self.link_set_hosted(&hosted);
        if changed || ask != Ask::Auto {
            self.link.catch_up_now();
        }
        if ask != Ask::Auto {
            for m in now.iter().filter(|m| m.status != "pending") {
                self.link_progress(&m.network, &m.login_id, &m.status, if m.status == "error" { &m.detail } else if m.mode == "here" { "already" } else { &m.mode });
            }
        }
        self.link_offer(&now);

        let todo: Vec<&Moved> = now.iter().filter(|m| m.status == "pending").collect();
        // Several accounts of a network are the phone's plan's, which this computer shares.
        let limit = self.account_limit();
        if limit > 0 && todo.iter().any(|t| own.iter().filter(|(n, _)| *n == t.network).count() + todo.iter().filter(|x| x.network == t.network).count() > limit) {
            self.link_premium_take(true);
        }
        let r = self.link_move_all(&todo);
        if changed || first || !todo.is_empty() || ask != Ask::Auto {
            self.inbox.emit("accounts", "", "", "", None);
            self.inbox.emit("link", "", "", "", Some(json!({ "state": "transfer_done", "count": list.len() })));
        }
        r
    }

    fn link_move_all(&self, todo: &[&Moved]) -> R<()> {
        let (mut logged_in, mut left) = (false, None);
        for m in todo {
            let (net, login) = (m.network.as_str(), m.login_id.as_str());
            // Telegram's next account waits for the password of the one before (they would share
            // its login).
            if net == "telegram" && self.link_tg_waits().is_some() {
                continue;
            }
            if std::mem::replace(&mut logged_in, true) {
                self.link_wait();
            }
            if !self.link.host_online() {
                return Err(err("the phone is offline"));
            }
            self.set_moved(net, login, |x| x.status = "working".into());
            self.link_progress(net, login, "working", &m.mode);
            let (status, detail) = match self.link_get(net, login, &m.mode, None) {
                Ok(id) => {
                    self.link_remember(net, &id, &m.mode);
                    ("done", String::new())
                }
                Err(Fail::Password) => ("password", TG_PASSWORD.to_string()),
                Err(Fail::Later(e)) if m.tries + 1 < MAX_TRIES => {
                    log::info!("link: {net} not here yet: {e}");
                    left = Some(e);
                    ("pending", String::new())
                }
                Err(Fail::Later(e) | Fail::No(e)) => {
                    log::warn!("link: {net} not transferred: {e}");
                    ("error", e)
                }
            };
            self.set_moved(net, login, |x| {
                (x.status, x.detail) = (status.into(), detail.clone());
                x.tries = if status == "pending" { x.tries + 1 } else { 0 };
            });
            self.link_progress(net, login, status, if status == "done" { &m.mode } else { &detail });
            self.inbox.emit("accounts", "", "", net, None);
        }
        left.map_or(Ok(()), |e| Err(err(e)))
    }

    /// The pause before the next login, cut when the phone leaves.
    fn link_wait(&self) {
        #[cfg(test)]
        if self.link.dry.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        let end = std::time::Instant::now() + link_pause();
        while std::time::Instant::now() < end && self.link.host_online() {
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    /// The networks that go through the phone from now on; whether that changed. The copy of a
    /// network's chats goes with it, unless this computer has a login of its own there.
    fn link_set_hosted(&self, l: &[&Moved]) -> bool {
        let mut nets: Vec<&str> = l.iter().map(|m| m.network.as_str()).collect();
        nets.sort();
        nets.dedup();
        let was = self.inbox.setting("link.hosted").unwrap_or_default();
        let accounts: Vec<Value> = l.iter().map(|m| json!({ "network": m.network, "login_id": m.login_id, "name": m.name, "mode": "hosted" })).collect();
        let accounts = serde_json::to_string(&accounts).unwrap_or_default();
        let same = was == nets.join(",") && self.inbox.setting("link.hosted_accounts").unwrap_or_default() == accounts;
        if same {
            return false;
        }
        self.inbox.set_setting("link.hosted", &nets.join(","));
        self.inbox.set_setting("link.hosted_accounts", &accounts);
        self.link.ours.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let was: Vec<&str> = was.split(',').filter(|n| !n.is_empty()).collect();
        for (room, network, _) in self.inbox.rooms_of(&was) {
            // (Filed under no account: the network's, whichever it is.)
            let login = self.inbox.portal(&room).map(|p| p.1).unwrap_or_default();
            if self.link_runs(&network, &login) || l.iter().any(|m| m.network == network && (login.is_empty() || m.login_id == login)) {
                continue;
            }
            self.inbox.forget_room(&room);
            self.inbox.emit("room", &room, "", "", None);
        }
        true
    }

    pub(crate) fn link_remember(&self, network: &str, login: &str, mode: &str) {
        let _one = LISTS.lock().unwrap_or_else(|e| e.into_inner());
        let mut l = self.link_copied();
        l.retain(|(n, id, _)| !(n == network && id == login));
        l.push((network.into(), login.into(), mode.into()));
        self.inbox.set_setting("link.copied", &serde_json::to_string(&l).unwrap_or_default());
    }

    /// An account the user logs out of on this device: no longer taken again. Whether its
    /// session is a copy, which the other device goes on using: it is only forgotten here.
    pub(crate) fn link_forget_copied(&self, network: &str, login: &str) -> bool {
        let login = if login.is_empty() { self.default_login_of(network).unwrap_or_default() } else { login.to_string() };
        if self.link.role().as_deref() == Some("pc") {
            self.set_moved(network, &login, |m| {
                if m.mode != "hosted" {
                    (m.status, m.detail) = ("declined".into(), String::new());
                }
            });
        }
        let _one = LISTS.lock().unwrap_or_else(|e| e.into_inner());
        let mut l = self.link_copied();
        let shared = l.iter().any(|(n, id, mode)| n == network && *id == login && mode == "clone");
        let n = l.len();
        l.retain(|(net, id, _)| !(net == network && *id == login));
        if l.len() != n {
            self.inbox.set_setting("link.copied", &serde_json::to_string(&l).unwrap_or_default());
        }
        shared
    }

    /// Computer: a shared login that its network ended here is taken again from the phone, once
    /// the phone has another one. At most once an hour per account, and only while the phone's
    /// own login works: a checkpoint is the user's to clear, never something to retry.
    pub(crate) fn link_heal(&self) {
        if self.link.role().as_deref() != Some("pc") || !self.link.host_online() {
            return;
        }
        let own = self.link_own();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let stale: Vec<(String, String)> = self
            .link_copied()
            .into_iter()
            .filter(|(net, id, mode)| mode == "clone" && !own.iter().any(|(n, i)| n == net && i == id))
            .filter(|(net, id, _)| {
                let last: u64 = self.inbox.setting(&format!("link.heal.{net}.{id}")).and_then(|s| s.parse().ok()).unwrap_or(0);
                now.saturating_sub(last) >= 3600
            })
            .map(|(net, id, _)| (net, id))
            .collect();
        if stale.is_empty() {
            return;
        }
        // A transfer under way sees to it.
        let Ok(_one) = self.link.moving.try_lock() else { return };
        let Ok(list) = self.link_ask(None, "link_accounts", json!({})) else { return };
        let list: Vec<Value> = serde_json::from_str(list.as_str().unwrap_or("[]")).unwrap_or_default();
        let mut logged_in = false;
        for (net, id) in stale {
            self.inbox.set_setting(&format!("link.heal.{net}.{id}"), &now.to_string());
            if !list.iter().any(|a| a["network"] == net.as_str() && a["login_id"] == id.as_str() && a["state"] == "CONNECTED") {
                log::info!("link: {net} logged out here and not connected on the phone: left as it is");
                continue;
            }
            if std::mem::replace(&mut logged_in, true) {
                self.link_wait();
            }
            let mark = self.inbox.setting(&format!("link.mark.{net}.{id}")).filter(|m| !m.is_empty());
            let (status, detail) = match self.link_copy(&net, &id, None, mark.as_deref()) {
                Ok(new_id) => {
                    log::info!("link: {net} logged out here, the phone's new login taken");
                    self.link_remember(&net, &new_id, "clone");
                    ("done", String::new())
                }
                Err(Fail::Later(e)) => {
                    log::info!("link: {net} not taken again yet: {e}");
                    continue;
                }
                Err(e) => ("error", EngineError::from(e).to_string()),
            };
            self.set_moved(&net, &id, |m| (m.status, m.detail) = (status.into(), detail.clone()));
            self.link_progress(&net, &id, status, if status == "done" { "clone" } else { &detail });
            self.inbox.emit("accounts", "", "", &net, None);
        }
    }

    // ---- The other way: a computer's own account, to the phone ----

    /// This device's accounts moved: the phone tells its computers, the computer offers the
    /// phone what it has of its own.
    pub(crate) fn link_accounts_moved(&self) {
        match self.link.role().as_deref() {
            Some("phone") => {
                let list: Vec<Value> = self.link_accounts().ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
                let ids: Vec<String> = list.iter().map(|a| format!("{}/{}/{}", a["network"], a["login_id"], a["state"] == "CONNECTED")).collect();
                let told = ids.join(" ");
                if self.inbox.setting("link.accounts_told").unwrap_or_default() != told {
                    self.inbox.set_setting("link.accounts_told", &told);
                    self.link.tell_accounts();
                }
            }
            // (An account logged out here may go through the phone again.)
            Some("pc") => {
                let _ = self.link_move(Ask::Auto);
            }
            _ => {}
        }
    }

    /// Computer: tells the phone which accounts of its own it could have (names only: a session
    /// leaves when the user takes the account on the phone).
    fn link_offer(&self, phones: &[Moved]) {
        let copied = self.link_copied();
        let nets: Value = self.networks().ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let mut offers = vec![];
        for n in nets.as_array().into_iter().flatten() {
            let net = n["id"].as_str().unwrap_or("");
            // (Snapchat with its key, as the computer takes the phone's.)
            let mode = mode_of(net, true);
            for l in n["logins"].as_array().into_iter().flatten() {
                let id = l["id"].as_str().unwrap_or("");
                let theirs = l["via_phone"] == true || phones.iter().any(|m| m.network == net && m.login_id == id) || copied.iter().any(|(cn, ci, _)| cn == net && ci == id);
                if mode != "hosted" && !id.is_empty() && id != "demo" && !theirs && !out(l["state"].as_str().unwrap_or("")) {
                    offers.push(json!({ "network": net, "login_id": id, "name": l["name"], "mode": mode }));
                }
            }
        }
        let offers = Value::Array(offers).to_string();
        let was = self.inbox.setting("link.offered").unwrap_or_default();
        if offers == was || (offers == "[]" && was.is_empty()) {
            return;
        }
        // What may leave is written first: the phone may take one at once.
        self.inbox.set_setting("link.offered", &offers);
        if let Err(e) = self.link_ask(None, "link_offer_accounts", json!({ "accounts_json": offers, "device_id": self.link.my_id() })) {
            // An older phone, or gone: offered again next time.
            log::info!("link: this computer's accounts not offered to the phone: {e}");
            self.inbox.set_setting("link.offered", "");
        }
    }

    /// Computer: whether it offered this account to the phone, and still has it.
    pub(crate) fn link_offered(&self, network: &str, login: &str) -> bool {
        let l: Vec<Value> = self.inbox.setting("link.offered").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        !login.is_empty()
            && l.iter().any(|a| a["network"] == network && a["login_id"] == login)
            && !self.hidden_account(network, login)
            && self.link_own().iter().any(|(n, id)| n == network && id == login)
    }

    /// Whether an account is on this device, in its private space too.
    fn link_has(&self, network: &str, login: &str) -> bool {
        [false, true].iter().filter_map(|p| self.network_list(*p).ok()).any(|nets| {
            nets.as_array().into_iter().flatten().filter(|n| n["id"] == network).flat_map(|n| n["logins"].as_array().into_iter().flatten()).any(|l| l["id"] == login && !out(l["state"].as_str().unwrap_or("")))
        })
    }

    fn link_offers_of(&self, device: &str) -> Vec<Value> {
        let l: Vec<Value> = self.inbox.setting(&format!("link.offers.{device}")).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        l.into_iter().filter(|a| !self.link_has(a["network"].as_str().unwrap_or(""), a["login_id"].as_str().unwrap_or(""))).collect()
    }
}

#[uniffi::export]
impl Engine {
    /// Phone: a paired computer says which accounts of its own the phone could have
    /// (`[{network, login_id, name, mode}]`, no session). They are only shown (`link_offers`):
    /// one comes when the user takes it (`link_take_account`).
    pub fn link_offer_accounts(&self, accounts_json: String, device_id: String) -> R<()> {
        self.link_phone_only()?;
        if !self.link.devices().iter().any(|d| d.id == device_id) {
            return Err(err("no such computer"));
        }
        let list: Vec<Value> = serde_json::from_str(&accounts_json).map_err(|e| err(e.to_string()))?;
        let short = |v: &Value| v.as_str().unwrap_or("").chars().take(200).collect::<String>();
        let list: Vec<Value> = list
            .iter()
            .take(50)
            .map(|a| (short(&a["network"]), short(&a["login_id"]), short(&a["name"])))
            .filter(|(n, id, _)| !id.is_empty() && mode_of(n, true) != "hosted")
            .map(|(n, id, name)| json!({ "mode": mode_of(&n, true), "network": n, "login_id": id, "name": name }))
            .collect();
        self.inbox.set_setting(&format!("link.offers.{device_id}"), &Value::Array(list).to_string());
        self.inbox.emit("link", "", "", "", Some(json!({ "state": "offers", "device": device_id })));
        Ok(())
    }

    /// Phone: the accounts of its computers it doesn't have: `[{device_id, device, online,
    /// network, login_id, name, mode}]`.
    pub fn link_offers(&self) -> String {
        if self.link.role().as_deref() != Some("phone") {
            return "[]".into();
        }
        let online: Vec<Value> = serde_json::from_str(&self.link.devices_json()).unwrap_or_default();
        let mut l = vec![];
        for d in self.link.devices() {
            for mut a in self.link_offers_of(&d.id) {
                a["device_id"] = json!(d.id);
                a["device"] = json!(d.name);
                a["online"] = json!(online.iter().any(|o| o["id"] == d.id.as_str() && o["online"] == true));
                l.push(a);
            }
        }
        Value::Array(l).to_string()
    }

    /// Phone: takes an account a computer offered (`link_offers`); the computer keeps it too.
    /// Telegram may ask for the account's password: "link" change `{state:
    /// "telegram_password", slot, hint}`, then `link_telegram_password`. Returns its ID.
    pub fn link_take_account(&self, device_id: String, network: String, login_id: String) -> R<String> {
        self.link_phone_only()?;
        if !self.link_offers_of(&device_id).iter().any(|a| a["network"] == network.as_str() && a["login_id"] == login_id.as_str()) {
            return Err(err("no such account"));
        }
        let _one = self.link.moving.lock().unwrap_or_else(|e| e.into_inner());
        let mode = mode_of(&network, true);
        let id = self.link_get(&network, &login_id, mode, Some(&device_id)).map_err(|f| match f {
            Fail::Later(e) if cut_short(&e) => err("The computer did not answer"),
            f => f.into(),
        })?;
        self.link_remember(&network, &id, mode);
        self.inbox.emit("accounts", "", "", &network, None);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_told_apart_by_its_login() {
        assert_eq!(mark_of("csrftoken=a; sessionid=1%3Ab; rur=x"), mark_of("sessionid=1%3Ab; rur=y"));
        assert_ne!(mark_of("sessionid=1%3Ab"), mark_of("sessionid=1%3Ac"));
        assert_ne!(mark_of("li_at=1; JSESSIONID=x"), mark_of("li_at=2; JSESSIONID=x"));
        assert_ne!(mark_of("xoxd-1"), mark_of("xoxd-2"));
        assert!(!mark_of("sessionid=secret").contains("secret"));
    }
}
