//! The engine the app runs on: the same API as the Go engine had (JSON strings, same names),
//! over the inbox database, with each network implemented in Rust. Functions not ported yet
//! live in engine_todo.rs (generated) and answer "not available yet".

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use crate::accounts::{Account, Slots, TT_SOCIAL};
use crate::inbox::{ChangeListener, Inbox, ME, now_ms};
use crate::wa::{LoginEvent, Wa};

// Flat: the app gets the message itself (its text), not "v1=<message>".
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum EngineError {
    #[error("{0}")]
    Failed(String),
    /// What isn't there yet is logged, not shown: the apps say it in their language.
    #[error("Not available on this version yet.")]
    NotYet(#[allow(dead_code)] String),
}

impl EngineError {
    pub fn msg(s: impl Into<String>) -> Self {
        EngineError::Failed(s.into())
    }
}

impl From<rusqlite::Error> for EngineError {
    fn from(e: rusqlite::Error) -> Self {
        EngineError::Failed(e.to_string())
    }
}

type R<T> = Result<T, EngineError>;

const TAG_FAVOURITE: &str = "m.favourite";

/// The Labs features (`Engine::labs`), all off until the user turns them on.
const LABS: &[&str] = &["messenger_backup"];
pub(crate) const TAG_ARCHIVED: &str = "fi.omnichat.archived";

/// The networks this engine runs, in the order the app lists them.
const NETWORKS: &[(&str, &str)] = &[("whatsapp", "WhatsApp"), ("instagram", "Instagram"), ("messenger", "Messenger"), ("telegram", "Telegram"), ("discord", "Discord"), ("snapchat", "Snapchat"), ("tiktok", "TikTok"), ("linkedin", "LinkedIn"), ("slack", "Slack"), ("signal", "Signal"), ("sms", "SMS"), ("rcs", "RCS")];

/// The flow of an Instagram login as the app that waits for a code (`ig_native_code_step`).
const NATIVE_CODE: &str = "native_code";

/// The step that asks for the code a login as the Instagram app wants: the web login's
/// two-factor step's shape ("2fa"), so the app shows its own code form.
fn ig_native_code_step(kind: &crate::ig::native::PendingKind) -> Value {
    use crate::ig::native::PendingKind;
    match kind {
        PendingKind::TwoStep { method, .. } => json!({ "type": "user_input", "step_id": "2fa",
            "instructions": if method == "sms" { "The code Instagram sent you by text message, or a backup code." }
                else { "The code from your authenticator app, or a backup code." },
            "user_input": { "fields": [{ "type": "2fa_code", "id": "code", "name": "Code", "backup": true }] } }),
        PendingKind::ProfileCode { .. } => json!({ "type": "user_input", "step_id": "2fa",
            "instructions": "The code Instagram sent to your email or phone.",
            "user_input": { "fields": [{ "type": "2fa_code", "id": "code", "name": "Code" }] } }),
    }
}

/// A login whose account slot is gone (logged out, or the same account found twice): it is
/// never continued on another account (the first one's, say), it starts again.
fn login_gone() -> EngineError {
    EngineError::msg("This login has ended: start it again.")
}

struct LoginSession {
    network: String,
    flow: String,
    /// The account slot the login fills (see accounts.rs).
    slot: u32,
}

#[derive(uniffi::Object)]
pub struct Engine {
    pub(crate) inbox: Arc<Inbox>,
    pub(crate) rt: tokio::runtime::Runtime,
    pub(crate) dir: PathBuf,
    // Each network's accounts (several per network: see accounts.rs).
    pub(crate) wa: Slots<Wa>,
    pub(crate) ig: Slots<crate::ig::Ig>,
    pub(crate) tg: Slots<crate::tg::Tg>,
    pub(crate) dc: Slots<crate::dc::Dc>,
    pub(crate) snap: Slots<Arc<crate::snap::Snap>>,
    pub(crate) tt: Slots<crate::tt::Tt>,
    pub(crate) li: Slots<crate::linkedin::Li>,
    pub(crate) sk: Slots<crate::slack::Sl>,
    pub(crate) msgr: Slots<crate::messenger::Msgr>,
    // Signal (linked device): see signal.rs.
    pub(crate) sg: Slots<crate::signal::Signal>,
    /// RCS through a pairing with Google Messages on the phone (gm.rs).
    pub(crate) gm: crate::gm::Gm,
    /// The paired phone or computers (link/).
    pub(crate) link: Arc<crate::link::Link>,
    sessions: Mutex<HashMap<String, LoginSession>>,
    /// Instagram logins typed in the app, by login session (see ig_login.rs).
    ig_logins: Mutex<HashMap<String, Arc<crate::ig_login::IgLogin>>>,
    /// Instagram logins as the Android app waiting for a code, by login session.
    ig_native_logins: Mutex<HashMap<String, NativeLogin>>,
}

/// An Instagram login as the Android app that waits for a code: its client (and the cookies
/// it was given), what the code goes with, and the username typed.
#[derive(Clone)]
struct NativeLogin {
    native: Arc<crate::ig::native::Native>,
    pending: crate::ig::native::Pending,
    user: String,
}

pub(crate) fn session_id() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::getrandom(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn sha256(b: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(b).into()
}

fn tags_of(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

impl Engine {
    /// Reports on its own a login that left the expected way (a check Instagram asks for that
    /// Mosaik doesn't answer yet, an answer it doesn't know): `area` and `reason` say which, and
    /// `raw` is reduced here to its shape (keys and types, never a value) plus the app screens
    /// it names (`com.instagram.…`, `com.bloks.…` identifiers), so nothing of the person (name,
    /// password, codes, tokens) goes. At most once a day per reason, in the background; never
    /// with Extra Privacy.
    pub(crate) fn auto_report(&self, area: &str, reason: &str, raw: Option<&Value>, error: &str) {
        // Android's optional aggregate counters do not cover diagnostics linked to
        // an installation. Only send reports the person explicitly submits.
        if cfg!(target_os = "android") || crate::premium::state(&self.dir).private_analytics() {
            return;
        }
        let key = format!("auto_report.{area}.{reason}");
        let now = crate::inbox::now_ms();
        if self.inbox.setting(&key).and_then(|v| v.parse::<i64>().ok()).is_some_and(|t| now - t < 24 * 3600_000) {
            return;
        }
        self.inbox.set_setting(&key, &now.to_string());
        let screens: Vec<String> = raw
            .map(|v| {
                let text = v.to_string();
                let mut found: Vec<String> = vec![];
                for start in text.match_indices("com.instagram.").chain(text.match_indices("com.bloks.")).map(|(i, _)| i) {
                    let id: String = text[start..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_')).collect();
                    if !found.contains(&id) && found.len() < 40 {
                        found.push(id);
                    }
                }
                found
            })
            .unwrap_or_default();
        // An error's words, without anything that looks like an address, a number or a token.
        let error: String = error
            .split_whitespace()
            .filter(|w| !w.contains('@') && w.chars().filter(|c| c.is_ascii_digit()).count() < 4 && w.len() < 40)
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(300)
            .collect();
        let log = json!({
            "area": area, "reason": reason, "error": error, "screens": screens,
            "shape": raw.map(|v| crate::ig::native::polls::shape(v, 0)),
        });
        let body = json!({
            "text": format!("[auto] {area}: {reason}"), "log": log.to_string(),
            "install": crate::premium::report_id(&self.dir), "version": crate::client_id::app_version(),
        });
        log::info!("auto report: {area}: {reason}");
        self.rt.spawn(async move {
            let _ = crate::premium::post("/report", body).await;
        });
    }

    /// Whether a Labs feature is on (off by default).
    pub(crate) fn lab(&self, name: &str) -> bool {
        self.inbox.setting(&format!("labs.{name}")).as_deref() == Some("on")
    }
}

#[uniffi::export]
impl Engine {
    /// Opens the engine on data_dir. Changes go to listener from the engine's threads.
    #[uniffi::constructor]
    pub fn open(data_dir: String, listener: Arc<dyn ChangeListener>) -> R<Arc<Self>> {
        crate::init_logging();
        crate::init_tls();
        let dir = PathBuf::from(data_dir);
        std::fs::create_dir_all(&dir).map_err(|e| EngineError::msg(e.to_string()))?;
        // A panic that ends the process is offered at the next start, as the app's own crashes.
        crate::crash::install(&dir);
        crate::server::init(&dir);
        // Encrypted with the device's data key (given before, set_storage_key): what is still
        // in the clear is converted now, once; without the right key, nothing opens or changes.
        crate::at_rest::prepare_dir(&dir, crate::at_rest::keys().as_deref()).map_err(EngineError::msg)?;
        let inbox = Arc::new(Inbox::open(&dir, listener)?);
        // What older versions stored with an ID for a name, or shown where the network hides it.
        inbox.repair_names_and_notices();
        if let Some(l) = inbox.setting("locale") { crate::client_id::set_locale(&l); }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(3)
            .enable_all()
            .thread_name("omnicore")
            .build()
            .map_err(|e| EngineError::msg(e.to_string()))?;
        let wa = Slots::open("whatsapp", inbox.clone(), {
            let (i, d) = (inbox.clone(), dir.clone());
            move |n| Wa::new(i.clone(), d.clone(), n)
        });
        let ig = Slots::open("instagram", inbox.clone(), {
            let i = inbox.clone();
            move |n| crate::ig::Ig::new(i.clone(), n)
        });
        let tg = Slots::open("telegram", inbox.clone(), {
            let (i, d) = (inbox.clone(), dir.clone());
            move |n| crate::tg::Tg::new(i.clone(), d.clone(), n)
        });
        let dc = Slots::open("discord", inbox.clone(), {
            let i = inbox.clone();
            move |n| crate::dc::Dc::new(i.clone(), n)
        });
        // Chats filed before their account's ID was known (older versions, one account):
        // given the first account's ID, so they stay with it.
        for (net, me) in [("instagram", ig.slot(0).and_then(|a| a.me())), ("telegram", tg.slot(0).and_then(|a| a.me())), ("discord", dc.slot(0).and_then(|a| a.me()))] {
            if let Some(me) = me {
                let _ = inbox.db().execute(
                    "UPDATE room SET login_id=?2 WHERE network=?1 AND login_id='' AND NOT EXISTS
                       (SELECT 1 FROM room o WHERE o.network=?1 AND o.login_id=?2 AND o.portal_id=room.portal_id)",
                    rusqlite::params![net, me],
                );
            }
        }
        let snap = Slots::open(crate::snap::NET, inbox.clone(), {
            let (i, d) = (inbox.clone(), dir.clone());
            move |n| crate::snap::Snap::new(i.clone(), d.clone(), n)
        });
        // Pictures and videos fetched from Instagram's servers: a month at most, 300 MB at most.
        let cache = dir.join("cache").join("remote");
        rt.spawn_blocking(move || prune_cache(&cache, 30 * 86_400, 300 << 20));
        let tt = Slots::open(crate::tt::NET, inbox.clone(), {
            let i = inbox.clone();
            move |n| crate::tt::Tt::new(i.clone(), n)
        });
        let li = Slots::open(crate::linkedin::NET, inbox.clone(), {
            let i = inbox.clone();
            move |n| crate::linkedin::Li::new(i.clone(), n)
        });
        let sk = Slots::open(crate::slack::NET, inbox.clone(), {
            let i = inbox.clone();
            move |n| crate::slack::Sl::new(i.clone(), n)
        });
        let msgr = Slots::open(crate::messenger::NET, inbox.clone(), {
            let (i, d) = (inbox.clone(), dir.clone());
            move |n| crate::messenger::Msgr::new(i.clone(), d.clone(), n)
        });
        let sg = Slots::open(crate::signal::NET, inbox.clone(), {
            let (i, d) = (inbox.clone(), dir.clone());
            move |n| crate::signal::Signal::new(i.clone(), &d, n)
        });
        let link = crate::link::Link::new(inbox.clone(), rt.handle().clone());
        let gm = crate::gm::Gm::new(inbox.clone());
        let engine = Arc::new(Self { inbox, rt, dir, wa, ig, tg, dc, snap, tt, li, sk, msgr, sg, gm, link, sessions: Mutex::new(HashMap::new()), ig_logins: Mutex::new(HashMap::new()), ig_native_logins: Mutex::new(HashMap::new()) });
        engine.link.attach(&engine);
        crate::engine_chat::migrate(&engine.inbox);
        // A scheduled message being sent when the app stopped: its message's answer when it came
        // (sent), otherwise failed, to be sent again or cancelled (left "sending", nothing would
        // ever touch it). One handed to the network may have left: said so, never re-sent alone.
        let _ = engine.inbox.db().execute_batch(
            "UPDATE scheduled SET state='sent', error='' WHERE state='sending' AND event_id<>''
                AND EXISTS (SELECT 1 FROM event WHERE event_id=scheduled.event_id AND status NOT IN ('pending','failed'));
             UPDATE scheduled SET state='failed', error='Not confirmed: check in the chat whether it was sent.'
                WHERE state='sending' AND event_id<>'';
             UPDATE scheduled SET state='failed', error='The app stopped while sending: try again.' WHERE state='sending';",
        );
        crate::engine_chat::spawn_keeper(&engine);
        Ok(engine)
    }

    /// Labs: features not tested enough to be on by default, `{name: on}`. Today
    /// "messenger_backup": Messenger's older encrypted chats restored from Meta's backup with
    /// the user's PIN (never tried against Meta; wrong tries may lock the backup). (The
    /// Instagram login as the Android app, once "instagram_native" here, is every typed
    /// Instagram login now: `ig_native_login`.)
    pub fn labs(&self) -> String {
        Value::Object(LABS.iter().map(|n| (n.to_string(), json!(self.lab(n)))).collect()).to_string()
    }

    /// Turns a Labs feature (`labs`) on or off.
    pub fn set_lab(&self, name: String, on: bool) -> R<()> {
        if !LABS.contains(&name.as_str()) {
            return Err(EngineError::msg("unknown Labs feature"));
        }
        self.inbox.set_setting(&format!("labs.{name}"), if on { "on" } else { "" });
        Ok(())
    }

    /// The phone's language (BCP 47, "fr-CH"), optionally followed by its other languages
    /// ("fr-CH,de-CH,en-US"): networks that write texts themselves (group names Instagram makes)
    /// write them in the first; the web clients' Accept-Language lists them all.
    pub fn set_locale(&self, tag: String) {
        crate::client_id::set_locale(&tag);
        if self.inbox.setting("locale").as_deref() != Some(tag.as_str()) {
            self.inbox.set_setting("locale", &tag);
        }
    }

    /// Connects every account that was logged in (and not turned off).
    pub fn start(&self) -> R<()> {
        self.link.start();
        if !self.paused("whatsapp") {
            for wa in self.wa.paired() {
                self.rt.spawn(async move { wa.connect(None).await });
            }
        }
        if !self.paused("instagram") {
            for ig in self.ig.paired() {
                self.connect_until_online(Some(ig), None);
            }
        }
        if !self.paused("telegram") {
            for tg in self.tg.paired() {
                self.connect_until_online(None, Some(tg));
            }
        }
        if !self.paused("snapchat") {
            self.snap.paired().iter().for_each(|a| a.connect(self.rt.handle()));
        }
        if !self.paused("discord") {
            for dc in self.dc.paired() {
                self.rt.spawn(async move { dc.connect().await });
            }
        }
        if !self.paused(crate::tt::NET) {
            for tt in self.tt.paired() {
                self.rt.spawn(async move {
                    if let Err(e) = tt.connect(None).await {
                        log::warn!("tiktok connect: {e}");
                    }
                });
            }
        }
        if !self.paused(crate::gm::NET) && self.gm.paired() {
            let gm = self.gm.clone();
            self.rt.spawn(async move { gm.connect().await });
        }
        if !self.paused(crate::linkedin::NET) {
            for li in self.li.paired() {
                self.rt.spawn(async move {
                    if let Err(e) = li.connect(None, None).await {
                        log::warn!("linkedin connect: {e}");
                    }
                });
            }
        }
        if !self.paused(crate::slack::NET) {
            for sk in self.sk.paired() {
                self.rt.spawn(async move {
                    if let Err(e) = sk.connect(None).await {
                        log::warn!("slack connect: {e}");
                    }
                });
            }
        }
        if !self.paused(crate::messenger::NET) {
            for msgr in self.msgr.paired() {
                self.rt.spawn(async move {
                    if let Err(e) = msgr.connect(None).await {
                        log::warn!("messenger connect: {e}");
                    }
                });
            }
        }
        if !self.paused(crate::signal::NET) {
            self.sg.paired().iter().for_each(|a| a.connect(self.rt.handle()));
        } else {
            // Paused: no connection, but disappearing messages still go (signal/expire.rs).
            self.sg.paired().iter().for_each(|a| a.keep_expiring(self.rt.handle()));
        }
        Ok(())
    }

    pub fn stop(&self) {
        self.link.stop();
        self.wa.all().iter().for_each(|a| a.disconnect());
        self.ig.all().iter().for_each(|a| a.disconnect());
        self.tg.all().iter().for_each(|a| a.disconnect());
        self.dc.all().iter().for_each(|a| a.disconnect());
        self.snap.all().iter().for_each(|a| a.disconnect());
        self.tt.all().iter().for_each(|a| a.disconnect());
        self.li.all().iter().for_each(|a| a.disconnect());
        self.sk.all().iter().for_each(|a| a.disconnect());
        self.msgr.all().iter().for_each(|a| a.disconnect());
        self.sg.all().iter().for_each(|a| a.disconnect());
        self.gm.disconnect();
    }

    pub fn reset_connections(&self) {
        // A Signal link waiting for its scan: its socket went with the old network.
        self.sg.all().iter().for_each(|a| a.renew_link());
        if !self.paused("whatsapp") {
            for wa in self.wa.paired() {
                self.rt.spawn(async move { wa.reconnect().await });
            }
        }
        // Instagram: its sockets open again at once and the inbox is read; an account whose
        // loops never started is connected as before.
        if !self.paused("instagram") {
            for ig in self.ig.paired() {
                if ig.is_running() {
                    ig.network_changed();
                } else {
                    self.rt.spawn(async move {
                        let _ = ig.connect(None).await;
                    });
                }
            }
        }
        // Snapchat: connect alone does nothing while a worker runs (its wait may have grown
        // during the gap); a new worker starts with a new HTTP client.
        if !self.paused("snapchat") {
            for snap in self.snap.paired() {
                snap.disconnect();
                snap.connect(self.rt.handle());
            }
        }
        if !self.paused("signal") {
            self.sg.paired().iter().for_each(|a| a.reconnect(self.rt.handle()));
        }
        // TikTok: read now, not after a wait grown during the gap.
        if !self.paused(crate::tt::NET) {
            self.tt.paired().iter().for_each(|a| a.network_changed());
        }
        // LinkedIn: its realtime stream opens again now.
        if !self.paused(crate::linkedin::NET) {
            self.li.paired().iter().for_each(|a| a.network_changed());
        }
        if !self.paused(crate::slack::NET) {
            self.sk.paired().iter().for_each(|a| a.network_changed());
        }
        // Messenger: new sockets (Lightspeed resumed from where it was, and the encrypted
        // half); the page is read again only when old or never read.
        if !self.paused(crate::messenger::NET) {
            for msgr in self.msgr.paired() {
                self.rt.spawn(async move {
                    if let Err(e) = msgr.network_changed().await {
                        log::warn!("messenger reconnect: {e}");
                    }
                });
            }
        }
        // Discord: a dead gateway would only show after one or two missed heartbeats (up to
        // 80 s); the new session resumes where the old one stopped.
        if !self.paused("discord") {
            for dc in self.dc.paired() {
                dc.disconnect();
                self.rt.spawn(async move { dc.connect().await });
            }
        }
        // Telegram: a new connection (it may still say connected on a dead socket); one that
        // never connected keeps trying as at start.
        if !self.paused("telegram") {
            for tg in self.tg.paired() {
                if tg.has_client() {
                    self.rt.spawn(async move { tg.restart().await });
                } else {
                    self.connect_until_online(None, Some(tg));
                }
            }
        }
    }

    // ---- Networks and accounts ----

    pub fn networks(&self) -> R<String> {
        Ok(self.network_list(false)?.to_string())
    }
}

impl Engine {
    /// The Snapchat account logged in as `login_id`.
    fn snap_account(&self, login_id: &str) -> R<Arc<crate::snap::Snap>> {
        let found = self.snap.all().into_iter().find(|a| a.login_id().as_deref() == Some(login_id));
        found.ok_or_else(|| EngineError::msg("this account isn't logged in"))
    }

    pub(crate) fn network_list(&self, private: bool) -> R<Value> {
        let mut out = vec![];
        for (id, name) in NETWORKS {
            // SMS only where the phone sends them (the Android app).
            if *id == crate::sms::NET && !crate::sms::available() {
                continue;
            }
            // Google Messages is no longer offered: Google refuses its sign-in from the app
            // ("not secure"). Still listed where it is paired, to log out of it.
            if *id == crate::gm::NET && !self.gm.paired() && !self.hosted().iter().any(|n| n == id) {
                continue;
            }
            let mut logins = vec![];
            let flows = match *id {
                "whatsapp" => {
                    for wa in self.wa.paired() {
                        let mut l = json!({ "id": wa.me().unwrap_or_default(), "name": wa.my_name(), "state": wa.bridge_state() });
                        // The phone has been offline long enough for WhatsApp to unlink soon.
                        if let Some(seen) = wa.phone_quiet_since() {
                            l["warning"] = json!("phone_inactive");
                            l["phone_seen"] = json!(seen);
                        }
                        logins.push(l);
                    }
                    json!([
                        { "id": "phone", "name": "Pairing code", "kind": "same_device", "recommended": true,
                          "description": "Enter your number, then type the 8-character code in WhatsApp: Linked devices → Link a device → Link with phone number instead." },
                        { "id": "qr", "name": "QR code", "kind": "other_device",
                          "description": "Scan the code with WhatsApp on another phone: Linked devices → Link a device." }
                    ])
                }
                "instagram" => {
                    for ig in self.ig_listed() {
                        logins.push(self.ig_login_entry(&ig));
                    }
                    // The way in: the login typed in Mosaik, done as Instagram's Android app does
                    // (ig_native_login); its codes are asked for in Mosaik's form, and only what it
                    // can't finish goes on on Instagram's own page. Instagram's page behind Mosaik's
                    // form (the assisted login, a web session) stays as the other way.
                    json!([
                        { "id": "password", "name": "Username and password", "kind": "same_device", "recommended": true,
                          "description": "Typed here; Mosaik signs you in as Instagram's app does and keeps the session on this phone." },
                        { "id": "cookies", "name": "On Instagram's website", "kind": "same_device", "recommended": false,
                          "description": "Mosaik signs you in on Instagram's own page." },
                    ])
                }
                "telegram" => {
                    for tg in self.tg.paired() {
                        logins.push(json!({ "id": tg.me().unwrap_or_default(), "name": tg.my_name(), "state": tg.bridge_state() }));
                    }
                    if self.tg.main().available() {
                        json!([{ "id": "phone", "name": "Phone number", "kind": "same_device", "recommended": true,
                                 "description": "Your Telegram phone number, then the code Telegram sends you." }])
                    } else {
                        json!([])
                    }
                }
                "snapchat" => {
                    for (snap, (id, state)) in self.snap.all().into_iter().filter_map(|a| a.account().map(|x| (a, x))) {
                        let name = snap.my_name(&id);
                        let mut l = json!({ "id": id, "name": if name.is_empty() { "Snapchat".to_string() } else { name }, "state": state });
                        // Snapchat no longer has the key that reads the chats here: "Use
                        // Snapchat here" registers it again.
                        if snap.key_elsewhere() {
                            l["warning"] = json!("open_elsewhere");
                        } else if snap.terms_wanted() {
                            // New terms of service to read and accept (`snap_terms`).
                            l["warning"] = json!("terms");
                        }
                        logins.push(l);
                    }
                    json!([
                        { "id": "web", "name": "Log in on snapchat.com", "kind": "same_device", "recommended": true,
                          "description": "Your username or email and password on Snapchat's own page, as on a computer." },
                        { "id": "session", "name": "Session cookies", "kind": "same_device",
                          "description": "For advanced users: the Cookie header of a session open in a browser." },
                    ])
                }
                "discord" => {
                    for dc in self.dc.paired() {
                        logins.push(json!({ "id": dc.me().unwrap_or_default(), "name": dc.my_name(), "state": dc.bridge_state() }));
                    }
                    json!([
                        { "id": "password", "name": "Email and password", "kind": "same_device", "recommended": true,
                          "description": "Log in as on discord.com, with a code if your account has two-factor authentication." },
                        { "id": "qr", "name": "QR code", "kind": "other_device",
                          "description": "Scan the code with the Discord app on another phone: Settings → Scan QR code." },
                        { "id": "token", "name": "Token", "kind": "same_device",
                          "description": "For advanced users: the token of a session open in a browser." },
                    ])
                }
                "tiktok" => {
                    for tt in self.tt.paired() {
                        logins.push(json!({ "id": tt.me().unwrap_or_else(|| "tiktok".into()), "name": tt.my_name(), "state": tt.bridge_state() }));
                    }
                    json!([{ "id": "cookies", "name": "Username and password", "kind": "same_device", "recommended": true,
                             "description": "Typed here; Mosaik signs you in on TikTok's own page and keeps the session on this phone." }])
                }
                "linkedin" => {
                    for li in self.li.paired() {
                        logins.push(json!({ "id": li.me().unwrap_or_else(|| "linkedin".into()), "name": li.my_name(), "state": li.bridge_state() }));
                    }
                    json!([{ "id": "cookies", "name": "Log in on linkedin.com", "kind": "same_device", "recommended": true,
                             "description": "Log in on LinkedIn's own page; Mosaik keeps the session on this phone." }])
                }
                "slack" => {
                    for sk in self.sk.paired() {
                        logins.push(json!({ "id": sk.me().unwrap_or_else(|| "slack".into()), "name": sk.my_name(), "state": sk.bridge_state() }));
                    }
                    json!([{ "id": "email", "name": "Code by e-mail", "kind": "same_device", "recommended": true,
                             "description": "Slack sends a code to your address. For workspaces without single sign-on." }])
                }
                "messenger" => {
                    for msgr in self.msgr.paired() {
                        logins.push(json!({ "id": msgr.me().unwrap_or_else(|| "messenger".into()), "name": msgr.my_name(), "state": msgr.bridge_state() }));
                    }
                    json!([{ "id": "cookies", "name": "Username and password", "kind": "same_device", "recommended": true,
                             "description": "Typed here; Mosaik signs you in on Messenger's own page and keeps the session on this phone." }])
                }
                "signal" => {
                    for sg in self.sg.paired() {
                        logins.push(json!({ "id": sg.me().unwrap_or_else(|| "signal".into()), "name": sg.my_name(), "state": sg.bridge_state() }));
                    }
                    json!([{ "id": "qr", "name": "QR code", "kind": "other_device", "recommended": true,
                             "description": "Scan the code with Signal on your phone: Settings → Linked devices → Link a new device." }])
                }
                "rcs" => {
                    if self.gm.paired() {
                        logins.push(json!({ "id": crate::gm::LOGIN, "name": "Google Messages", "state": self.gm.bridge_state() }));
                    }
                    // Recent Google Messages pair through the Google account (an emoji to pick on
                    // the phone) and may not offer the QR code scanner at all.
                    json!([
                        { "id": "google", "name": "Google account", "kind": "same_device", "recommended": true,
                          "description": "Sign in to the Google account of Google Messages on your phone, then pick on the phone the emoji Mosaik shows." },
                        { "id": "qr", "name": "QR code", "kind": "other_device",
                          "description": "Scan the code with Google Messages on your phone: profile picture → Device pairing → QR code scanner." }
                    ])
                }
                "sms" => {
                    if self.sms_enabled() {
                        logins.push(json!({ "id": crate::sms::LOGIN, "name": "This phone", "state": "CONNECTED" }));
                    }
                    json!([{ "id": "phone", "name": "Messages on this phone", "kind": "same_device", "recommended": true,
                             "description": "Mosaik reads and sends this phone's SMS. Android asks for your permission." }])
                }
                _ => json!([]),
            };
            // The account used when none is named (the default one, or the first).
            if let Some(d) = self.default_login_of(id) {
                for l in logins.iter_mut().filter(|l| l["id"].as_str() == Some(d.as_str())) {
                    l["default"] = json!(true);
                }
            }
            let mut n = json!({ "id": id, "name": name, "logins": logins, "flows": flows });
            if self.paused(id) {
                n["paused"] = json!(true);
            }
            out.push(n);
        }
        // Demo data (seed_demo, on an emulator): its networks show as connected, so their
        // screens can be looked at, until a real account is added.
        if self.inbox.setting("demo").as_deref() == Some("1")
            && out.iter().all(|n| n["logins"].as_array().is_none_or(|l| l.is_empty()))
        {
            for n in out.iter_mut() {
                if matches!(n["id"].as_str(), Some("whatsapp" | "discord" | "telegram" | "instagram" | "snapchat")) {
                    n["logins"] = json!([{ "id": "demo", "name": "Demo", "state": "CONNECTED" }]);
                }
            }
        }
        // A computer paired with the phone: the networks that go through the phone.
        self.link_hosted_logins(&mut out);
        for n in &mut out {
            let network = n["id"].as_str().unwrap_or_default().to_owned();
            if let Some(accounts) = n["logins"].as_array_mut() {
                accounts.retain(|a| self.hidden_account(&network, a["id"].as_str().unwrap_or_default()) == private);
            }
        }
        Ok(Value::Array(out))
    }
}

#[uniffi::export]
impl Engine {
    pub fn network_capabilities(&self, network: String) -> R<String> {
        Ok(match network.as_str() {
            "whatsapp" => json!({
                "mute": true, "mark_unread": true, "start_chat": true, "contacts": true, "search_users": true,
                "create_group": true, "block": true, "delete": true, "disappear": true, "polls": false,
            }),
            "instagram" => json!({ "mute": true, "mark_unread": true, "start_chat": true, "search_users": true, "message_requests": true, "create_group": true, "block": true, "delete": true }),
            "telegram" => json!({
                "mute": true, "mark_unread": true, "start_chat": true, "contacts": true,
                "create_group": true, "block": true, "delete": true, "disappear": true, "polls": true,
            }),
            "discord" => json!({ "mute": true, "mark_unread": true, "start_chat": true, "contacts": true, "create_group": true, "polls": true }),
            "snapchat" => json!({ "mute": true, "mark_unread": true, "delete": true, "send_text": crate::snap::direct_send(), "send_media": crate::snap::direct_send(), "send_snap": crate::snap::direct_send(), "stories": crate::snap::stories_enabled(), "post_story": false,
                // Friends, their chats and groups go through the same requests as messages.
                "contacts": crate::snap::direct_send(), "start_chat": crate::snap::direct_send(), "create_group": crate::snap::direct_send() }),
            "tiktok" => json!({ "mute": true, "mark_unread": true, "delete": true, "send_text": true, "send_media": false }),
            "linkedin" => json!({ "mute": true, "mark_unread": true, "delete": true, "send_text": true, "send_media": true, "message_requests": true, "start_chat": true, "search_users": true, "create_group": true, "block": true }),
            "slack" => json!({ "mute": true, "mark_unread": true, "delete": true, "send_text": true, "send_media": true, "start_chat": true, "search_users": true, "create_group": true }),
            // Polls: non-encrypted chats only (the encrypted ones answer "not yet"); sending in
            // end-to-end encrypted groups is off until tested in a real group.
            "messenger" => json!({
                "mute": true, "mark_unread": true, "delete": true, "send_text": true, "send_media": true,
                "polls": true, "block": true, "message_requests": true,
                "e2ee_groups": crate::messenger::e2ee_groups(),
            }),
            "signal" => crate::signal::capabilities(),
            _ => json!({}),
        }
        .to_string())
    }

    pub fn start_login(&self, network: String, flow_id: String) -> R<String> {
        let (flow_id, private) = match flow_id.strip_prefix("private:") {
            Some(id) => (id.to_owned(), true),
            None => (flow_id, false),
        };
        self.route_login(&network, private)?;
        self.link_before_login(&network);
        let slot = self.login_slot(&network)?;
        match network.as_str() {
            "whatsapp" => {
                let flow = if flow_id.is_empty() { "phone".to_string() } else { flow_id };
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: flow.clone(), slot });
                if flow == "phone" {
                    return Ok(json!({ "session_id": id, "network": network, "step": {
                        "type": "user_input", "step_id": "phone",
                        "instructions": "Your WhatsApp phone number, with its country code.",
                        "user_input": { "fields": [{ "type": "phone_number", "id": "phone_number", "name": "Phone number" }] }
                    }})
                    .to_string());
                }
                let wa = self.wa.slot(slot).unwrap_or_else(|| self.wa.main());
                wa.drain_login();
                self.rt.spawn(async move { wa.connect(Some(String::new())).await });
                self.next_login_step(&id)
            }
            "snapchat" if flow_id != "session" => {
                // Snapchat's official login page in mobile layout: the user signs in on
                // accounts.snapchat.com (passing attestation/2FA/CAPTCHA cleanly), and as soon as
                // it redirects off accounts.snapchat.com the session cookies come back to Rust
                // (zero WebView after login).
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: "web".into(), slot });
                let field = |name: &str, required: bool| json!({ "id": name, "required": required, "sources": [{ "type": "cookie", "name": name, "cookie_domain": "accounts.snapchat.com" }] });
                Ok(json!({ "session_id": id, "network": network, "step": {
                    "type": "cookies", "step_id": "cookies",
                    "instructions": "Log in to Snapchat.",
                    "cookies": {
                        "url": "https://accounts.snapchat.com/accounts/v2/login?continue=https%3A%2F%2Fwww.snapchat.com%2Fweb",
                        "wait_for_url_pattern": "^https://(www|web)\\.snapchat\\.com/",
                        "fields": [field("__Host-sc-a-auth-session", true), field("__Host-sc-a-nonce", true),
                                   field("__Host-X-Snap-Client-Cookie", false), field("__Host-sc-a-session", false)],
                    }
                }})
                .to_string())
            }
            "snapchat" => {
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: "session".into(), slot });
                Ok(json!({ "session_id": id, "network": network, "step": {
                    "type": "user_input", "step_id": "session",
                    "instructions": "Paste the Cookie header from your signed-in session on accounts.snapchat.com.",
                    "user_input": { "fields": [{ "type": "password", "id": "cookies", "name": "Session cookies" }] }
                }}).to_string())
            }
            "instagram" if flow_id != "cookies" => {
                // Typed in Mosaik (ig_login.rs); Instagram's page stays the way out of anything
                // this login doesn't know.
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: "password".into(), slot });
                Ok(json!({ "session_id": id, "network": network, "step": {
                    "type": "user_input", "step_id": "password",
                    "instructions": "Your Instagram login.",
                    "user_input": { "fields": [
                        { "type": "username", "id": "username", "name": "Username, email or phone number" },
                        { "type": "password", "id": "password", "name": "Password" },
                    ] }
                }})
                .to_string())
            }
            "instagram" => {
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: "cookies".into(), slot });
                let field = |name: &str, required: bool| json!({ "id": name, "required": required, "sources": [{ "type": "cookie", "name": name, "cookie_domain": "instagram.com" }] });
                // The page starts as the browser device of this slot's last login (ig/device.rs).
                let initial: Vec<Value> = crate::ig::device::for_login(&self.inbox, slot, None)
                    .into_iter()
                    .map(|(k, v)| json!({ "domain": ".instagram.com", "name": k, "value": v }))
                    .collect();
                Ok(json!({ "session_id": id, "network": network, "step": {
                    "type": "cookies", "step_id": "cookies",
                    "instructions": "Log in to Instagram.",
                    "cookies": {
                        "url": "https://www.instagram.com/accounts/login/",
                        "initial_cookies": initial,
                        // The session is made by the browser the account then speaks as.
                        "user_agent": self.ig.slot(slot).map(|a| a.browser().user_agent()).unwrap_or_else(|| crate::client_id::web_user_agent("instagram")),
                        "fields": [field("sessionid", true), field("csrftoken", true), field("ds_user_id", true),
                                   field("mid", false), field("ig_did", false), field("datr", false), field("rur", false)],
                    }
                }})
                .to_string())
            }
            "tiktok" => {
                // TikTok's own login page in the app's web view; once the inbox opens, the
                // session's cookies come back here. No login typed in the app: tiktok.com's
                // passport requests (/passport/web/user/login/) are signed by its obfuscated
                // webmssdk.js (it wraps XMLHttpRequest) and guarded by secsdk captchas, which
                // only the page itself can pass honestly (studied 26 Nov. 2026).
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: "cookies".into(), slot });
                let field = |name: &str, required: bool| json!({ "id": name, "required": required, "sources": [{ "type": "cookie", "name": name, "cookie_domain": "tiktok.com" }] });
                Ok(json!({ "session_id": id, "network": network, "step": {
                    "type": "cookies", "step_id": "cookies",
                    "instructions": "Log in to TikTok.",
                    "cookies": {
                        "url": crate::tt::LOGIN_URL,
                        // tiktok.com's phone pages push to the app: the computer's page logs in.
                        "user_agent": self.tt.slot(slot).unwrap_or_else(|| self.tt.main()).browser().user_agent(),
                        "wait_for_url_pattern": "^https://www\\.tiktok\\.com/(foryou|messages|explore|following|@|\\?|$)",
                        "fields": [field("sessionid", true), field("sid_tt", false), field("sessionid_ss", false), field("sid_guard", false),
                                   field("uid_tt", false), field("ttwid", false), field("tt-target-idc", false), field("tt_csrf_token", false),
                                   field("odin_tt", false), field("msToken", false), field("store-idc", false), field("tt_chain_token", false)],
                    }
                }})
                .to_string())
            }
            "linkedin" => {
                // LinkedIn's own login page in the app's web view; once the feed opens, the
                // session's cookies come back here. No password typed in the app.
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: "cookies".into(), slot });
                Ok(json!({ "session_id": id, "network": network, "step": self.li_login_step(slot) }).to_string())
            }
            "slack" => {
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: flow_id.clone(), slot });
                let step = self.sk_email_step();
                Ok(json!({ "session_id": id, "network": network, "step": step }).to_string())
            }
            "messenger" => {
                // Messenger's own login page in the app's web view; once the inbox opens, the
                // session's cookies come back here.
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: "cookies".into(), slot });
                let field = |name: &str, required: bool| json!({ "id": name, "required": required, "sources": [{ "type": "cookie", "name": name, "cookie_domain": "messenger.com" }] });
                Ok(json!({ "session_id": id, "network": network, "step": {
                    "type": "cookies", "step_id": "cookies",
                    "instructions": "Log in to Messenger.",
                    "cookies": {
                        "url": crate::messenger::LOGIN_URL,
                        // messenger.com's phone pages push to the app: the computer's page logs in.
                        "user_agent": self.msgr.slot(slot).unwrap_or_else(|| self.msgr.main()).browser().user_agent(),
                        "wait_for_url_pattern": "^https://www\\.messenger\\.com/(t/|e2ee/|\\?|$)",
                        "fields": [field("c_user", true), field("xs", true), field("datr", false), field("fr", false), field("sb", false)],
                    }
                }})
                .to_string())
            }
            "discord" => {
                let id = session_id();
                let flow = if flow_id.is_empty() { "password".to_string() } else { flow_id };
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: flow.clone(), slot });
                let step = match flow.as_str() {
                    "qr" => {
                        let dc = self.dc.slot(slot).unwrap_or_else(|| self.dc.main());
                        let s = self.rt.block_on(async move { dc.login_qr_start().await })?;
                        self.dc_step(&id, s)?
                    }
                    "token" => json!({ "type": "user_input", "step_id": "token", "instructions": "The token of a Discord session open in a browser.",
                        "user_input": { "fields": [{ "type": "password", "id": "token", "name": "Token" }] } }),
                    _ => json!({ "type": "user_input", "step_id": "password", "instructions": "Your Discord login.",
                        "user_input": { "fields": [
                            { "type": "email", "id": "login", "name": "Email or phone number" },
                            { "type": "password", "id": "password", "name": "Password" },
                        ] } }),
                };
                Ok(json!({ "session_id": id, "network": network, "step": step }).to_string())
            }
            "rcs" if flow_id == "google" => {
                // The phone's Google account, signed in on Google's own page in the app's web
                // view; its session's cookies come back here, then the emoji to pick (gm/gaia.rs).
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: "cookies".into(), slot });
                let field = |name: &str, domain: &str, required: bool| json!({ "id": name, "required": required, "sources": [{ "type": "cookie", "name": name, "cookie_domain": domain }] });
                Ok(json!({ "session_id": id, "network": network, "step": {
                    "type": "cookies", "step_id": "cookies",
                    "instructions": "Sign in to the Google account of Google Messages on your phone.",
                    "cookies": {
                        "url": "https://accounts.google.com/AccountChooser?continue=https://messages.google.com/web/config",
                        // Google refuses sign-ins from embedded web views: a computer's browser.
                        "user_agent": crate::client_id::Browser::current(crate::client_id::Platform::Windows).user_agent(),
                        "wait_for_url_pattern": "^https://messages\\.google\\.com/",
                        "fields": [field("SID", "google.com", true), field("HSID", "google.com", true), field("SSID", "google.com", true),
                                   field("APISID", "google.com", true), field("SAPISID", "google.com", true), field("OSID", "messages.google.com", true),
                                   field("__Secure-1PSIDTS", "google.com", false)],
                    }
                }})
                .to_string())
            }
            "rcs" => {
                // Google Messages on the phone scans a QR code; Mosaik becomes one of its paired
                // computers (gm.rs).
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: "qr".into(), slot });
                self.gm.start_pair(self.rt.handle());
                let step = self.gm_step(&id)?;
                Ok(json!({ "session_id": id, "network": network, "step": step }).to_string())
            }
            "signal" => {
                // The phone scans a QR code; Mosaik becomes one of the account's linked devices.
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: "qr".into(), slot });
                self.sg.slot(slot).unwrap_or_else(|| self.sg.main()).start_link(self.rt.handle());
                let step = self.sg_step(&id)?;
                Ok(json!({ "session_id": id, "network": network, "step": step }).to_string())
            }
            "telegram" => {
                let id = session_id();
                self.new_session(id.clone(), LoginSession { network: network.clone(), flow: "phone".into(), slot });
                Ok(json!({ "session_id": id, "network": network, "step": {
                    "type": "user_input", "step_id": "phone",
                    "instructions": "Your Telegram phone number, with its country code.",
                    "user_input": { "fields": [{ "type": "phone_number", "id": "phone_number", "name": "Phone number" }] }
                }})
                .to_string())
            }
            _ => Err(EngineError::NotYet(format!("login to {network}"))),
        }
    }

    pub fn submit_login(&self, session_id: String, mut input_json: String) -> R<String> {
        let network = self.session(&session_id)?;
        let slot = self.session_slot(&session_id);
        let input: HashMap<String, String> = serde_json::from_str(&input_json).map_err(|e| EngineError::msg(e.to_string()))?;
        match network.as_str() {
            // The Google session's cookies: the pairing with the phone starts, its emoji next.
            "rcs" => {
                let cookies = input.into_iter().filter(|(_, v)| !v.is_empty()).collect();
                self.gm.start_google_pair(self.rt.handle(), cookies);
                let step = self.gm_step(&session_id)?;
                Ok(json!({ "session_id": session_id, "network": network, "step": step }).to_string())
            }
            "whatsapp" => {
                let phone = input.get("phone_number").cloned().unwrap_or_default();
                let full = international_phone(&phone);
                let digits: String = full.chars().filter(|c| c.is_ascii_digit()).collect();
                if digits.len() < 7 {
                    return Err(EngineError::msg("Enter the full number, with its country code."));
                }
                // A national number (06…, 077…): refused here, the session kept, rather than by
                // WhatsApp, which ends the login and makes the next try start over.
                if !full.starts_with('+') {
                    return Err(EngineError::msg("Type the number with its country code (for example +33 6 12 34 56 78)."));
                }
                let wa = self.wa.slot(slot).ok_or_else(login_gone)?;
                wa.drain_login();
                self.rt.spawn(async move { wa.connect(Some(digits)).await });
                self.next_login_step(&session_id)
            }
            // The code a login as the Android app asked for.
            "instagram" if self.session_flow(&session_id) == NATIVE_CODE => {
                let code = input.get("code").cloned().unwrap_or_default();
                let login = self.ig_native_logins.lock().unwrap().get(&session_id).cloned().ok_or_else(|| EngineError::msg("Login cancelled."))?;
                let (native, pending) = (login.native.clone(), login.pending.clone());
                // A code Instagram didn't take is an error: the same step asks again.
                let outcome = self.rt.block_on(async move { native.submit_code(&pending, &code).await })?;
                let step = self.ig_native_outcome(&session_id, slot, login.native, &login.user, outcome)?;
                Ok(json!({ "session_id": session_id, "network": "instagram", "step": step }).to_string())
            }
            // A typed login is the Android app's (one try, never followed by the web one).
            "instagram" if self.session_flow(&session_id) != "cookies" && self.session_flow(&session_id) != "2fa" => {
                let get = |k: &str| input.get(k).cloned().unwrap_or_default();
                let step = self.ig_native_login(&session_id, slot, &get("username"), &get("password"))?;
                Ok(json!({ "session_id": session_id, "network": "instagram", "step": step }).to_string())
            }
            // The web login's two-factor code (ig_login.rs). No typed login starts the web one
            // now; it is kept, with its steps, as the way back should the app's login fail
            // everyone.
            "instagram" if self.session_flow(&session_id) == "2fa" => {
                let login = self.ig_logins.lock().unwrap().get(&session_id).cloned().ok_or_else(|| EngineError::msg("Login cancelled."))?;
                let code = input.get("code").cloned().unwrap_or_default();
                let step = self.rt.block_on(async move { login.two_factor(&code).await }).map_err(EngineError::msg)?;
                let step = self.ig_step(&session_id, slot, step)?;
                Ok(json!({ "session_id": session_id, "network": "instagram", "step": step }).to_string())
            }
            "instagram" => {
                self.ig_logins.lock().unwrap().remove(&session_id);
                let cookies = input.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
                let ig = self.ig.slot(slot).ok_or_else(login_gone)?;
                let ig2 = ig.clone();
                self.rt.block_on(async move { ig2.connect(Some(cookies)).await })?;
                self.sessions.lock().unwrap().remove(&session_id);
                let id = self.finish_login("instagram", slot)?;
                let _ = ig;
                Ok(json!({ "session_id": session_id, "network": "instagram",
                           "step": { "type": "complete", "step_id": "done", "complete": { "user_login_id": id } } }).to_string())
            }
            // Signal: the only input is "skip the history transfer"; the pending wait_login
            // then returns the end of the link. This answer is not a step of its own.
            "signal" if input.contains_key("skip_history") => {
                if let Some(sg) = self.sg.slot(slot) {
                    sg.skip_history();
                }
                Ok(json!({ "session_id": session_id, "network": crate::signal::NET, "step": { "type": "ack" } }).to_string())
            }
            "tiktok" => {
                let cookies = input.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
                let tt = self.tt.slot(slot).ok_or_else(login_gone)?;
                self.rt.block_on(async move { tt.connect(Some(cookies)).await })?;
                self.sessions.lock().unwrap().remove(&session_id);
                let id = self.finish_login("tiktok", slot)?;
                // The app's web view now holds this account's session (its hidden TikTok page
                // acts with it): the feed and the other social reads follow it.
                self.inbox.set_setting(TT_SOCIAL, &slot.to_string());
                Ok(json!({ "session_id": session_id, "network": "tiktok",
                           "step": { "type": "complete", "step_id": "done", "complete": { "user_login_id": id } } }).to_string())
            }
            "slack" => {
                let step = self.sk_submit_login(&session_id, slot, &input)?;
                Ok(json!({ "session_id": session_id, "network": crate::slack::NET, "step": step }).to_string())
            }
            "linkedin" => {
                self.li_connect_login(slot, &input)?;
                self.sessions.lock().unwrap().remove(&session_id);
                let id = self.finish_login(crate::linkedin::NET, slot)?;
                Ok(json!({ "session_id": session_id, "network": crate::linkedin::NET,
                           "step": { "type": "complete", "step_id": "done", "complete": { "user_login_id": id } } }).to_string())
            }
            "messenger" => {
                let flow = self.sessions.lock().unwrap().get(&session_id).map(|s| s.flow.clone()).unwrap_or_default();
                let account = self.msgr.slot(slot).ok_or_else(login_gone)?;
                let complete = |session_id: &str| {
                    json!({ "session_id": session_id, "network": "messenger",
                            "step": { "type": "complete", "step_id": "done", "complete": { "user_login_id": account.me().unwrap_or_default() } } })
                    .to_string()
                };
                if flow == "pin" && !self.lab("messenger_backup") {
                    // Labs turned off meanwhile: no PIN is tried.
                    self.sessions.lock().unwrap().remove(&session_id);
                    return Ok(complete(&session_id));
                }
                if flow == "pin" {
                    // The backup PIN (optional): typed by the user, wiped after use, never stored.
                    let mut input = input;
                    let pin = zeroize::Zeroizing::new(input.remove("pin").unwrap_or_default());
                    zeroize::Zeroize::zeroize(&mut input_json);
                    if pin.trim().is_empty() {
                        self.sessions.lock().unwrap().remove(&session_id);
                        return Ok(complete(&session_id));
                    }
                    let msgr = account.clone();
                    // Messenger is connected already: a failed restore asks for the PIN again
                    // (it may be left empty), it doesn't fail the login.
                    if let Err(e) = self.rt.block_on(async move { msgr.restore_backup(&pin).await }) {
                        log::warn!("messenger backup restore: {e}");
                        if e.retry() {
                            let (text, args) = e.message();
                            return Ok(crate::messenger::pin_step(&session_id, text, &args).to_string());
                        }
                    }
                    self.sessions.lock().unwrap().remove(&session_id);
                    return Ok(complete(&session_id));
                }
                let cookies = match input.get("cookies") {
                    Some(header) => header.clone(),
                    None => input.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; "),
                };
                // The same account twice is refused before connecting: both would share the
                // encrypted chats' file (named after the account), and logging the copy out
                // would remove the first one's device.
                if let Some(fbid) = crate::messenger::cookie_fbid(&cookies)
                    && self.msgr.paired().iter().any(|a| a.slot() != slot && a.me().as_deref() == Some(fbid.as_str()))
                {
                    self.sessions.lock().unwrap().remove(&session_id);
                    self.msgr.drop_unpaired(slot);
                    return Err(EngineError::msg("This account is already connected."));
                }
                let msgr = account.clone();
                self.rt.block_on(async move { msgr.connect(Some(cookies)).await })?;
                self.inbox.emit("accounts", "", "", "messenger", None);
                // Older encrypted chats sit in Meta's backup: offer the PIN when one opens it.
                // A Labs feature, off by default: without it the backup is not even looked at.
                let msgr = account.clone();
                let backup = if self.lab("messenger_backup") {
                    self.rt.block_on(async move { tokio::time::timeout(std::time::Duration::from_secs(20), msgr.backup_status()).await })
                } else {
                    Ok(Ok(Default::default()))
                };
                match backup {
                    Ok(Ok(st)) if st.wants_pin() && crate::msgr::backup::RESTORE_READY => {
                        if let Some(s) = self.sessions.lock().unwrap().get_mut(&session_id) {
                            s.flow = "pin".into();
                        }
                        return Ok(crate::messenger::pin_step(&session_id, "Messenger keeps your older encrypted chats in a backup that your PIN opens.", &[]).to_string());
                    }
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => log::warn!("messenger backup state: {e}"),
                    Err(_) => log::warn!("messenger backup state: no answer in 20 s"),
                }
                self.sessions.lock().unwrap().remove(&session_id);
                Ok(complete(&session_id))
            }
            "snapchat" => {
                // A pasted Cookie header, or the cookies the login page left (one field each).
                let credentials = match input.get("cookies") {
                    Some(header) => header.clone(),
                    None => input.iter().filter(|(k, v)| k.starts_with("__Host-") && !v.is_empty()).map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; "),
                };
                let snap = self.snap.slot(slot).ok_or_else(login_gone)?;
                let verified = self.rt.block_on(snap.check_login(&credentials)).map_err(EngineError::msg)?;
                // The same account twice is refused before its session is kept: both would
                // read and write the same chats.
                if self.snap.paired().iter().any(|a| a.slot() != slot && a.login_id().as_deref() == Some(verified.id())) {
                    self.sessions.lock().unwrap().remove(&session_id);
                    self.snap.drop_unpaired(slot);
                    return Err(EngineError::msg("This account is already connected."));
                }
                let mut sessions = self.sessions.lock().unwrap();
                if !sessions.contains_key(&session_id) { return Err(EngineError::msg("Login cancelled.")); }
                let id = snap.login(verified, self.rt.handle(), self.paused("snapchat")).map_err(EngineError::msg)?;
                sessions.remove(&session_id);
                drop(sessions);
                self.link_unhost("snapchat");
                self.inbox.emit("accounts", "", "", "snapchat", None);
                Ok(json!({ "session_id": session_id, "network": "snapchat",
                           "step": { "type": "complete", "step_id": "done", "complete": { "user_login_id": id } } }).to_string())
            }
            "discord" => {
                let flow = self.sessions.lock().unwrap().get(&session_id).map(|s| s.flow.clone()).unwrap_or_default();
                let get = |k: &str| input.get(k).cloned().unwrap_or_default();
                let dc = self.dc.slot(slot).ok_or_else(login_gone)?;
                let step = match flow.as_str() {
                    "token" => {
                        let t = get("token");
                        self.rt.block_on(async move { dc.login_token(&t).await })?
                    }
                    "mfa" => {
                        let c = get("code");
                        self.rt.block_on(async move { dc.login_mfa(&c).await })?
                    }
                    "captcha" => {
                        let a = get("discord.captcha");
                        self.rt.block_on(async move { dc.login_captcha(&a).await })?
                    }
                    _ => {
                        let (l, pw) = (get("login"), get("password"));
                        self.rt.block_on(async move { dc.login_password(&l, &pw, None).await })?
                    }
                };
                let step = self.dc_step(&session_id, step)?;
                Ok(json!({ "session_id": session_id, "network": "discord", "step": step }).to_string())
            }
            "telegram" => {
                let flow = self.sessions.lock().unwrap().get(&session_id).map(|s| s.flow.clone()).unwrap_or_default();
                let tg = self.tg.slot(slot).ok_or_else(login_gone)?;
                let step = match flow.as_str() {
                    "phone" => {
                        let phone = international_phone(&input.get("phone_number").cloned().unwrap_or_default());
                        self.rt.block_on(async move { tg.login_phone(&phone).await })?
                    }
                    "code" => {
                        let code = input.get("code").cloned().unwrap_or_default();
                        self.rt.block_on(async move { tg.login_code(&code).await })?
                    }
                    _ => {
                        let pw = input.get("password").cloned().unwrap_or_default();
                        self.rt.block_on(async move { tg.login_password(&pw).await })?
                    }
                };
                let (next, step) = match step {
                    crate::tg::Step::Code => ("code", json!({ "type": "user_input", "step_id": "code",
                        "instructions": "The code Telegram sent you (in the Telegram app, or by SMS).",
                        "user_input": { "fields": [{ "type": "2fa_code", "id": "code", "name": "Code", "backup": true }] } })),
                    crate::tg::Step::Password(hint) => ("password", json!({ "type": "user_input", "step_id": "password",
                        "instructions": if hint.is_empty() { "Your Telegram password (two-step verification).".to_string() } else { format!("Your Telegram password (hint: {hint}).") },
                        "user_input": { "fields": [{ "type": "password", "id": "password", "name": "Password" }] } })),
                    crate::tg::Step::Done => {
                        self.sessions.lock().unwrap().remove(&session_id);
                        let id = self.finish_login("telegram", slot)?;
                        ("", json!({ "type": "complete", "step_id": "done", "complete": { "user_login_id": id } }))
                    }
                };
                if let Some(s) = self.sessions.lock().unwrap().get_mut(&session_id) {
                    s.flow = next.to_string();
                }
                Ok(json!({ "session_id": session_id, "network": "telegram", "step": step }).to_string())
            }
            _ => Err(EngineError::msg("unknown login")),
        }
    }

    /// Waits for the login's next step (a new QR code, or done).
    pub fn wait_login(&self, session_id: String) -> R<String> {
        if self.session(&session_id)? == "discord" {
            let dc = self.dc.slot(self.session_slot(&session_id)).unwrap_or_else(|| self.dc.main());
            let s = self.rt.block_on(async move { dc.login_qr_next().await })?;
            let step = self.dc_step(&session_id, s)?;
            return Ok(json!({ "session_id": session_id, "network": "discord", "step": step }).to_string());
        }
        if self.session(&session_id)? == crate::gm::NET {
            let step = self.gm_step(&session_id)?;
            return Ok(json!({ "session_id": session_id, "network": crate::gm::NET, "step": step }).to_string());
        }
        if self.session(&session_id)? == crate::signal::NET {
            let step = self.sg_step(&session_id)?;
            return Ok(json!({ "session_id": session_id, "network": crate::signal::NET, "step": step }).to_string());
        }
        self.next_login_step(&session_id)
    }

    pub fn cancel_login(&self, session_id: String) {
        self.link_code_over(Some(&session_id));
        let Some(s) = self.sessions.lock().unwrap().remove(&session_id) else { return };
        match s.network.as_str() {
            "whatsapp" => {
                if let Some(wa) = self.wa.slot(s.slot).filter(|w| !w.paired()) {
                    wa.disconnect();
                }
                self.wa.drop_unpaired(s.slot);
            }
            "instagram" => {
                self.ig_logins.lock().unwrap().remove(&session_id);
                self.ig_native_logins.lock().unwrap().remove(&session_id);
                self.ig.drop_unpaired(s.slot)
            }
            "telegram" => self.tg.drop_unpaired(s.slot),
            "snapchat" => self.snap.drop_unpaired(s.slot),
            "discord" => self.dc.drop_unpaired(s.slot),
            "messenger" => self.msgr.drop_unpaired(s.slot),
            "tiktok" => self.tt.drop_unpaired(s.slot),
            "linkedin" => self.li.drop_unpaired(s.slot),
            "slack" => self.sk.drop_unpaired(s.slot),
            "rcs" => {
                if !self.gm.paired() {
                    self.gm.disconnect();
                }
            }
            "signal" => {
                if let Some(sg) = self.sg.slot(s.slot) {
                    sg.cancel_link();
                }
                self.sg.drop_unpaired(s.slot);
            }
            _ => {}
        }
    }

    /// Logs out one account (`login_id`; "" for the first one) and forgets its slot.
    pub fn logout(&self, network: String, login_id: String) -> R<()> {
        use crate::accounts::Account;
        // Logged out on purpose: an account from the paired phone is not taken again.
        let shared = self.link_forget_copied(&network, &login_id);
        // An account no longer here: never the main one in its place.
        let gone = || EngineError::msg("this account isn't here any more");
        let r = match network.as_str() {
            "whatsapp" => {
                let wa = self.wa.known(&login_id).ok_or_else(gone)?;
                let (slot, me) = (wa.slot(), wa.me().unwrap_or_default());
                self.rt.block_on(async move { wa.logout().await });
                self.inbox.delete_account_rooms("whatsapp", &me, slot == 0);
                self.wa.drop_unpaired(slot);
                self.inbox.emit("accounts", "", "", "whatsapp", None);
                Ok(())
            }
            "instagram" => {
                let ig = self.ig.known(&login_id).ok_or_else(gone)?;
                let me = ig.me().unwrap_or_default();
                ig.logout();
                if shared {
                    // The other device's identity goes with its login: another account logged in
                    // here must not come from the same one.
                    self.inbox.set_setting(&ig.skey("native.device"), "");
                }
                self.inbox.delete_account_rooms("instagram", &me, ig.slot() == 0);
                self.ig.drop_unpaired(ig.slot());
                self.inbox.emit("accounts", "", "", "instagram", None);
                Ok(())
            }
            "sms" => {
                self.sms_enable(false);
                Ok(())
            }
            "rcs" => {
                let gm = self.gm.clone();
                self.rt.block_on(async move { gm.logout().await });
                self.inbox.delete_account_rooms(crate::gm::NET, crate::gm::LOGIN, true);
                self.inbox.emit("accounts", "", "", crate::gm::NET, None);
                Ok(())
            }
            "snapchat" => {
                let snap = self.snap.known(&login_id).ok_or_else(gone)?;
                let me = snap.login_id().unwrap_or_default();
                snap.logout(&login_id).map_err(EngineError::msg)?;
                // Its chats go with it, as on the other networks.
                self.inbox.delete_account_rooms("snapchat", &me, snap.slot() == 0);
                self.snap.drop_unpaired(snap.slot());
                self.inbox.emit("accounts", "", "", "snapchat", None);
                Ok(())
            }
            "tiktok" => {
                let tt = self.tt.known(&login_id).ok_or_else(gone)?;
                let (slot, me) = (tt.slot(), tt.me().unwrap_or_default());
                tt.logout();
                self.inbox.delete_account_rooms("tiktok", &me, slot == 0);
                self.tt.drop_unpaired(slot);
                self.inbox.emit("accounts", "", "", "tiktok", None);
                Ok(())
            }
            "slack" => {
                let sk = self.sk.known(&login_id).ok_or_else(gone)?;
                let (slot, me) = (sk.slot(), sk.me().unwrap_or_default());
                // A copied session is still the other device's: signing out would end it there.
                if shared {
                    sk.forget_here();
                } else {
                    self.rt.block_on(async move { sk.logout().await });
                }
                self.inbox.delete_account_rooms(crate::slack::NET, &me, slot == 0);
                self.sk.drop_unpaired(slot);
                self.inbox.emit("accounts", "", "", crate::slack::NET, None);
                Ok(())
            }
            "linkedin" => {
                let li = self.li.known(&login_id).ok_or_else(gone)?;
                let (slot, me) = (li.slot(), li.me().unwrap_or_default());
                if shared {
                    li.forget_here();
                } else {
                    self.rt.block_on(async move { li.logout().await });
                }
                self.inbox.delete_account_rooms(crate::linkedin::NET, &me, slot == 0);
                self.li.drop_unpaired(slot);
                self.inbox.emit("accounts", "", "", crate::linkedin::NET, None);
                Ok(())
            }
            "messenger" => {
                let msgr = self.msgr.known(&login_id).ok_or_else(gone)?;
                let (slot, me) = (msgr.slot(), msgr.me().unwrap_or_default());
                self.rt.block_on(async move { msgr.logout().await });
                self.inbox.delete_account_rooms("messenger", &me, slot == 0);
                self.msgr.drop_unpaired(slot);
                self.inbox.emit("accounts", "", "", "messenger", None);
                Ok(())
            }
            "signal" => {
                let sg = self.sg.known(&login_id).ok_or_else(gone)?;
                let (slot, me) = (sg.slot(), sg.me().unwrap_or_default());
                self.rt.block_on(async move { sg.logout().await }).map_err(EngineError::msg)?;
                self.inbox.delete_account_rooms(crate::signal::NET, &me, slot == 0);
                self.sg.drop_unpaired(slot);
                self.inbox.emit("accounts", "", "", crate::signal::NET, None);
                Ok(())
            }
            "discord" => {
                let dc = self.dc.known(&login_id).ok_or_else(gone)?;
                let me = dc.me().unwrap_or_default();
                dc.logout();
                self.inbox.delete_account_rooms("discord", &me, dc.slot() == 0);
                self.dc.drop_unpaired(dc.slot());
                self.inbox.emit("accounts", "", "", "discord", None);
                Ok(())
            }
            "telegram" => {
                let tg = self.tg.known(&login_id).ok_or_else(gone)?;
                let (slot, me) = (tg.slot(), tg.me().unwrap_or_default());
                self.rt.block_on(async move { tg.logout().await })?;
                self.inbox.delete_account_rooms("telegram", &me, slot == 0);
                self.tg.drop_unpaired(slot);
                self.inbox.emit("accounts", "", "", "telegram", None);
                Ok(())
            }
            _ => Err(EngineError::NotYet(format!("logout from {network}"))),
        };
        // Logged out on purpose: no longer the default one (a session that only expired stays it).
        if r.is_ok() && !login_id.is_empty() {
            self.forget_default(&network, &login_id);
            // A public exception belongs to this session. A later private
            // sign-in with the same ID must hide its very first sync.
            let db = self.inbox.db();
            db.execute("DELETE FROM private_account WHERE network=? AND login=? AND hidden=0",
                params![network, login_id])?;
            self.inbox.private.load_accounts(&db)?;
        }
        r
    }

    /// The login ID of a network's default account: the one used when none is named (new
    /// chats, stories, notes, profiles…). "" when the network has no account logged in.
    pub fn default_account(&self, network: String) -> String {
        self.default_login_of(&network).filter(|id| !self.hidden_account(&network, id)).unwrap_or_default()
    }

    /// Snapchat: this device reads the account's chats again when another session (Snapchat
    /// Web, or Mosaik logged in on its own on another device) took the key that reads them.
    /// That other session then can't read them any more.
    pub fn snap_use_here(&self, login_id: String) -> R<()> {
        self.snap_account(&login_id)?.use_here();
        Ok(())
    }

    /// Snapchat's new terms of service that this account has to accept (its login's warning is
    /// "terms"), in Snapchat's own words: `{version, text, link}`, or `{}` when there are none.
    pub fn snap_terms(&self, login_id: String, language: String) -> R<String> {
        let snap = self.snap_account(&login_id)?;
        Ok(self.rt.block_on(snap.terms(&language)).map_err(EngineError::msg)?.to_string())
    }

    /// Accepts those terms with Snapchat for this account: only once the user has read them and
    /// pressed the button that says so. [version] is the one they were shown.
    pub fn snap_accept_terms(&self, login_id: String, version: i64) -> R<()> {
        let snap = self.snap_account(&login_id)?;
        self.rt.block_on(snap.accept_terms(version)).map_err(EngineError::msg)
    }

    /// Makes one of a network's accounts the default one ("" goes back to the first logged in).
    /// Kept in the engine so every app linked to it agrees; while that account is logged out,
    /// the first one logged in stands in.
    pub fn set_default_account(&self, network: String, login_id: String) -> R<()> {
        fn set<T: crate::accounts::Account>(s: &crate::accounts::Slots<T>, login: &str) -> R<()> {
            if !login.is_empty() && !s.paired().iter().any(|a| a.login_id().as_deref() == Some(login)) {
                return Err(EngineError::msg("this account isn't logged in"));
            }
            s.set_default(login);
            Ok(())
        }
        match network.as_str() {
            "whatsapp" => set(&self.wa, &login_id)?,
            "instagram" => set(&self.ig, &login_id)?,
            "telegram" => set(&self.tg, &login_id)?,
            "discord" => set(&self.dc, &login_id)?,
            "snapchat" => set(&self.snap, &login_id)?,
            "tiktok" => set(&self.tt, &login_id)?,
            "linkedin" => set(&self.li, &login_id)?,
            "slack" => set(&self.sk, &login_id)?,
            "messenger" => set(&self.msgr, &login_id)?,
            "signal" => set(&self.sg, &login_id)?,
            _ => return Err(EngineError::NotYet(format!("several accounts on {network}"))),
        }
        self.inbox.emit("accounts", "", "", &network, None);
        Ok(())
    }

    pub fn set_network_paused(&self, network: String, paused: bool) -> R<()> {
        let mut list: Vec<String> = self.inbox.setting("paused").map(|s| tags_of(&s)).unwrap_or_default();
        list.retain(|n| n != &network);
        if paused {
            list.push(network.clone());
        }
        self.inbox.set_setting("paused", &json!(list).to_string());
        if paused {
            match network.as_str() {
                "whatsapp" => self.wa.all().iter().for_each(|a| a.disconnect()),
                "instagram" => self.ig.all().iter().for_each(|a| a.disconnect()),
                "telegram" => self.tg.all().iter().for_each(|a| a.disconnect()),
                "discord" => self.dc.all().iter().for_each(|a| a.disconnect()),
                "snapchat" => self.snap.all().iter().for_each(|a| a.disconnect()),
                "tiktok" => self.tt.all().iter().for_each(|a| a.disconnect()),
                "linkedin" => self.li.all().iter().for_each(|a| a.disconnect()),
                "slack" => self.sk.all().iter().for_each(|a| a.disconnect()),
                "messenger" => self.msgr.all().iter().for_each(|a| a.disconnect()),
                "signal" => self.sg.all().iter().for_each(|a| a.disconnect()),
                _ => {}
            }
        } else {
            self.start()?;
        }
        self.inbox.emit("accounts", "", "", &network, None);
        Ok(())
    }

    // ---- Inbox ----

    pub fn list_rooms(&self, network: String, limit: i64, archived: bool) -> R<String> {
        self.rooms_json(&network, limit, Some(archived), "")
    }

    /// One chat, as `list_rooms` gives it (archived or not): an empty object when unknown (or
    /// in the private space while it's closed).
    pub fn get_room(&self, room_id: String) -> R<String> {
        if self.inbox.private.hidden(&room_id) {
            return Ok("{}".into());
        }
        let private = self.inbox.private.has(&room_id);
        let list: Value = serde_json::from_str(&self.rooms_json_in("", 1, None, &room_id, private)?).unwrap_or(Value::Null);
        Ok(list.get(0).cloned().unwrap_or(json!({})).to_string())
    }
}

impl Engine {
    /// The first message the user hasn't read in a chat: in a Discord server channel, after
    /// Discord's read state; elsewhere, after what was read here, when some is unread.
    fn first_unread(&self, room: &str, network: &str, unread: i64) -> Option<String> {
        let (_, _, portal) = self.inbox.portal(room)?;
        if network == "discord"
            && let Some(marker) = self.dc_of(room).read_marker(&portal) {
                return self
                    .inbox
                    .db()
                    .query_row(
                        "SELECT m.event_id FROM rs_message m JOIN event e ON e.event_id=m.event_id
                         WHERE m.room_id=?1 AND e.sender<>?3 AND m.remote_id GLOB '[0-9]*' AND CAST(m.remote_id AS INTEGER)>?2
                         ORDER BY CAST(m.remote_id AS INTEGER) LIMIT 1",
                        params![room, marker as i64, ME],
                        |r| r.get(0),
                    )
                    .ok();
            }
        if network == crate::slack::NET
            && let Some(marker) = self.sk_of(room).read_marker(&portal)
        {
            return self
                .inbox
                .db()
                .query_row(
                    "SELECT event_id FROM event WHERE room_id=?1 AND sender<>?3 AND state_key IS NULL AND redacted=0 AND ts>?2 ORDER BY ts LIMIT 1",
                    params![room, marker, ME],
                    |r| r.get(0),
                )
                .ok();
        }
        if unread <= 0 {
            return None;
        }
        self.inbox
            .db()
            .query_row(
                "SELECT event_id FROM event WHERE room_id=?1 AND sender<>?2 AND state_key IS NULL AND type='m.room.message'
                   AND ts>(SELECT read_upto_ts FROM room WHERE room_id=?1) ORDER BY ts LIMIT 1",
                params![room, ME],
                |r| r.get(0),
            )
            .ok()
    }

    /// Chats as the app lists them. Archived ones are told apart (and pinned ones put first)
    /// before the limit, so none is left out by it.
    fn rooms_json(&self, network: &str, limit: i64, archived: Option<bool>, room: &str) -> R<String> {
        self.rooms_json_in(network, limit, archived, room, false)
    }

    /// The chats of the inbox, or (`private`) those of the private space only.
    pub(crate) fn rooms_json_in(&self, network: &str, limit: i64, archived: Option<bool>, room: &str, private: bool) -> R<String> {
        let limit = if matches!(network, "discord" | "slack") {
            limit.max(20000)
        } else if limit <= 0 {
            200
        } else {
            limit
        };
        let plus = crate::premium::plus(&self.dir);
        let db = self.inbox.db();
        // WhatsApp communities: each group's community ("<JID>|<role>") and the communities'
        // own rooms (by JID: room, name, picture), which head their groups in the list.
        let mut wa_links: std::collections::HashMap<String, (String, String)> = std::collections::HashMap::new();
        let mut wa_communities: std::collections::HashMap<String, (String, String, String)> = std::collections::HashMap::new();
        if network.is_empty() || network == "whatsapp" {
            if let Ok(mut q) = db.prepare("SELECT substr(key, 14), value FROM setting WHERE key LIKE 'wa.community.%'") {
                for (room, v) in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.flatten() {
                    let (jid, role) = v.split_once('|').unwrap_or((v.as_str(), ""));
                    wa_links.insert(room, (jid.to_string(), role.to_string()));
                }
            }
            if !wa_links.is_empty()
                && let Ok(mut q) = db.prepare("SELECT portal_id, room_id, name, avatar FROM room WHERE network='whatsapp' AND kind='community'") {
                    for (jid, id, name, avatar) in q
                        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))?
                        .flatten()
                    {
                        wa_communities.insert(jid, (id, name, avatar));
                    }
                }
        }
        // Telegram forums (room: name, picture): the group heads its topics' chats in the list.
        let tg_forums = crate::engine_tg::forums(&db, &network);
        // The optional filters below otherwise scan every room on each chat open.
        let single = if room.is_empty() { "" } else { "AND r.room_id = ?3" };
        let mut st = db.prepare(&format!(
            "SELECT r.room_id, r.network, r.name, r.avatar, r.is_dm, r.last_ts, r.unread, r.marked_unread, r.muted_until, r.tags,
                    COALESCE(ev.content, ''), COALESCE(ev.sender, ''), COALESCE(ev.redacted, 0), r.login_id,
                    r.server, r.parent, r.mentions, COALESCE(ev.ts, 0), r.portal_id, COALESCE(ev.status, ''), r.is_request,
                    (r.network = 'telegram' AND COALESCE((SELECT value FROM setting WHERE key = 'tg.broadcast.' || r.room_id), CASE WHEN CAST(r.portal_id AS INTEGER) < -1000000000000 THEN '1' ELSE '0' END) = '1'),
                    EXISTS (SELECT 1 FROM setting WHERE key = 'ghost.unsent.' || r.room_id),
                    EXISTS (SELECT 1 FROM chat_setting WHERE room_id = r.room_id AND key = 'ghost_read' AND value = 1)
             FROM room r LEFT JOIN event ev ON ev.event_id = r.last_event
             WHERE r.kind = 'chat' {single} AND (?1 = '' OR r.network = ?1)
               AND (?3 = '' AND (r.last_ts > 0 OR ((?1 IN ('discord', 'slack') OR ?7) AND (r.server <> '' OR r.is_request <> 0)) OR (r.server <> '' AND r.last_event <> '')
                                 -- A chat of the phone's list before its first message here (Signal).
                                 OR EXISTS (SELECT 1 FROM setting WHERE key = 'listed.' || r.room_id)) OR r.room_id = ?3)
               AND (?7 OR ?3 <> '' OR ?1 <> '' OR ?4 = 1 OR (r.server = '' AND NOT (r.network = 'telegram' AND COALESCE((SELECT value FROM setting WHERE key = 'tg.broadcast.' || r.room_id), CASE WHEN CAST(r.portal_id AS INTEGER) < -1000000000000 THEN '1' ELSE '0' END) = '1')) OR r.mentions > 0)
               AND (?4 < 0 OR EXISTS (SELECT 1 FROM json_each(CASE WHEN json_valid(r.tags) THEN r.tags ELSE '[]' END) WHERE value = ?5) = ?4)
               AND EXISTS (SELECT 1 FROM private_room p WHERE p.room_id = r.room_id) = ?7
             ORDER BY EXISTS (SELECT 1 FROM json_each(CASE WHEN json_valid(r.tags) THEN r.tags ELSE '[]' END) WHERE value = ?6) DESC, r.last_ts DESC,
                      CASE WHEN r.last_ts = 0 THEN CAST(COALESCE((SELECT value FROM setting WHERE key = 'listed.' || r.room_id), '') AS INTEGER) ELSE 0 END
             LIMIT ?2",
        ))?;
        let now = now_ms();
        let mut pinned = vec![];
        let mut rest = vec![];
        let want_archived: i64 = match archived { None => -1, Some(true) => 1, Some(false) => 0 };
        let rows = st.query_map(params![network, limit, room, want_archived, TAG_ARCHIVED, TAG_FAVOURITE, private], |r| {
            Ok((
                r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, bool>(4)?,
                r.get::<_, i64>(5)?, r.get::<_, i64>(6)?, r.get::<_, bool>(7)?, r.get::<_, i64>(8)?, r.get::<_, String>(9)?,
                r.get::<_, String>(10)?, r.get::<_, String>(11)?, r.get::<_, bool>(12)?, r.get::<_, String>(13)?,
                (r.get::<_, String>(14)?, r.get::<_, String>(15)?, r.get::<_, i64>(16)?, r.get::<_, i64>(17)?, r.get::<_, String>(18)?),
                (r.get::<_, String>(19)?, r.get::<_, i64>(20)? != 0, r.get::<_, i64>(21)? != 0, r.get::<_, i64>(22)? != 0, r.get::<_, i64>(23)? != 0),
            ))
        })?;
        // By chat ID: looked up for each chat below (a list scanned per chat was quadratic,
        // with 2000 Discord channels).
        let mut senders: std::collections::HashMap<String, (String, bool)> = std::collections::HashMap::new();
        // Previews with mentions: names put in once the database is free (`render_mentions` reads it).
        let mut mentioned: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for row in rows {
            let (id, net, name, avatar, is_dm, last_ts, unread, marked, muted_until, tags, content, sender, redacted, login, (server, server_id, mentions, shown_ts, portal), (status, is_request, broadcast, read_here_only, room_ghost)) = row?;
            let tag_list = tags_of(&tags);
            let is_archived = tag_list.iter().any(|t| t == TAG_ARCHIVED);
            let is_pinned = tag_list.iter().any(|t| t == TAG_FAVOURITE);
            let mut o = json!({
                "id": id, "network": net, "name": name, "is_dm": is_dm, "last_ts": last_ts, "unread": unread,
                "marked_unread": marked, "muted": muted_until < 0 || muted_until > now, "tags": tag_list,
                "pinned": is_pinned, "archived": is_archived, "preview_mine": sender == ME,
                "request": is_request,
                // The account the chat is on (several accounts on one network).
                "login_id": login,
                // Read here in ghost mode: the others still see it unread.
                "read_here_only": read_here_only,
                // The chat's own ghost mode (apart from the app's).
                "ghost": room_ghost && plus,
            });
            if private && self.hidden_account(&net, &login) {
                o["private_account"] = json!(true);
            }
            if !server.is_empty() {
                // A server's channel (Discord, a Slack workspace): listed under its server, ordered by what
                // concerns the user, showing its last message's time.
                o["server"] = json!(server);
                o["server_id"] = json!(server_id);
                o["mention_unread"] = json!(mentions);
                o["community"] = json!(server);
                o["community_id"] = json!(format!("{net}:{server_id}"));
                o["community_avatar"] = json!(avatar);
                o["last_ts"] = json!(last_ts.max(shown_ts));
                o["portal"] = json!(portal);
            } else if broadcast {
                // Telegram broadcast channels & supergroup communities: stay out of "All" unless mentioned.
                o["is_community"] = json!(true);
                o["mention_unread"] = json!(mentions);
            } else if net == crate::tg::NET
                && let Some(forum) = crate::engine_tg::forum_of(&tg_forums, &id, &server_id) {
                // A Telegram forum's topic (or its General chat): listed under the forum.
                forum.place(&mut o);
            } else if let Some((jid, role)) = wa_links.get(&id) {
                // A WhatsApp community's group: listed under its community, as WhatsApp does.
                let (cid, cname, cavatar) = wa_communities.get(jid).cloned().unwrap_or_else(|| (format!("whatsapp:{jid}"), String::new(), String::new()));
                o["community"] = json!(cname);
                o["community_id"] = json!(cid);
                o["community_avatar"] = json!(cavatar);
                if !role.is_empty() {
                    o["community_role"] = json!(role);
                }
            }
            if !avatar.is_empty() {
                o["avatar"] = json!(avatar);
            }
            // Where the user's own last message stands: "pending", "sent" or "failed".
            if sender == ME && !status.is_empty() {
                o["preview_status"] = json!(status);
            }
            if !content.is_empty() {
                let (preview, said) = preview_of(&content, redacted);
                o["preview"] = json!(preview);
                if let Some(said) = said {
                    o["preview_i18n"] = said;
                }
                if !redacted && (content.contains("com.omnichat.mentions") || content.contains(crate::names::NOTICE)) {
                    mentioned.insert(id.clone(), content.clone());
                }
            }
            senders.insert(id.clone(), (sender, is_dm));
            if is_pinned { pinned.push(o) } else { rest.push(o) }
        }
        drop(st);
        drop(db);
        pinned.extend(rest);
        // One chat, as it opens: where its unread messages start, to show from there.
        if !room.is_empty()
            && let Some(o) = pinned.first_mut()
                && let Some(first) = self.first_unread(room, o["network"].as_str().unwrap_or_default(), o["unread"].as_i64().unwrap_or(0)) {
                    o["first_unread"] = json!(first);
                }
        // One chat: whether its very first message is here (the network said there is nothing
        // older), so the chat can show where it starts instead of an empty space above it.
        if !room.is_empty()
            && let Some(o) = pinned.first_mut() {
                let key = match o["network"].as_str().unwrap_or_default() {
                    "discord" => "dc",
                    "telegram" => "tg",
                    "instagram" => "ig",
                    "messenger" => "msgr",
                    "tiktok" => "tt",
                    "linkedin" => "li",
                    "slack" => "slack",
                    _ => "",
                };
                // Messenger keeps it with the chat's account ("msgr#2.older.…").
                let setting = if key == "msgr" { self.msgr_of(room).key(&format!("older.{room}")) } else { format!("{key}.older.{room}") };
                if !key.is_empty() && self.inbox.setting(&setting).is_some_and(|c| c.is_empty() || c == "end") {
                    o["history_start"] = json!(true);
                }
            }
        for o in pinned.iter_mut() {
            let id = o["id"].as_str().unwrap_or_default().to_string();
            // A server's channel: where it sits in its server's list (from the connected account,
            // or the demo's own).
            if let Some(portal) = o.as_object_mut().and_then(|x| x.remove("portal")).and_then(|p| p.as_str().map(String::from))
                && let Some(meta) = (if o["network"] == crate::slack::NET { self.sk_of(&id).channel_meta(&portal) } else { self.dc_of(&id).channel_meta(&portal) })
                    .or_else(|| self.inbox.setting(&format!("demo.meta.{id}")).and_then(|m| serde_json::from_str(&m).ok()))
                    .and_then(|m: Value| m.as_object().cloned()) {
                    for (k, v) in meta {
                        o[k.as_str()] = v;
                    }
                }
            if let Some(content) = mentioned.get(&id)
                && let Ok(mut c) = serde_json::from_str::<Value>(content) {
                    self.render_mentions(&id, &mut c);
                    let (preview, said) = preview_of(&c.to_string(), false);
                    o["preview"] = json!(preview);
                    if let Some(said) = said {
                        o["preview_i18n"] = said;
                    }
                    // A system line: what the app needs to write it as the chat shows it.
                    if c.get(crate::names::NOTICE).is_some() {
                        self.notice_names(&id, &mut c);
                        o["preview_notice"] = c[crate::names::NOTICE].clone();
                    }
                }
            if o["network"].as_str() == Some("snapchat") {
                // Snapchat's list line: Snaps not opened yet (each one is opened on its own, the
                // oldest first) and, apart, chats not read yet.
                let db = self.inbox.db();
                let (snaps, audio): (i64, bool) = db
                    .query_row(
                        "SELECT COUNT(*), COALESCE((SELECT instr(e2.content, '\"has_audio\":true') > 0 FROM event e2
                            WHERE e2.room_id=?1 AND e2.sender<>?2 AND e2.content LIKE '%\"com.omnichat.view_once\":\"replayed\"%'
                              AND e2.content NOT LIKE '%\"opened\":true%' AND e2.content LIKE '%\"url\":%' AND e2.redacted=0
                              AND e2.event_id NOT IN (SELECT event_id FROM hidden) ORDER BY e2.ts ASC LIMIT 1), 0)
                         FROM event e WHERE e.room_id=?1 AND e.sender<>?2 AND e.content LIKE '%\"com.omnichat.view_once\":\"replayed\"%'
                           AND e.content NOT LIKE '%\"opened\":true%' AND e.content LIKE '%\"url\":%' AND e.redacted=0
                           AND e.event_id NOT IN (SELECT event_id FROM hidden)",
                        params![id, ME],
                        |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
                    )
                    .unwrap_or((0, false));
                let phone: i64 = db
                    .query_row(
                        "SELECT COUNT(*) FROM event WHERE room_id=?1 AND sender<>?2 AND content LIKE '%\"com.omnichat.view_once\":\"phone_only\"%'
                           AND content NOT LIKE '%\"opened\":true%' AND redacted=0 AND event_id NOT IN (SELECT event_id FROM hidden)",
                        params![id, ME],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let chats: i64 = db
                    .query_row(
                        "SELECT COUNT(*) FROM event e JOIN room r ON r.room_id=e.room_id WHERE e.room_id=?1 AND e.sender<>?2
                           AND e.type='m.room.message' AND e.redacted=0 AND e.ts > r.read_upto_ts
                           AND e.content NOT LIKE '%com.omnichat.view_once%'
                           AND COALESCE(json_extract(e.content, '$.\"com.omnichat.snap\".kind'), '') NOT IN ('photo', 'video', 'encrypted')
                           AND e.content NOT LIKE '%\"msgtype\":\"m.notice\"%'
                           AND e.event_id NOT IN (SELECT event_id FROM hidden)",
                        params![id, ME],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                // The latest thing in the chat is a Snap (sent or received, opened or not), or a
                // notice about one: with Snaps hidden from "All", such a chat stays in Snapchat's tab.
                let last_is_snap: bool = db
                    .query_row(
                        "SELECT content LIKE '%com.omnichat.view_once%' OR content LIKE '%a Snap!%' OR content LIKE '%\"kind\":\"snap%'
                                OR COALESCE(json_extract(content, '$.\"com.omnichat.snap\".kind'), '') IN ('photo', 'video', 'encrypted')
                         FROM event WHERE event_id = (SELECT last_event FROM room WHERE room_id=?1)",
                        params![id],
                        |r| r.get(0),
                    )
                    .unwrap_or(false);
                // Whether the chat holds anything but Snaps and notices about them (a text, a
                // photo or voice note sent in chat, a call): with Snaps hidden from "All", a
                // chat with nothing else stays in Snapchat's tab, and one with a chat shows there
                // as any other, at its time.
                let has_chat: bool = db
                    .query_row(
                        "SELECT EXISTS (SELECT 1 FROM event WHERE room_id=?1 AND state_key IS NULL AND type='m.room.message' AND redacted=0
                           AND NOT (content LIKE '%com.omnichat.view_once%' OR content LIKE '%a Snap!%' OR content LIKE '%\"kind\":\"snap%'
                                    OR COALESCE(json_extract(content, '$.\"com.omnichat.snap\".kind'), '') IN ('photo', 'video', 'encrypted'))
                           AND event_id NOT IN (SELECT event_id FROM hidden))",
                        params![id],
                        |r| r.get(0),
                    )
                    .unwrap_or(true);
                // When the last chat was: a chat quiet for days but for Snaps leaves "All".
                let last_chat_ts: i64 = db
                    .query_row(
                        "SELECT COALESCE(MAX(ts), 0) FROM event WHERE room_id=?1 AND state_key IS NULL AND type='m.room.message' AND redacted=0
                           AND NOT (content LIKE '%com.omnichat.view_once%'
                                    OR COALESCE(json_extract(content, '$.\"com.omnichat.snap\".kind'), '') IN ('photo', 'video', 'encrypted')
                                    OR (COALESCE(json_extract(content, '$.msgtype'), '') = 'm.notice' AND content NOT LIKE '% call%'))
                           AND event_id NOT IN (SELECT event_id FROM hidden)",
                        params![id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                o["last_chat_ts"] = json!(last_chat_ts);
                o["last_is_snap"] = json!(last_is_snap);
                o["has_chat"] = json!(has_chat);
                o["snaps_new"] = json!(snaps);
                o["snap_audio"] = json!(audio);
                o["snaps_phone"] = json!(phone);
                o["chats_new"] = json!(chats);
            }
            // A chat named by an ID (an older version, a network that gave no name): its person's
            // name instead, as everywhere (names.rs).
            if let Some(n) = self.shown_room_name(&id, o["name"].as_str().unwrap_or_default(), o["network"].as_str().unwrap_or_default(), o["is_dm"] == true) {
                o["name"] = json!(n);
            }
            if let Some((sender, is_dm)) = senders.get(&id) {
                if o.get("preview").is_some() && sender != ME && !is_dm {
                    o["preview_from"] = json!(self.display_name(&id, sender));
                }
                if sender == ME {
                    let ts = o["last_ts"].as_i64().unwrap_or(0);
                    if ts > 0 && self.read_upto(&id) >= ts {
                        o["preview_read"] = json!(true);
                    }
                }
            }
        }
        Ok(Value::Array(pinned).to_string())
    }
}

#[uniffi::export]
impl Engine {
    /// A sent message's info: when each person received and read it (WhatsApp), as
    /// `{sent, receipts: [{user_id, name, kind, ts}]}`.
    pub fn message_info(&self, room_id: String, event_id: String) -> R<String> {
        self.private_guard(&room_id)?;
        let in_room: String = self.inbox.db().query_row("SELECT room_id FROM event WHERE event_id=?", [&event_id], |r| r.get(0)).unwrap_or_default();
        self.private_guard(&in_room)?;
        let db = self.inbox.db();
        let sent: i64 = db.query_row("SELECT ts FROM event WHERE event_id=?", [&event_id], |r| r.get(0)).unwrap_or(0);
        let mut st = db.prepare(
            "SELECT r.user_id, r.kind, r.ts, COALESCE(NULLIF(m.displayname, ''), p.displayname, '')
             FROM msg_receipt r LEFT JOIN member m ON m.room_id=?1 AND m.user_id=r.user_id LEFT JOIN profile p ON p.user_id=r.user_id
             WHERE r.event_id=?2 ORDER BY r.ts",
        )?;
        let list: Vec<Value> = st
            .query_map(rusqlite::params![room_id, event_id], |r| {
                Ok(json!({ "user_id": r.get::<_, String>(0)?, "kind": r.get::<_, String>(1)?, "ts": r.get::<_, i64>(2)?, "name": r.get::<_, String>(3)? }))
            })?
            .flatten()
            .collect();
        drop(st);
        drop(db);
        // Names as everywhere else (names.rs): never an ID.
        let mut list = list;
        for r in list.iter_mut() {
            let uid = r["user_id"].as_str().unwrap_or_default().to_string();
            r["name"] = json!(self.display_name(&room_id, &uid));
        }
        Ok(json!({ "sent": sent, "receipts": list }).to_string())
    }

    /// A TikTok video to play in the app (JSON: url, cover, w, h, desc, author, username,
    /// avatar, likes, comments, and the cookie its link wants), read from its public page.
    pub fn tiktok_video(&self, item_id: String) -> R<String> {
        let tt = self.tt_social();
        let v = self.rt.block_on(async move { tt.video_info(&item_id).await }).map_err(|e| EngineError::msg(e.to_string()))?;
        Ok(v.to_string())
    }
}

#[uniffi::export]
impl Engine {
    /// Asks the network for the messages before the oldest one kept here (a page, in the
    /// background: they arrive as the chat's changes). Whether this network can.
    pub fn request_history(&self, room_id: String) -> R<String> {
        self.private_guard(&room_id)?;
        let (network, _, _) = self.inbox.portal(&room_id).ok_or_else(|| EngineError::msg("unknown chat"))?;
        let asked = self.ask_older(&room_id);
        Ok(json!({ "network": network, "asked": asked, "note": if asked { "Older messages arrive in the background (WhatsApp asks the phone, which must be online): read the chat again in a few seconds." } else { "This network keeps no older messages to ask for." } }).to_string())
    }

    /// The network's "load older" for a chat; false when it has none.
    pub(crate) fn ask_older(&self, room_id: &str) -> bool {
        let Some((network, _, portal)) = self.inbox.portal(room_id) else { return false };
        let _rt = self.rt.enter();
        match network.as_str() {
            "instagram" => self.ig_of(room_id).want_older(room_id),
            "telegram" => self.tg_of(room_id).want_older(room_id),
            "discord" => self.dc_of(room_id).want_older(room_id),
            "whatsapp" => self.wa_of(room_id).want_older(room_id),
            "snapchat" => self.snap_of(room_id).want_older(room_id, &portal),
            "messenger" => self.msgr_of(room_id).want_older(room_id, &portal),
            "tiktok" => self.tt_of(room_id).want_older(room_id, &portal),
            "linkedin" => self.li_of(room_id).want_older(room_id, &portal),
            "slack" => self.sk_of(room_id).want_older(room_id, &portal),
            crate::gm::NET => self.gm_want_older(room_id),
            _ => return false,
        }
        true
    }

    pub fn timeline(&self, room_id: String, before_ts: i64, limit: i64) -> R<String> {
        self.timeline_rows(room_id, before_ts, limit, None)
    }

    /// These messages of a chat (`event_ids_json`: a list of event IDs), as `timeline` gives them
    /// and whatever came after them, oldest first; those unknown or hidden here are left out.
    /// Asks nothing of the network.
    pub fn messages_of(&self, room_id: String, event_ids_json: String) -> R<String> {
        let ids: Vec<String> = serde_json::from_str(&event_ids_json).map_err(|e| EngineError::msg(e.to_string()))?;
        if ids.is_empty() {
            return Ok("[]".into());
        }
        self.timeline_rows(room_id, 0, ids.len() as i64, Some(&ids))
    }

    pub fn room_info(&self, room_id: String) -> R<String> {
        self.private_guard(&room_id)?;
        let db = self.inbox.db();
        let (id, network, name, topic, avatar, is_dm, muted_until): (String, String, String, String, String, bool, i64) = db.query_row(
            "SELECT room_id, network, name, topic, avatar, is_dm, muted_until FROM room WHERE room_id=?",
            [&room_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )?;
        let mut st = db.prepare(
            "SELECT m.user_id, COALESCE(NULLIF(m.displayname, ''), p.displayname, ''), COALESCE(NULLIF(m.avatar, ''), p.avatar, ''), m.membership,
                    COALESCE(json_extract(p.extra, '$.username'), '')
             FROM member m LEFT JOIN profile p ON p.user_id = m.user_id WHERE m.room_id=?",
        )?;
        let members: Vec<Value> = st
            .query_map([&room_id], |r| {
                let uid: String = r.get(0)?;
                // Instagram members carry their username, which opens their profile in the app.
                let username: String = r.get(4)?;
                // TikTok's too (its profile page in the app).
                let ident = remote_identifier(&uid).or_else(|| (matches!(network.as_str(), "instagram" | "tiktok") && !username.is_empty()).then(|| format!("{network}:{username}")));
                Ok(json!({ "user_id": uid, "name": r.get::<_, String>(1)?, "avatar": r.get::<_, String>(2)?, "membership": r.get::<_, String>(3)?,
                           "me": uid == ME, "identifiers": ident.map(|i| vec![i]).unwrap_or_default() }))
            })?
            .collect::<Result<_, _>>()?;
        // The inbox's own calls below take the database again: let it go first.
        drop(st);
        drop(db);
        // Names as everywhere else (names.rs): never an ID; unknown ones asked for.
        let mut members = members;
        for m in members.iter_mut().filter(|m| m["me"] != true) {
            let uid = m["user_id"].as_str().unwrap_or_default().to_string();
            match self.inbox.known_name(&room_id, &uid) {
                Some(n) => m["name"] = json!(n),
                None => {
                    self.want_name(&room_id, &uid);
                    m["name"] = json!(self.inbox.unknown_name());
                    m["unnamed"] = json!(true);
                }
            }
        }
        let now = now_ms();
        let other = if is_dm { members.iter().find(|m| m["user_id"] != ME).cloned() } else { None };
        let mut o = json!({
            "id": id, "network": network, "name": name, "is_dm": is_dm, "muted": muted_until < 0 || muted_until > now,
            "members": members, "caps": room_caps(&network, is_dm),
        });
        if network == "whatsapp" && !is_dm {
            self.wa_community_info(&id, &mut o);
        }
        // Messenger: what a chat allows depends on whether it is end-to-end encrypted.
        if network == crate::messenger::NET
            && let Some(portal) = self.msgr_portal(&id)
        {
            merge_caps(&mut o["caps"], self.msgr_of(&id).room_caps(&portal, is_dm));
        }
        // LinkedIn: what the chat has turned off (reactions, edits…).
        if network == crate::linkedin::NET
            && let Some((_, _, portal)) = self.inbox.portal(&id)
        {
            merge_caps(&mut o["caps"], self.li_of(&id).room_caps(&portal));
        }
        // Slack: an archived channel is only read; a direct message has no name nor new members.
        if network == crate::slack::NET
            && let Some((_, _, portal)) = self.inbox.portal(&id)
        {
            merge_caps(&mut o["caps"], self.sk_of(&id).room_caps(&portal));
        }
        // Telegram: what a group, a forum topic or a private chat offers; a group's details.
        if network == crate::tg::NET
            && let Some(portal) = self.tg_portal(&id) {
                self.tg_room_info(&id, &portal, is_dm, &mut o);
                self.tg_opened(&id);
            }
        // Signal: what a chat offers, its timer of disappearing messages (engine_sg.rs); a group's
        // chat then narrows it by our role in the group (engine_signal.rs).
        self.sg_room_info(&id, is_dm, &mut o);
        if network == crate::signal::NET && !is_dm {
            self.sg_group_room_info(&id, &mut o);
        }
        if network == "whatsapp" && !is_dm {
            // Members' pictures, for the bubbles of the people who wrote lately (called from the
            // app's thread: the task starts in the engine's runtime).
            let _rt = self.rt.enter();
            self.wa_of(&id).group_pictures(&id);
        }
        // Instagram only syncs a chat's last 20 messages: opened, it gets more (once per run).
        if network == "instagram" && crate::ig::first_open(&id)
            && let Some((_, _, portal)) = self.inbox.portal(&id) {
                let key = portal.split('|').next().unwrap_or_default().to_string();
                let (ig, room) = (self.ig_of(&room_id), id.clone());
                self.rt.spawn(async move { ig.backfill(&room, &key).await });
            }
        // Snapchat's delta sync only brings recent updates: on first open, load the latest window
        // so older messages, saved Snaps, and voice notes are all present.
        if network == "snapchat"
            && let Some((_, _, portal)) = self.inbox.portal(&id) {
                let _rt = self.rt.enter();
                self.snap_of(&id).fetch_latest(&id, &portal);
            }
        if !topic.is_empty() {
            o["topic"] = json!(topic);
        }
        if !avatar.is_empty() {
            o["avatar"] = json!(avatar);
        }
        if muted_until != 0 {
            o["muted_until"] = json!(muted_until);
        }
        if let Some(other) = other {
            o["other"] = other;
        }
        // Blocked from here (set_blocked): the chat's info offers to unblock.
        if self.inbox.setting(&format!("blocked.{id}")).as_deref() == Some("1") {
            o["blocked"] = json!(true);
        }
        // Instagram logged in as the app: polls in group chats, on the app's own calls.
        if network == crate::ig::NET && o["caps"]["members"] == true && self.ig_of(&id).native_mode() {
            o["caps"]["polls"] = json!(true);
        }
        // Polls: what the network's polls offer (limits, quizzes, emoji…), for the poll dialog.
        if o["caps"]["polls"] == true {
            o["caps"]["poll"] = crate::polls::caps(&network);
            if network == crate::ig::NET {
                self.ig_of(&id).poll_caps(&mut o["caps"]["poll"]);
            }
        }
        Ok(o.to_string())
    }

    pub fn search(&self, query: String, limit: i64) -> R<String> {
        self.search_inbox(query, limit, String::new(), String::new(), false)
    }

    pub fn search_inbox(&self, query: String, limit: i64, network: String, login_id: String, links: bool) -> R<String> {
        let scope = (network.as_str(), login_id.as_str(), links);
        let q = query.trim();
        if q.is_empty() {
            return Ok("[]".into());
        }
        let limit = if limit <= 0 { 50 } else { limit };
        let like = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let db = self.inbox.db();
        let mut hits = vec![];
        if !links {
            let mut st = db.prepare(
                "SELECT room_id, name, network, last_ts FROM room WHERE kind='chat' AND name LIKE ? ESCAPE '\\'
                   AND (?2 = '' OR network = ?2) AND (?3 = '' OR login_id = ?3)
                   AND room_id NOT IN (SELECT room_id FROM private_room) ORDER BY last_ts DESC LIMIT 20",
            )?;
            for r in st.query_map(params![like, network, login_id], |r| Ok(json!({ "room_id": r.get::<_, String>(0)?, "room_name": r.get::<_, String>(1)?, "network": r.get::<_, String>(2)?, "ts": r.get::<_, i64>(3)? })))? {
                hits.push(r?);
            }
        }
        // Messages: through the full-text index (fts.rs), the words found marked in `snippet`.
        // The private space is left out before the limit (fts::search fills the page).
        let found = crate::fts::search(&db, &self.inbox.private, q, "", (0, ""), limit, scope)?;
        drop(db);
        hits.extend(found.into_iter().map(|h| self.hit_json(h)));
        Ok(Value::Array(hits).to_string())
    }

    /// The file of a photo, video, voice note or file when it is already on the phone, "" when
    /// it is not: never downloads (the app decides from it whether to show the media or a
    /// tap-to-download place, per its automatic download settings).
    pub fn media_cached(&self, uri: String) -> String {
        if uri.is_empty() {
            return String::new();
        }
        if uri.starts_with("https://") {
            let file = remote_cache_file(&self.dir, &uri);
            return if file.metadata().is_ok_and(|m| m.len() > 0) { file.to_string_lossy().to_string() } else { String::new() };
        }
        self.inbox.media_file(&uri).unwrap_or_default()
    }

    /// The file of a photo, video or voice note, downloaded on first use.
    pub fn media_path(&self, uri: String) -> R<String> {
        // Pictures and videos of Instagram's CDN, kept once in the cache (not in the database,
        // whose lock the syncs hold for long stretches).
        if uri.starts_with("https://") {
            return self.remote_media(&uri);
        }
        if let Some(p) = self.inbox.media_file(&uri) {
            return Ok(p);
        }
        // One download per file: a Snap fetched ahead (its row, the player) and the same Snap
        // opened meanwhile wait for the same download instead of starting a second one.
        let _one = DownloadOnce::take(&uri);
        if let Some(p) = self.inbox.media_file(&uri) {
            return Ok(p);
        }
        // A computer paired with the phone: media of the chats the phone runs come from it.
        let hosted_room = self.inbox.media_source(&uri).is_none_or(|(room, _)| {
            self.inbox.portal(&room).is_some_and(|p| self.hosted().contains(&p.0) && !self.link_runs(&p.0, &p.1))
        });
        if hosted_room && let Some(r) = self.link_media_path(&uri) {
            return r;
        }
        let Some((room, source)) = self.inbox.media_source(&uri) else { return Err(EngineError::msg("media not found")) };
        let network = self.inbox.portal(&room).map(|p| p.0).unwrap_or_default();
        // Snapchat stories' media are kept under a room of their own (no chat holds them).
        let network = if room == crate::engine_snap_story::STORY_ROOM { "snapchat".to_string() } else { network };
        let mut mime = source["mime"].as_str().unwrap_or_default().to_string();
        let mut name = source["name"].as_str().unwrap_or_default().to_string();
        let data = match network.as_str() {
            "whatsapp" => {
                let wa = self.wa_of(&room);
                let s = source.clone();
                // Its message, to ask the phone for the file again if WhatsApp's servers lost it.
                let message = self.inbox.portal(&room).zip(self.inbox.media_message(&room, &uri)).map(|(p, (id, sender, from_me))| {
                    crate::wa::media_retry::MediaMessage { chat: p.2, id, sender, from_me }
                });
                let u = uri.clone();
                let (data, fresh) = self.rt.block_on(async move { wa.download_or_reupload(&u, &s, message).await })?;
                if let Some(f) = fresh {
                    self.inbox.set_media_source(&uri, &f);
                }
                data
            }
            "telegram" => {
                // Moved into place from the file it was downloaded to (videos can be large).
                let tg = self.tg_of(&room);
                let s = source.clone();
                let tmp = self.rt.block_on(async move { tg.download(&s).await })?;
                let (_, path) = self.inbox.save_media_file(&uri, &tmp, &mime, &name, true).map_err(|e| EngineError::msg(e.to_string()))?;
                return Ok(path);
            }
            "discord" => {
                let dc = self.dc_of(&room);
                let s = source.clone();
                self.rt.block_on(async move { dc.download(&s).await })?
            }
            crate::messenger::NET => {
                let msgr = self.msgr_of(&room);
                let s = source.clone();
                self.rt.block_on(async move { msgr.download(&s).await })?
            }
            crate::linkedin::NET => {
                let li = self.li_of(&room);
                let s = source.clone();
                self.rt.block_on(async move { li.download(&s).await })?
            }
            crate::slack::NET => {
                let sk = self.sk_of(&room);
                let s = source.clone();
                self.rt.block_on(async move { sk.download(&s).await })?
            }
            crate::gm::NET => self.gm_download(&source)?,
            crate::signal::NET => {
                let sg = self.sg_of(&room);
                let s = source.clone();
                self.rt.block_on(async move { sg.download(&s).await }).map_err(EngineError::msg)?
            }
            "snapchat" => {
                // A story's media: fetched by the account that listed it (its browser).
                let story_slot = (room == crate::engine_snap_story::STORY_ROOM).then(|| source["story_slot"].as_u64()).flatten();
                let snap = story_slot.and_then(|n| self.snap.slot(n as u32)).unwrap_or_else(|| self.snap_of(&room));
                let s = source.clone();
                let (bytes, detected_mime, detected_name) =
                    self.rt.block_on(async move { snap.download_bolt(&s).await }).map_err(EngineError::msg)?;
                if !detected_mime.is_empty() {
                    mime = detected_mime;
                }
                if !detected_name.is_empty() {
                    name = detected_name;
                }
                bytes
            }
            _ => return Err(EngineError::msg("media not available")),
        };
        let written = std::time::Instant::now();
        let (_, path) = self.inbox.save_media(&uri, &data, &mime, &name).map_err(|e| EngineError::msg(e.to_string()))?;
        if network == "snapchat" {
            log::info!("snap media: written in {} ms ({} KB)", written.elapsed().as_millis(), data.len() / 1024);
        }
        Ok(path)
    }

    // ---- Sending ----

    pub fn send_text(&self, room_id: String, text: String, reply_to: String) -> R<String> {
        self.send_text_with(room_id, text, reply_to, vec![], Value::Null)
    }

    /// Text whose "@Name" parts mention people (`[{user_id, name}]`, from the chat's members).
    /// On WhatsApp, a mention is written "@<number>" with the person in `mentioned_jid`; the app
    /// shows the name again (`render_mentions`).
    pub fn send_text_mentions(&self, room_id: String, text: String, reply_to: String, mentions_json: String) -> R<String> {
        let (network, _, _) = self.portal(&room_id)?;
        let list: Vec<Value> = serde_json::from_str(&mentions_json).unwrap_or_default();
        if network == "discord" && !list.is_empty() {
            // Discord: "@Name" stays in the message here; it goes out as <@id> (`wire_text`).
            let mut map = serde_json::Map::new();
            for m in &list {
                let (Some(uid), Some(name)) = (m["user_id"].as_str(), m["name"].as_str()) else { continue };
                if crate::dc_guild::id_of_user(uid).is_some() && !name.is_empty() && text.contains(&format!("@{name}")) {
                    map.insert(name.to_string(), json!(uid));
                }
            }
            if !map.is_empty() {
                return self.send_text_with(room_id, text, reply_to, vec![], Value::Object(map));
            }
        }
        if network == crate::signal::NET && !list.is_empty() {
            // Signal: "@Name" stays in the message here; it goes out as a mention (engine_sg.rs).
            return self.sg_send_text_mentions(room_id, text, reply_to, &list);
        }
        if network == crate::linkedin::NET && !list.is_empty() {
            // LinkedIn: "@Name" stays in the message; it goes out as a mention (engine_li.rs).
            return self.li_send_text_mentions(room_id, text, reply_to, &list);
        }
        if network == crate::slack::NET && !list.is_empty() {
            // Slack: "@Name" stays in the message; it goes out as a mention (engine_slack.rs).
            return self.sk_send_text_mentions(room_id, text, reply_to, &list);
        }
        if network == crate::messenger::NET && !list.is_empty() {
            // Messenger: "@Name" stays in the message; it goes out as a mention (engine_msgr.rs).
            return self.msgr_send_text_mentions(room_id, text, reply_to, &list);
        }
        if network != "whatsapp" || list.is_empty() {
            return self.send_text(room_id, text, reply_to);
        }
        let mut wa_text = text.clone();
        let mut jids = vec![];
        let mut map = serde_json::Map::new();
        if list.iter().any(|m| m["user_id"].as_str() == Some("@all")) && text.contains("@all") {
            // Everyone in the group, as WhatsApp's own "@all": each member is mentioned (so each
            // gets the alert), and the message says it is for all.
            let members: Vec<String> = {
                let db = self.inbox.db();
                let mut st = db.prepare("SELECT user_id FROM member WHERE room_id=? AND membership='join' AND user_id<>?")?;
                st.query_map(rusqlite::params![room_id, ME], |r| r.get::<_, String>(0))?.flatten().collect()
            };
            for uid in members {
                if let Some(jid) = crate::wa::jid_of_user(&uid).filter(|j| !jids.contains(j)) {
                    jids.push(jid);
                }
            }
            jids.push("@all".to_string());
        }
        for m in &list {
            let (Some(uid), Some(name)) = (m["user_id"].as_str(), m["name"].as_str()) else { continue };
            let Some(jid) = crate::wa::jid_of_user(uid) else { continue };
            let user = jid.split('@').next().unwrap_or_default().to_string();
            let at = format!("@{name}");
            if !wa_text.contains(&at) {
                continue;
            }
            wa_text = wa_text.replacen(&at, &format!("@{user}"), 1);
            map.insert(user, json!(uid));
            jids.push(jid);
        }
        if jids.is_empty() {
            return self.send_text(room_id, text, reply_to);
        }
        self.send_text_with(room_id, wa_text, reply_to, jids, Value::Object(map))
    }

    /// Sends a failed text again.
    pub fn resend(&self, event_id: String) -> R<()> {
        self.resend_text(&event_id)
    }

    pub fn react(&self, room_id: String, event_id: String, key: String) -> R<String> {
        let (network, _, portal) = self.portal(&room_id)?;
        let Some((_, remote, remote_sender)) = self.inbox.remote_of(&event_id) else { return Err(EngineError::msg("unknown message")) };
        if remote.starts_with("pending-") {
            return Err(EngineError::msg("this message isn't sent yet"));
        }
        if network == "discord" {
            let had: bool = self
                .inbox
                .db()
                .query_row("SELECT EXISTS (SELECT 1 FROM reaction WHERE target=? AND sender=? AND key=?)", params![event_id, ME, key], |r| r.get(0))
                .unwrap_or(false);
            self.inbox.react_emoji(&network, &room_id, &remote, "", true, &key, !had, now_ms());
            let dc = self.dc_of(&room_id);
            let (inbox, net2, room2) = (self.inbox.clone(), network.clone(), room_id.clone());
            self.rt.spawn(async move {
                if let Err(e) = dc.react(&portal, &remote, &key, had).await {
                    log::warn!("discord reaction failed: {e}");
                    // Discord refused it: the reaction goes back to how it was.
                    inbox.react_emoji(&net2, &room2, &remote, "", true, &key, had, now_ms());
                }
            });
            return Ok(String::new());
        }
        if network == crate::slack::NET {
            self.sk_react(&room_id, &event_id, portal, remote, key);
            return Ok(String::new());
        }
        let mine = self.inbox.db().query_row("SELECT sender FROM event WHERE event_id=?", [&event_id], |r| r.get::<_, String>(0)).map(|s| s == ME).unwrap_or(false);
        // Same key again removes it, as the apps do.
        let had: Option<String> = self.inbox.db().query_row("SELECT key FROM reaction WHERE target=? AND sender=?", params![event_id, ME], |r| r.get(0)).optional()?;
        let key = if had.as_deref() == Some(key.as_str()) { String::new() } else { key };
        let old = had.unwrap_or_default();
        self.inbox.react(&network, &room_id, &remote, "", true, &key, now_ms());
        if network == "whatsapp" {
            let wa = self.wa_of(&room_id);
            self.rt.spawn(async move { wa.react(&portal, &remote, &remote_sender, mine, &key).await });
        } else if network == "instagram" {
            let ig = self.ig_of(&room_id);
            self.rt.spawn(async move {
                if let Err(e) = ig.react(&portal, &remote, &key, &old).await {
                    log::warn!("instagram reaction failed: {e}");
                }
            });
        } else if network == "telegram" {
            let tg = self.tg_of(&room_id);
            self.rt.spawn(async move {
                let _ = tg.react(&portal, &remote, &key).await;
            });
        } else if network == crate::messenger::NET {
            let msgr = self.msgr_of(&room_id);
            let (inbox, room2) = (self.inbox.clone(), room_id.clone());
            self.rt.spawn(async move {
                if let Err(e) = msgr.react(&portal, &remote, &remote_sender, mine, &key).await {
                    log::warn!("messenger reaction failed: {e}");
                    // Not sent: the reaction goes back to how it was.
                    inbox.react(crate::messenger::NET, &room2, &remote, "", true, &old, now_ms());
                }
            });
        } else if network == "tiktok" {
            let tt = self.tt_of(&room_id);
            let client: String = self
                .inbox
                .db()
                .query_row("SELECT COALESCE(json_extract(content, '$.\"com.omnichat.tiktok\".client'), '') FROM event WHERE event_id=?", [&event_id], |r| r.get(0))
                .unwrap_or_default();
            let (inbox, room2) = (self.inbox.clone(), room_id.clone());
            self.rt.spawn(async move {
                if let Err(e) = tt.react(&portal, &remote, &client, &key, &old).await {
                    log::warn!("tiktok reaction failed: {e}");
                    inbox.react("tiktok", &room2, &remote, "", true, &old, now_ms());
                }
            });
        } else if network == crate::linkedin::NET {
            self.li_react(&room_id, remote, key, old);
        } else if network == crate::gm::NET {
            self.gm_react(&room_id, remote, key, old);
        } else if network == crate::signal::NET {
            let sg = self.sg_of(&room_id);
            let (inbox, room2) = (self.inbox.clone(), room_id.clone());
            self.rt.spawn(async move {
                let (emoji, remove) = if key.is_empty() { (old.clone(), true) } else { (key, false) };
                if let Err(e) = sg.react(&portal, &remote, &emoji, remove).await {
                    log::warn!("signal reaction failed: {e}");
                    inbox.react(crate::signal::NET, &room2, &remote, "", true, &old, now_ms());
                }
            });
        } else if network == "snapchat"
            && let Some(msg_id) = crate::snap::message_id(&remote) {
                let snap = self.snap_of(&room_id);
                let kind = if key.is_empty() { crate::snap::unreact_kind(&old) } else { crate::snap::react_kind(&key) };
                let (inbox, room2) = (self.inbox.clone(), room_id.clone());
                self.rt.spawn(async move {
                    let done = match kind {
                        Some(kind) => snap.update_message(&portal, msg_id, kind).await,
                        None => Err("not an emoji".into()),
                    };
                    if let Err(e) = done {
                        // Not taken: what Snapchat still has is shown again.
                        log::warn!("snapchat reaction failed: {e}");
                        inbox.react("snapchat", &room2, &remote, "", true, &old, now_ms());
                    }
                });
            }
        Ok(String::new())
    }

    pub fn redact(&self, room_id: String, event_id: String) -> R<()> {
        let (network, _, portal) = self.portal(&room_id)?;
        // A reaction of ours.
        let target: Option<String> = self.inbox.db().query_row("SELECT target FROM reaction WHERE event_id=? AND sender=?", params![event_id, ME], |r| r.get(0)).optional()?;
        if let Some(t) = target {
            let key: String = self.inbox.db().query_row("SELECT key FROM reaction WHERE event_id=?", [&event_id], |r| r.get(0))?;
            return self.react(room_id, t, key).map(|_| ());
        }
        let Some((_, remote, remote_sender)) = self.inbox.remote_of(&event_id) else { return Err(EngineError::msg("unknown message")) };
        if remote.starts_with("pending-") {
            // Never reached the network (failed, or still trying): it only goes away here.
            let db = self.inbox.db();
            db.execute("DELETE FROM rs_message WHERE event_id=?", [&event_id])?;
            db.execute("DELETE FROM event WHERE event_id=?", [&event_id])?;
            db.execute(
                "UPDATE room SET last_event=(SELECT event_id FROM event WHERE room_id=?1 AND state_key IS NULL ORDER BY ts DESC LIMIT 1) WHERE room_id=?1 AND last_event=?2",
                params![room_id, event_id],
            )?;
            drop(db);
            self.inbox.emit("event_update", &room_id, &event_id, "", None);
            self.inbox.emit("room", &room_id, "", "", None);
            return Ok(());
        }
        let mine = self.inbox.db().query_row("SELECT sender FROM event WHERE event_id=?", [&event_id], |r| r.get::<_, String>(0)).map(|s| s == ME).unwrap_or(false);
        if network == "whatsapp" {
            let wa = self.wa_of(&room_id);
            let r2 = remote.clone();
            self.rt.block_on(async move { wa.revoke(&portal, &r2, &remote_sender, mine).await })?;
        } else if network == "instagram" {
            let ig = self.ig_of(&room_id);
            let r2 = remote.clone();
            self.rt.block_on(async move { ig.unsend(&portal, &r2).await })?;
        } else if network == "telegram" {
            let tg = self.tg_of(&room_id);
            let r2 = remote.clone();
            self.rt.block_on(async move { tg.delete(&portal, &r2).await })?;
        } else if network == "discord" {
            let dc = self.dc_of(&room_id);
            let r2 = remote.clone();
            self.rt.block_on(async move { dc.delete(&portal, &r2).await })?;
        } else if network == crate::messenger::NET {
            let msgr = self.msgr_of(&room_id);
            let r2 = remote.clone();
            self.rt.block_on(async move { msgr.revoke(&portal, &r2, &remote_sender, mine).await })?;
        } else if network == "tiktok" {
            // TikTok takes back only one's own messages: someone else's is hidden here only.
            if !mine {
                return self.hide_message(room_id, event_id);
            }
            let tt = self.tt_of(&room_id);
            let r2 = remote.clone();
            self.rt.block_on(async move { tt.recall(&portal, &r2).await })?;
        } else if network == crate::slack::NET {
            // One's own messages: someone else's is hidden here only.
            if !mine {
                return self.hide_message(room_id, event_id);
            }
            let sk = self.sk_of(&room_id);
            let (room, r2) = (room_id.clone(), remote.clone());
            self.rt.block_on(async move { sk.delete(&room, &portal, &r2).await })?;
        } else if network == crate::linkedin::NET {
            // LinkedIn takes back only one's own messages: someone else's is hidden here only.
            if !mine {
                return self.hide_message(room_id, event_id);
            }
            let li = self.li_of(&room_id);
            // An extra attachment ("<urn>/<n>") goes with its message.
            let urn = match remote.rfind(")/") { Some(i) => remote[..=i].to_string(), None => remote.clone() };
            self.rt.block_on(async move { li.recall(&urn).await })?;
        } else if network == crate::signal::NET {
            // Signal deletes one's own messages for everyone, and a group's admins anyone's:
            // otherwise someone else's is hidden here.
            let sg = self.sg_of(&room_id);
            if !mine && !sg.is_group_admin(&portal) {
                return self.hide_message(room_id, event_id);
            }
            let r2 = remote.clone();
            self.rt.block_on(async move { sg.delete(&portal, &r2).await }).map_err(EngineError::msg)?;
        } else if network == "snapchat" {
            // Snapchat deletes only one's own messages: someone else's is hidden here only.
            if !mine {
                return self.hide_message(room_id, event_id);
            }
            if let Some(msg_id) = crate::snap::message_id(&remote) {
                let snap = self.snap_of(&room_id);
                self.rt
                    .block_on(async move { snap.update_message(&portal, msg_id, crate::snap::UpdateKind::Erase).await })
                    .map_err(EngineError::msg)?;
                // A message of several photos goes whole.
                for part in crate::snap::stored_parts(&self.inbox, &room_id, msg_id).iter().filter(|p| **p != remote) {
                    self.inbox.redact(&room_id, part);
                }
            }
        }
        self.inbox.redact(&room_id, &remote);
        Ok(())
    }

    pub fn edit(&self, room_id: String, event_id: String, text: String) -> R<()> {
        let (network, _, portal) = self.portal(&room_id)?;
        let Some((_, remote, _)) = self.inbox.remote_of(&event_id) else { return Err(EngineError::msg("unknown message")) };
        if remote.starts_with("pending-") {
            return Err(EngineError::msg("this message isn't sent yet"));
        }
        // A photo's, video's or file's caption (WhatsApp and Telegram let its sender change it).
        if let Some(kind) = caption_kind(&self.inbox, &event_id) {
            match network.as_str() {
                "whatsapp" => {
                    let wa = self.wa_of(&room_id);
                    let (r2, t2) = (remote.clone(), text.clone());
                    self.rt.block_on(async move { wa.edit_caption(&portal, &r2, kind, &t2).await })?;
                }
                "telegram" => {
                    let tg = self.tg_of(&room_id);
                    let (r2, t2) = (remote.clone(), text.clone());
                    self.rt.block_on(async move { tg.edit(&portal, &r2, &t2).await })?;
                }
                _ => return Err(EngineError::msg("this network doesn't let captions be changed")),
            }
            self.inbox.edit_caption(&room_id, &remote, &text, now_ms());
            return Ok(());
        }
        if network == "whatsapp" {
            let wa = self.wa_of(&room_id);
            let (r2, t2) = (remote.clone(), text.clone());
            self.rt.block_on(async move { wa.edit(&portal, &r2, &t2).await })?;
        } else if network == "instagram" {
            let ig = self.ig_of(&room_id);
            let (r2, t2) = (remote.clone(), text.clone());
            self.rt.block_on(async move { ig.edit(&portal, &r2, &t2).await })?;
        } else if network == "telegram" {
            let tg = self.tg_of(&room_id);
            let (r2, t2) = (remote.clone(), text.clone());
            self.rt.block_on(async move { tg.edit(&portal, &r2, &t2).await })?;
        } else if network == "discord" {
            let dc = self.dc_of(&room_id);
            let (r2, t2) = (remote.clone(), text.clone());
            self.rt.block_on(async move { dc.edit(&portal, &r2, &t2).await })?;
        } else if network == crate::messenger::NET {
            let msgr = self.msgr_of(&room_id);
            let (r2, t2) = (remote.clone(), text.clone());
            self.rt.block_on(async move { msgr.edit(&portal, &r2, &t2).await })?;
        } else if network == crate::linkedin::NET {
            let li = self.li_of(&room_id);
            let (r2, t2) = (remote.clone(), text.clone());
            self.rt.block_on(async move { li.edit(&r2, &t2).await })?;
        } else if network == crate::slack::NET {
            self.sk_edit(&room_id, &event_id, portal, remote.clone(), text.clone())?;
        } else if network == crate::signal::NET {
            let sg = self.sg_of(&room_id);
            let (r2, t2) = (remote.clone(), text.clone());
            self.rt.block_on(async move { sg.edit(&portal, &r2, &t2).await }).map_err(EngineError::msg)?;
        } else {
            // TikTok, Snapchat, SMS: never changed here only (the other person would not see it).
            return Err(EngineError::msg("this network doesn't let messages be changed"));
        }
        self.inbox.edit(&room_id, &remote, json!({ "msgtype": "m.text", "body": text }), now_ms());
        Ok(())
    }

    pub fn mark_read(&self, room_id: String, event_id: String) -> R<()> {
        let _ = event_id;
        self.send_read(&room_id, false)
    }

    /// Tells the network a chat read here in ghost mode (or with read receipts off) is read.
    pub fn mark_read_network(&self, room_id: String) -> R<()> {
        self.send_read(&room_id, true)
    }

    /// The chat watermark targets a visible incoming chat, never a Snap, a notice,
    /// an encrypted placeholder, a local echo or an ID with a numeric prefix.
    fn snap_chat_read_target(&self, room: &str, since: i64) -> R<Option<i64>> {
        let last = self.inbox.db().query_row(
            r#"SELECT MAX(CAST(m.remote_id AS INTEGER))
               FROM rs_message m JOIN event e ON e.event_id=m.event_id AND e.room_id=m.room_id
               WHERE m.room_id=?1 AND e.sender<>?2 AND e.ts>?3 AND e.type='m.room.message'
                 AND e.state_key IS NULL AND e.redacted=0
                 AND NOT EXISTS (SELECT 1 FROM hidden h WHERE h.event_id=e.event_id)
                 AND m.remote_id GLOB '[1-9]*'
                 AND CAST(CAST(m.remote_id AS INTEGER) AS TEXT)=m.remote_id
                 AND json_type(e.content, '$."com.omnichat.view_once"') IS NULL
                 AND COALESCE(json_extract(e.content, '$."com.omnichat.snap".kind'), '') NOT IN ('photo','video','encrypted')
                 AND json_extract(e.content, '$.msgtype') <> 'm.notice'"#,
            params![room, ME, since],
            |r| r.get::<_, Option<i64>>(0),
        )?;
        Ok(last)
    }

    fn send_read(&self, room_id: &str, force: bool) -> R<()> {
        let room_id = room_id.to_string();
        let (network, _, portal) = self.portal(&room_id)?;
        // Read here up to then: only what came after is told to the network (opening a chat
        // already read sends nothing). Forced (read in ghost mode before), all of it.
        let (before, marked, counted): (i64, bool, i64) = self
            .inbox
            .db()
            .query_row("SELECT read_upto_ts, marked_unread, unread FROM room WHERE room_id=?", [&room_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap_or((0, false, 0));
        let since = if marked || force { 0 } else { before };
        // Ghost mode: as if the chat had not been opened, for the others and here too (it
        // stays unread, its badge on). Discord and Slack show no one what is read, so it is read there.
        if !force && network != "discord" && network != crate::slack::NET && self.ghost_in(&room_id, "read") {
            return Ok(());
        }
        self.inbox.read_here(&room_id);
        if marked {
            // WhatsApp: the "unread" mark goes on the phone too, as WhatsApp Web does it.
            self.wa_push(&room_id, crate::wa::ChatSetting::Unread(false));
            self.sg_push(&room_id, crate::engine_sg::SgSetting::Unread(false)); // Signal too
            self.tg_push_unread_mark(&room_id, false); // read-sync: Telegram's mark too
        }
        let _ = self.inbox.db().execute("DELETE FROM setting WHERE key=?", [format!("ghost.unsent.{room_id}")]);
        if network == "discord" {
            // A server channel Discord has unread messages in, even ones not fetched here (a
            // passive server): read up to its last message.
            let dc = self.dc_of(&room_id);
            if let Some(last) = dc.unread_last(&portal) {
                self.rt.spawn(async move { dc.mark_read(&portal, &last).await });
                return Ok(());
            }
        }
        if network == crate::slack::NET {
            // Whatever is new there, fetched here or not; nothing is sent when it is all read.
            self.sk_mark_read(&room_id, portal);
            return Ok(());
        }
        let news: bool = self
            .inbox
            .db()
            .query_row("SELECT EXISTS (SELECT 1 FROM event WHERE room_id=? AND sender<>? AND ts>? AND state_key IS NULL)", params![room_id, ME, since], |r| r.get(0))
            .unwrap_or(true)
            || counted > 0; // read-sync: unread as the network counted it (not all fetched here)
        if !news {
            return Ok(());
        }
        if network == "whatsapp" {
            // The unread messages of others, newest last, as WhatsApp marks them.
            let unread_ids = |since: i64, limit: i64| -> R<Vec<(String, String)>> {
                let db = self.inbox.db();
                let mut st = db.prepare(
                    "SELECT m.remote_id, m.remote_sender FROM rs_message m JOIN event e ON e.event_id = m.event_id
                     WHERE m.room_id=? AND e.sender<>? AND e.ts>? ORDER BY e.ts DESC LIMIT ?",
                )?;
                let v = st.query_map(params![room_id, ME, since, limit], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
                Ok(v)
            };
            let mut ids = unread_ids(since, 20)?;
            if ids.is_empty() && counted > 0 {
                // read-sync: unread by WhatsApp's own count though read here before: the last
                // messages of others, as many as it counts.
                ids = unread_ids(0, counted.clamp(1, 20))?;
            }
            let wa = self.wa_of(&room_id);
            self.rt.spawn(async move { wa.mark_read(&portal, ids).await });
        } else if network == "instagram" {
            let last: String = self
                .inbox
                .db()
                .query_row(
                    "SELECT m.remote_id FROM rs_message m JOIN event e ON e.event_id = m.event_id WHERE m.room_id=? AND e.sender<>? ORDER BY e.ts DESC LIMIT 1",
                    params![room_id, ME],
                    |r| r.get(0),
                )
                .unwrap_or_default();
            let ig = self.ig_of(&room_id);
            self.rt.spawn(async move { ig.mark_read(&portal, &last).await });
        } else if network == "telegram" {
            let tg = self.tg_of(&room_id);
            self.rt.spawn(async move { tg.mark_read(&portal).await });
        } else if network == "discord" {
            let last: String = self
                .inbox
                .db()
                .query_row(
                    "SELECT m.remote_id FROM rs_message m JOIN event e ON e.event_id = m.event_id WHERE m.room_id=? ORDER BY e.ts DESC LIMIT 1",
                    params![room_id],
                    |r| r.get(0),
                )
                .unwrap_or_default();
            if !last.is_empty() {
                let dc = self.dc_of(&room_id);
                self.rt.spawn(async move { dc.mark_read(&portal, &last).await });
            }
        } else if network == crate::signal::NET {
            // Receipts for the unread messages of others, and "read" for the phone.
            let ids: Vec<(String, String)> = {
                let db = self.inbox.db();
                let mut st = db.prepare(
                    "SELECT m.remote_id, m.remote_sender FROM rs_message m JOIN event e ON e.event_id = m.event_id
                     WHERE m.room_id=? AND e.sender<>? AND e.ts>? AND m.remote_id NOT LIKE '%/%' ORDER BY e.ts DESC LIMIT 50",
                )?;
                st.query_map(params![room_id, ME, since], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
            };
            let sg = self.sg_of(&room_id);
            self.rt.spawn(async move {
                if let Err(e) = sg.send_read(&portal, &ids).await {
                    log::info!("signal read receipts: {e}");
                }
            });
        } else if network == crate::sms::NET {
            crate::sms::mark_read(&portal);
        } else if network == crate::gm::NET {
            let last: Option<String> = self
                .inbox
                .db()
                .query_row(
                    "SELECT m.remote_id FROM rs_message m JOIN event e ON e.event_id = m.event_id WHERE m.room_id=? AND e.sender<>? AND m.remote_id NOT LIKE '%/%' ORDER BY e.ts DESC LIMIT 1",
                    params![room_id, ME],
                    |r| r.get(0),
                )
                .ok();
            if let Some(last) = last {
                let gm = self.gm.clone();
                self.rt.spawn(async move { gm.mark_read(&portal, &last).await });
            }
        } else if network == crate::tt::NET {
            let tt = self.tt_of(&room_id);
            self.rt.spawn(async move { tt.mark_read(&portal).await });
        } else if network == crate::linkedin::NET {
            let li = self.li_of(&room_id);
            self.rt.spawn(async move {
                if let Err(e) = li.mark_read(&portal, true).await {
                    log::info!("linkedin read: {e}");
                }
            });
        } else if network == crate::messenger::NET {
            let msgr = self.msgr_of(&room_id);
            let room = room_id.clone();
            self.rt.spawn(async move { msgr.mark_read(&room, &portal).await });
        } else if network == "snapchat" {
            // No conversation writes for a Snap-only update. Opening a Snap is a
            // separate user action, never inferred from opening the conversation.
            let Some(last) = self.snap_chat_read_target(&room_id, since)? else { return Ok(()) };
            let snap = self.snap_of(&room_id);
            self.rt.spawn(async move {
                if snap.mark_conversation_viewed(&portal, last).await.is_err() {
                    log::warn!("snapchat: chat read receipt was not confirmed");
                }
            });
        }
        Ok(())
    }

    pub fn mark_read_here(&self, room_id: String) -> R<()> {
        self.inbox.read_here(&room_id);
        Ok(())
    }

    pub fn set_typing(&self, room_id: String, typing: bool) -> R<()> {
        if self.ghost_in(&room_id, "typing") {
            return Ok(());
        }
        let (network, _, portal) = self.portal(&room_id)?;
        self.gm_typing(&room_id, typing);
        if network == "whatsapp" {
            let wa = self.wa_of(&room_id);
            self.rt.spawn(async move { wa.typing(&portal, typing).await });
        } else if network == crate::messenger::NET {
            let msgr = self.msgr_of(&room_id);
            self.rt.spawn(async move { msgr.typing(&portal, typing).await });
        } else if network == crate::linkedin::NET && typing {
            let li = self.li_of(&room_id);
            self.rt.spawn(async move {
                let _ = li.typing(&portal).await;
            });
        } else if network == crate::slack::NET && typing {
            self.sk_of(&room_id).typing(&portal);
        } else if network == crate::signal::NET {
            let sg = self.sg_of(&room_id);
            self.rt.spawn(async move {
                let _ = sg.typing(&portal, typing).await;
            });
        } else if network == crate::tg::NET {
            self.tg_typing(&room_id, typing);
        } else if network == "discord" && typing {
            let dc = self.dc_of(&room_id);
            self.rt.spawn(async move { dc.typing(&portal).await });
        } else if network == crate::ig::NET {
            // Instagram: typing and stopped, as instagram.com sends them.
            let ig = self.ig_of(&room_id);
            self.rt.spawn(async move {
                if let Err(e) = ig.typing(&portal, typing).await {
                    log::info!("instagram typing: {e}");
                }
            });
        } else if network == "snapchat" && typing {
            let last: i64 = self
                .inbox
                .db()
                .query_row(
                    "SELECT m.remote_id FROM rs_message m JOIN event e ON e.event_id = m.event_id WHERE m.room_id=? ORDER BY e.ts DESC LIMIT 1",
                    params![room_id],
                    |r| r.get::<_, String>(0),
                )
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let snap = self.snap_of(&room_id);
            self.rt.spawn(async move {
                let _ = snap.send_typing(&portal, last).await;
            });
        }
        Ok(())
    }

    /// The chat on screen ("" when none), every few seconds: WhatsApp then tells whether its
    /// person is online.
    pub fn set_viewing(&self, room_id: String) -> R<()> {
        crate::inbox::set_viewing_room(&room_id);
        self.allow_activity();
        let hidden = self.ghost_flag("online");
        if room_id.is_empty() {
            // Left the chat: every account goes offline.
            for wa in self.wa.paired() {
                self.rt.spawn(async move { wa.view(None, hidden).await });
            }
            return Ok(());
        }
        let wa = self.wa_of(&room_id);
        if let Ok((network, _, portal)) = self.portal(&room_id)
            && network == "whatsapp" {
                self.rt.spawn(async move { wa.view(Some(&portal), hidden).await });
            }
        Ok(())
    }

    pub fn presence(&self, room_id: String) -> R<String> {
        Ok(self.inbox.presence(&room_id).to_string())
    }

    /// WhatsApp statuses of the last 24 hours, grouped by person: unseen first, newest first.
    pub fn statuses(&self) -> R<String> {
        let rows: Vec<(String, String, String, i64, String, bool)> = {
            let db = self.inbox.db();
            let mut st = db.prepare(
                "SELECT ev.room_id, ev.event_id, ev.sender, ev.ts, ev.content, s.event_id IS NOT NULL
                 FROM event ev JOIN room r ON r.room_id = ev.room_id LEFT JOIN status_seen s ON s.event_id = ev.event_id
                 WHERE r.kind='status' AND ev.state_key IS NULL AND ev.redacted=0 AND ev.type IN ('m.room.message','m.sticker')
                   AND ev.ts > ? AND ev.sender <> ? ORDER BY ev.ts",
            )?;
            
            st
                .query_map(params![now_ms() - 24 * 3600 * 1000, ME], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
                .flatten()
                .collect()
        };
        let mut groups: Vec<Value> = vec![];
        for (room, id, sender, ts, content, seen) in rows {
            let item = json!({ "id": id, "ts": ts, "content": serde_json::from_str::<Value>(&content).unwrap_or(json!({})), "seen": seen });
            match groups.iter_mut().find(|g| g["sender"] == sender.as_str()) {
                Some(g) => {
                    if let Some(a) = g["items"].as_array_mut() { a.push(item) }
                    g["latest_ts"] = json!(ts);
                    g["all_seen"] = json!(g["all_seen"].as_bool().unwrap_or(true) && seen);
                }
                None => groups.push(json!({ "room_id": room, "sender": sender, "network": "whatsapp", "all_seen": seen, "latest_ts": ts, "items": [item] })),
            }
        }
        for g in groups.iter_mut() {
            let (room, sender) = (g["room_id"].as_str().unwrap_or_default().to_string(), g["sender"].as_str().unwrap_or_default().to_string());
            g["sender_name"] = json!(self.display_name(&room, &sender));
            let avatar: String = self.inbox.db().query_row("SELECT avatar FROM profile WHERE user_id=?", [&sender], |r| r.get(0)).unwrap_or_default();
            if !avatar.is_empty() {
                g["avatar"] = json!(avatar);
            }
        }
        groups.sort_by(|a, b| {
            let (sa, sb) = (a["all_seen"].as_bool().unwrap_or(false), b["all_seen"].as_bool().unwrap_or(false));
            sa.cmp(&sb).then(b["latest_ts"].as_i64().cmp(&a["latest_ts"].as_i64()))
        });
        Ok(Value::Array(groups).to_string())
    }

    pub fn mark_status_seen(&self, room_id: String, event_id: String, tell_sender: bool) -> R<()> {
        // Watching unseen is ghost mode's (Premium): without it the sender is told.
        let tell_sender = tell_sender || !crate::premium::premium(&self.dir);
        // Ghost mode (or seen receipts off): as if not watched, for the sender and here too.
        if !tell_sender || self.ghost_flag("stories") {
            return Ok(());
        }
        self.inbox.db().execute("INSERT OR IGNORE INTO status_seen (event_id) VALUES (?)", [&event_id])?;
        let Some((_, remote, sender)) = self.inbox.remote_of(&event_id) else { return Ok(()) };
        let wa = self.wa_of(&room_id);
        let _ = room_id;
        self.rt.spawn(async move { wa.mark_read("status@broadcast", vec![(remote, sender)]).await });
        Ok(())
    }

    // ---- Local features (same tables as before) ----

    pub fn ghost(&self) -> R<String> {
        let saved = self.inbox.setting("ghost").and_then(|s| serde_json::from_str::<Value>(&s).ok()).filter(Value::is_object).unwrap_or(json!({}));
        if !crate::premium::plus(&self.dir) {
            return Ok(json!({}).to_string());
        }
        let mut saved = saved;
        if !crate::premium::premium(&self.dir) {
            for k in ["online", "stories", "view_once"] {
                saved[k] = json!(false);
            }
        }
        Ok(saved.to_string())
    }

    /// Whether this chat has its own ghost mode on (apart from the app's): its reads hidden by
    /// its own choice (engine_chat.rs has each part).
    pub fn room_ghost(&self, room_id: String) -> bool {
        crate::premium::plus(&self.dir) && self.inbox.chat_choice(&room_id, "ghost_read") == Some(true)
    }

    /// Turns a chat's own ghost mode on or off (Plus): reads, typing and, with Premium, view
    /// once openings stay hidden from that chat whatever the app's ghost mode is.
    pub fn set_room_ghost(&self, room_id: String, on: bool) -> R<()> {
        if on && !crate::premium::plus(&self.dir) {
            return Err(EngineError::msg("premium feature"));
        }
        // The chat's own choice for each part (engine_chat.rs); off, it follows the app again.
        let premium = crate::premium::premium(&self.dir);
        for key in ["ghost_read", "ghost_typing", "ghost_view_once"] {
            if !on {
                self.inbox.db().execute("DELETE FROM chat_setting WHERE room_id=? AND key=?", params![room_id, key])?;
            } else if key != "ghost_view_once" || premium {
                self.inbox.db().execute(
                    "INSERT INTO chat_setting (room_id, key, value, ts) VALUES (?1,?2,1,?3) ON CONFLICT (room_id, key) DO UPDATE SET value=1, ts=excluded.ts",
                    params![room_id, key, now_ms()],
                )?;
            }
        }
        self.inbox.emit("room", &room_id, "", "", None);
        Ok(())
    }

    /// Whether link previews are made for what the user sends (privacy setting).
    pub fn link_previews(&self) -> bool {
        crate::inbox::link_previews_on(&self.inbox)
    }

    /// Link previews on or off for every network: off, none is made from this device and
    /// Telegram and Discord are asked not to make one either.
    pub fn set_link_previews(&self, on: bool) {
        self.inbox.set_setting("link_previews", if on { "1" } else { "0" });
    }

    pub fn set_ghost(&self, settings_json: String) -> R<()> {
        let v: Value = serde_json::from_str(&settings_json).map_err(|e| EngineError::msg(e.to_string()))?;
        if !v.is_object() {
            return Err(EngineError::msg("ghost settings must be an object"));
        }
        let on = |k: &str| v[k].as_bool() == Some(true);
        // Plus hides reads and typing; the rest of ghost mode is Premium.
        if (on("read") || on("typing")) && !crate::premium::plus(&self.dir)
            || (on("online") || on("stories") || on("view_once")) && !crate::premium::premium(&self.dir)
        {
            return Err(EngineError::msg("premium feature"));
        }
        self.inbox.set_setting("ghost", &v.to_string());
        Ok(())
    }

    pub fn draft(&self, room_id: String) -> String {
        self.inbox.db().query_row("SELECT text FROM draft WHERE room_id=?", [room_id], |r| r.get(0)).unwrap_or_default()
    }

    pub fn set_draft(&self, room_id: String, text: String) -> R<()> {
        let db = self.inbox.db();
        if text.trim().is_empty() {
            db.execute("DELETE FROM draft WHERE room_id=?", [room_id])?;
        } else {
            db.execute("INSERT INTO draft (room_id, text, ts) VALUES (?,?,?) ON CONFLICT (room_id) DO UPDATE SET text=excluded.text, ts=excluded.ts", params![room_id, text, now_ms()])?;
        }
        Ok(())
    }

    pub fn set_pinned(&self, room_id: String, pinned: bool) -> R<()> {
        self.set_tag(&room_id, TAG_FAVOURITE, pinned)?;
        self.wa_push(&room_id, crate::wa::ChatSetting::Pin(pinned)); // WhatsApp: there too
        self.sg_push(&room_id, crate::engine_sg::SgSetting::Pin(pinned)); // Signal: there too
        self.push_chat_state(&room_id, crate::inbox::NetChatState { pinned: Some(pinned), ..Default::default() });
        Ok(())
    }

    pub fn set_archived(&self, room_id: String, archived: bool) -> R<()> {
        self.set_tag(&room_id, TAG_ARCHIVED, archived)?;
        self.wa_push(&room_id, crate::wa::ChatSetting::Archive(archived)); // WhatsApp: there too
        self.sg_push(&room_id, crate::engine_sg::SgSetting::Archive(archived)); // Signal: there too
        self.push_chat_state(&room_id, crate::inbox::NetChatState { archived: Some(archived), ..Default::default() });
        Ok(())
    }

    pub fn set_muted(&self, room_id: String, until: i64) -> R<()> {
        self.inbox.db().execute("UPDATE room SET muted_until=? WHERE room_id=?", params![until, room_id])?;
        self.inbox.emit("room", &room_id, "", "", None);
        self.wa_push(&room_id, crate::wa::ChatSetting::Mute(until)); // WhatsApp: there too
        self.sg_push(&room_id, crate::engine_sg::SgSetting::Mute(until)); // Signal: there too
        self.li_push_mute(&room_id, until); // LinkedIn: there too
        self.push_chat_state(&room_id, crate::inbox::NetChatState { muted_until: Some(until), ..Default::default() });
        Ok(())
    }

    pub fn set_marked_unread(&self, room_id: String, unread: bool) -> R<()> {
        self.inbox.db().execute("UPDATE room SET marked_unread=? WHERE room_id=?", params![unread, room_id])?;
        self.inbox.emit("room", &room_id, "", "", None);
        self.wa_push(&room_id, crate::wa::ChatSetting::Unread(unread)); // WhatsApp: there too
        self.sg_push(&room_id, crate::engine_sg::SgSetting::Unread(unread)); // Signal: there too
        self.tg_push_unread_mark(&room_id, unread); // read-sync: Telegram too
        if self.inbox.portal(&room_id).is_some_and(|(n, ..)| n == crate::ig::NET || n == crate::messenger::NET || n == crate::dc::NET || n == crate::slack::NET) {
            self.push_chat_state(&room_id, crate::inbox::NetChatState { unread_mark: Some(unread), ..Default::default() });
        }
        self.li_push_unread(&room_id, unread); // LinkedIn's read flag too
        Ok(())
    }

    pub fn set_starred(&self, room_id: String, event_id: String, on: bool) -> R<()> {
        let db = self.inbox.db();
        if on {
            db.execute("INSERT OR IGNORE INTO starred (event_id, room_id, ts) VALUES (?,?,?)", params![event_id, room_id, now_ms()])?;
        } else {
            db.execute("DELETE FROM starred WHERE event_id=?", [&event_id])?;
        }
        drop(db);
        self.inbox.emit("starred", &room_id, &event_id, "", None);
        self.wa_push_star(&room_id, &event_id, on); // WhatsApp: there too
        Ok(())
    }

    pub fn starred(&self, room_id: String) -> R<String> {
        self.private_guard(&room_id)?;
        let db = self.inbox.db();
        let mut st = db.prepare(
            "SELECT e.event_id, e.room_id, r.name, r.network, e.sender, e.ts, e.content FROM starred s
             JOIN event e ON e.event_id = s.event_id JOIN room r ON r.room_id = e.room_id
             WHERE (?1 = '' OR s.room_id = ?1) ORDER BY e.ts DESC",
        )?;
        let rows: Vec<(String, String, String, String, String, i64, String)> =
            st.query_map([&room_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?.collect::<Result<_, _>>()?;
        drop(st);
        drop(db);
        let out: Vec<Value> = rows
            .into_iter()
            // Without a chat named, the private space's stay out (whatever the session).
            .filter(|(_, room, ..)| !room_id.is_empty() || !self.inbox.private.has(room))
            .map(|(ev, room, name, net, sender, ts, content)| {
                json!({ "id": ev, "room_id": room, "room_name": name, "network": net, "sender": sender, "sender_name": self.display_name(&room, &sender),
                        "mine": sender == ME, "ts": ts, "content": serde_json::from_str::<Value>(&content).unwrap_or(json!({})) })
            })
            .collect();
        Ok(Value::Array(out).to_string())
    }

    pub fn hide_message(&self, room_id: String, event_id: String) -> R<()> {
        self.inbox.db().execute("INSERT OR IGNORE INTO hidden (event_id) VALUES (?)", [&event_id])?;
        self.inbox.emit("hidden", &room_id, &event_id, "", None);
        self.sg_hide_message(&room_id, &event_id); // Signal: deleted for the user on the phone too
        self.gm_hide_message(&room_id, &event_id); // RCS: deleted on the phone too
        Ok(())
    }

    pub fn scheduled(&self, room_id: String) -> R<String> {
        self.private_guard(&room_id)?;
        let db = self.inbox.db();
        let mut st = db.prepare(
            "SELECT id, room_id, kind, body, path, reply_to, send_at, state, error, event_id FROM scheduled
             WHERE (?1='' OR room_id=?1) AND state IN ('waiting','failed') ORDER BY send_at",
        )?;
        let rows = st.query_map([&room_id], |r| {
            Ok(json!({
                "id": r.get::<_, i64>(0)?, "room_id": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?,
                "body": r.get::<_, String>(3)?, "path": r.get::<_, String>(4)?, "reply_to": r.get::<_, String>(5)?,
                "send_at": r.get::<_, i64>(6)?, "state": r.get::<_, String>(7)?, "error": r.get::<_, String>(8)?,
                "event_id": r.get::<_, String>(9)?,
            }))
        })?;
        let rows: Vec<Value> = rows.flatten().filter(|v| !room_id.is_empty() || !self.inbox.private.has(v["room_id"].as_str().unwrap_or_default())).collect();
        Ok(Value::Array(rows).to_string())
    }

    pub fn next_scheduled(&self) -> i64 {
        self.inbox.db().query_row("SELECT COALESCE(MIN(send_at), 0) FROM scheduled WHERE state='waiting'", [], |r| r.get(0)).unwrap_or(0)
    }

    // ---- Premium ----

    /// Whether this install has the Premium features (Premium or Extra Privacy, given days
    /// included): for paid features run outside the engine, such as voice to text through the
    /// user's own speech API.
    pub fn has_premium(&self) -> bool {
        crate::premium::premium(&self.dir)
    }

    pub fn premium_status(&self) -> R<String> {
        self.renew_premium();
        self.allow_activity();
        Ok(crate::premium::status_json(&self.dir))
    }

    /// Sends a problem report (what the person wrote and the app's logs, made anonymous on the
    /// phone) to Mosaik's server. Returns the report's reference, to quote when writing to us.
    pub fn send_report(&self, text: String, log: String, info: String) -> R<String> {
        // Nothing of the private space goes into a report's log.
        let log = self.inbox.without_private(&log);
        let info: serde_json::Value = serde_json::from_str(&info).unwrap_or_else(|_| json!({}));
        let body = json!({
            "text": text, "log": log, "install": crate::premium::report_id(&self.dir),
            "version": info["version"], "device": info["device"], "networks": info["networks"], "plan": info["plan"],
        });
        let v = self.rt.block_on(crate::premium::post("/report", body)).map_err(|e| EngineError::Failed(e.trim_start_matches(crate::premium::ENDED).to_string()))?;
        Ok(v["id"].as_str().unwrap_or_default().to_string())
    }

    /// Tells Mosaik's server which network someone would like to see added.
    pub fn suggest_network(&self, network: String, note: String) -> R<()> {
        self.suggest("network".into(), network, note).map(|_| ())
    }

    /// Sends an idea to Mosaik's server: `kind` "network" (`text` names it) or "feature" (`text`
    /// says what). With Extra Privacy it goes without the phone's reference, so nothing ties it
    /// to this phone (the plan promises nothing is kept about the person); otherwise the reference
    /// lets "forget" find it later. Returns whether it was sent anonymously.
    pub fn suggest(&self, kind: String, text: String, note: String) -> R<bool> {
        let anonymous = crate::premium::state(&self.dir).private_analytics();
        let mut body = json!({ "kind": kind, "network": text, "note": note });
        if !anonymous {
            body["install"] = json!(crate::premium::report_id(&self.dir));
        }
        self.rt.block_on(crate::premium::post("/suggest", body)).map_err(|e| EngineError::Failed(e.trim_start_matches(crate::premium::ENDED).to_string()))?;
        Ok(anonymous)
    }

    /// Sends a batch of anonymous product-analytics events to Mosaik's Cloudflare Worker (`/events`).
    /// Call it off the UI thread.
    /// Waits for the server's answer: true once it took the batch (or when nothing is to be
    /// sent: private statistics, a batch that isn't JSON), false when it could not be reached or
    /// refused it, so the app keeps the counts and sends them again later.
    pub fn track_analytics(&self, batch_json: String) -> bool {
        if crate::premium::state(&self.dir).private_analytics() { return true; }
        // Sent as it is, with no install ID: a batch can't be tied to a phone or a report.
        let Ok(body) = serde_json::from_str::<serde_json::Value>(&batch_json) else { return true };
        self.rt.block_on(crate::premium::post("/events", body)).is_ok()
    }

    /// Extra Privacy: has Mosaik's server delete the reports and suggestions sent from this phone.
    pub fn erase_collected(&self) -> R<()> {
        let body = json!({ "install": crate::premium::report_id(&self.dir) });
        self.rt.block_on(crate::premium::post("/forget", body)).map_err(|e| EngineError::Failed(e.trim_start_matches(crate::premium::ENDED).to_string()))?;
        Ok(())
    }

    /// Extra Privacy: removes the pictures kept from the networks' servers and, with `days` > 0, the
    /// photos, videos and voice messages received more than `days` ago that the network can give
    /// again (never the Snaps, nor what was sent from here). Returns how many files left.
    pub fn purge_media(&self, days: u32) -> u32 {
        let mut n = 0;
        if let Ok(rd) = std::fs::read_dir(self.dir.join("cache").join("remote")) {
            n += rd.flatten().filter(|e| std::fs::remove_file(e.path()).is_ok()).count() as u32;
        }
        if days == 0 {
            return n;
        }
        let before = std::time::SystemTime::now() - std::time::Duration::from_secs(days as u64 * 86_400);
        let paths: Vec<String> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT m.path FROM media m JOIN rs_media s ON s.uri=m.uri JOIN room r ON r.room_id=s.room_id
                 WHERE r.network<>'snapchat' AND m.path<>'' AND s.source NOT LIKE '%view_once%'
                   AND NOT EXISTS (SELECT 1 FROM chat_setting c WHERE c.room_id=s.room_id AND c.key='keep_media' AND c.value=1)",
            ) else { return n };
            st.query_map([], |r| r.get(0)).map(|v| v.flatten().collect()).unwrap_or_default()
        };
        for p in paths {
            let p = std::path::Path::new(&p);
            if std::fs::metadata(p).and_then(|m| m.modified()).is_ok_and(|t| t < before) && std::fs::remove_file(p).is_ok() {
                n += 1;
            }
        }
        n
    }

    /// A call to the licence server for the app's Premium and referral pages: `path` one of
    /// /plans (the plans and prices offered to this phone), /portal (the buyer's Stripe page),
    /// /leaderboard, /leaderboard/me and /checkout/expire (a payment page given up);
    /// `body_json` an object. The install ID is added to the body here. Returns the server's
    /// answer (JSON), or its error.
    pub fn premium_request(&self, path: String, body_json: String) -> R<String> {
        // Also /account (mosaik-mcp's "my subscription": the licence's subscription as Stripe has
        // it). For /portal and /account, this install's licence key is added when the body has
        // none. (Kept out of the doc comment above: uniffi's checksum of the method includes it,
        // and the apps' generated bindings would have to be made again.)
        const PATHS: [&str; 6] = ["/plans", "/portal", "/account", "/leaderboard", "/leaderboard/me", "/checkout/expire"];
        if !PATHS.contains(&path.as_str()) {
            return Err(EngineError::msg("not a licence server call"));
        }
        let mut body: Value = if body_json.trim().is_empty() { json!({}) } else { serde_json::from_str(&body_json).map_err(|e| EngineError::msg(e.to_string()))? };
        if !body.is_object() {
            return Err(EngineError::msg("the request must be an object"));
        }
        body["install"] = json!(crate::premium::install_id(&self.dir));
        if matches!(path.as_str(), "/portal" | "/account") && body["key"].as_str().is_none_or(str::is_empty) {
            let key = crate::premium::own_key(&self.dir);
            if key.is_empty() {
                return Err(EngineError::msg("no licence key on this install"));
            }
            body["key"] = json!(key);
        }
        let v = self.rt.block_on(crate::premium::post(&path, body)).map_err(|e| EngineError::Failed(e.trim_start_matches(crate::premium::ENDED).to_string()))?;
        Ok(v.to_string())
    }

    /// Starts a payment for a plan and returns the page to open.
    pub fn premium_checkout(&self, plan: String) -> R<String> {
        let body = json!({ "plan": plan, "install": crate::premium::install_id(&self.dir) });
        let v = self.rt.block_on(crate::premium::post("/checkout", body)).map_err(|e| EngineError::Failed(e.trim_start_matches(crate::premium::ENDED).to_string()))?;
        Ok(v["url"].as_str().unwrap_or_default().to_string())
    }

    pub fn premium_claim(&self, session: String) -> R<()> {
        self.rt.block_on(crate::premium::call(&self.dir, "/claim", json!({ "session": session }))).map_err(|e| EngineError::Failed(e.trim_start_matches(crate::premium::ENDED).to_string()))
    }

    pub fn premium_activate(&self, key: String) -> R<()> {
        self.rt.block_on(crate::premium::call(&self.dir, "/activate", json!({ "key": key }))).map_err(|e| EngineError::Failed(e.trim_start_matches(crate::premium::ENDED).to_string()))
    }

    /// A free trial without a card, from a beta code; `device` is a hash of the phone's
    /// Android ID (one trial per phone, even after a reinstall).
    pub fn premium_trial(&self, code: String, device: String) -> R<()> {
        self.rt.block_on(crate::premium::call(&self.dir, "/trial", json!({ "code": code, "device": device }))).map_err(|e| EngineError::Failed(e.trim_start_matches(crate::premium::ENDED).to_string()))
    }

    pub fn premium_forget(&self) -> R<()> {
        crate::premium::forget(&self.dir).map_err(EngineError::Failed)
    }

    /// The welcome Premium and referrals: the app's daily call (`device`: its hash of the Android
    /// ID, `networks`: how many networks are connected). The server gives a new phone its welcome
    /// days, counts the days of use and validates an invitation when due. Made at most once a UTC
    /// day unless `force`; otherwise returns the last figures (JSON: code, link, pending, ok,
    /// earned, until…). Tells the app ("premium" change) when it called.
    pub fn premium_welcome(&self, device: String, networks: u32, force: bool) -> R<String> {
        if !force && !crate::premium::welcome_due(&self.dir) {
            return Ok(crate::premium::referral_status(&self.dir));
        }
        let r = self.rt.block_on(crate::premium::welcome(&self.dir, &device, networks)).map_err(|e| EngineError::Failed(e.trim_start_matches(crate::premium::ENDED).to_string()))?;
        self.allow_activity();
        self.inbox.emit("premium", "", "", "", None);
        Ok(r)
    }

    /// An invitation code from a link (`ticket` from the invitation page, may be empty) or typed
    /// on the welcome screen. Returns the figures, or `{"page": url}` when the server wants the
    /// invitation page opened first (its check that a person is there).
    pub fn referral_invite(&self, device: String, code: String, ticket: String) -> R<String> {
        let r = self.rt.block_on(crate::premium::invite(&self.dir, &device, &code, &ticket)).map_err(|e| EngineError::Failed(e.trim_start_matches(crate::premium::ENDED).to_string()))?;
        self.inbox.emit("premium", "", "", "", None);
        Ok(r)
    }

    /// The invitation screen's figures from the last answer ("{}" before the first one).
    pub fn referral_status(&self) -> String {
        crate::premium::referral_status(&self.dir)
    }

    /// The popups the licence server has for this phone now (`{"popups": [...]}`): `request`
    /// says the app's language, versionCode, tier, days since install and the trial device hash.
    pub fn server_popups(&self, request: String) -> R<String> {
        let mut body: Value = serde_json::from_str(&request).map_err(|e| EngineError::msg(e.to_string()))?;
        if !body.is_object() {
            return Err(EngineError::msg("the request must be an object"));
        }
        body["install"] = json!(crate::premium::install_id(&self.dir));
        self.rt.block_on(crate::premium::post("/popups", body)).map(|v| v.to_string()).map_err(EngineError::Failed)
    }
}

impl Engine {
    /// Renews the licence's token when due (every 12 h online; a token lasts two weeks), then
    /// tells the app ("premium" change) so it shows what the engine now allows.
    /// Contact activity (Premium) follows every chat; without it only the chat on screen.
    fn allow_activity(&self) {
        crate::inbox::ACTIVITY_ALLOWED.store(crate::premium::premium(&self.dir), std::sync::atomic::Ordering::Relaxed);
    }

    /// Reads the licence again now (a plan changed on Stripe's page): the token follows it.
    pub fn premium_renew_now(&self) -> R<String> {
        crate::premium::refresh_soon();
        self.premium_status()
    }

    pub(crate) fn renew_premium(&self) {
        if let Some(look_up) = crate::server::due() {
            self.rt.spawn(look_up);
        }
        if let Some(key) = crate::premium::refresh_due(&self.dir) {
            let (dir, inbox) = (self.dir.clone(), self.inbox.clone());
            self.rt.spawn(async move {
                if let Err(e) = crate::premium::refresh(&dir, &key).await {
                    log::warn!("premium: renewing the licence: {}", e.trim_start_matches(crate::premium::ENDED));
                }
                inbox.emit("premium", "", "", "", None);
            });
        }
    }

    /// An account logged out on purpose stops being its network's default one.
    fn forget_default(&self, network: &str, login: &str) {
        if self.inbox.setting(&format!("default.{network}")).as_deref() == Some(login) {
            match network {
                "whatsapp" => self.wa.set_default(""),
                "instagram" => self.ig.set_default(""),
                "telegram" => self.tg.set_default(""),
                "discord" => self.dc.set_default(""),
                "snapchat" => self.snap.set_default(""),
                "tiktok" => self.tt.set_default(""),
                "linkedin" => self.li.set_default(""),
                "slack" => self.sk.set_default(""),
                "messenger" => self.msgr.set_default(""),
                "signal" => self.sg.set_default(""),
                _ => {}
            }
        }
    }

    /// The login ID of the account a network uses when none is named, if one is logged in.
    pub(crate) fn default_login_of(&self, network: &str) -> Option<String> {
        match network {
            "whatsapp" => self.wa.default_login(),
            "instagram" => self.ig.default_login(),
            "telegram" => self.tg.default_login(),
            "discord" => self.dc.default_login(),
            "snapchat" => self.snap.default_login(),
            "tiktok" => self.tt.default_login(),
            "linkedin" => self.li.default_login(),
            "slack" => self.sk.default_login(),
            "messenger" => self.msgr.default_login(),
            "signal" => self.sg.default_login(),
            _ => None,
        }
    }

    fn paused(&self, network: &str) -> bool {
        self.inbox.setting("paused").map(|s| tags_of(&s).iter().any(|n| n == network)).unwrap_or(false)
    }

    /// Ghost mode for one chat: reading, typing and view once openings follow the chat's own
    /// choice when it has one, else the app's ghost mode (engine_chat.rs); being online and
    /// stories are the app's only.
    pub(crate) fn ghost_in(&self, room_id: &str, key: &str) -> bool {
        match key {
            "read" => self.chat_on(room_id, "ghost_read"),
            "typing" => self.chat_on(room_id, "ghost_typing"),
            "view_once" => self.chat_on(room_id, "ghost_view_once"),
            _ => self.ghost_flag(key),
        }
    }

    pub(crate) fn ghost_flag(&self, key: &str) -> bool {
        let allowed = if matches!(key, "read" | "typing") { crate::premium::plus(&self.dir) } else { crate::premium::premium(&self.dir) };
        allowed
            && self.inbox.setting("ghost").and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v[key].as_bool()).unwrap_or(false)
    }

    fn session(&self, id: &str) -> R<String> {
        self.sessions.lock().unwrap().get(id).map(|s| s.network.clone()).ok_or_else(|| EngineError::msg("login session ended, start again"))
    }

    fn session_slot(&self, id: &str) -> u32 {
        self.sessions.lock().unwrap().get(id).map(|s| s.slot).unwrap_or(0)
    }

    /// The account slot a new login fills, if the plan allows one more account.
    /// Keeps a login in progress. Another one still open on the same account slot ends: two
    /// logins filling one slot would write the same session file and mix their steps.
    #[cfg(test)]
    pub(crate) fn test_session(&self, network: &str, slot: u32) -> String {
        let id = session_id();
        self.new_session(id.clone(), LoginSession { network: network.into(), flow: "phone".into(), slot });
        id
    }

    fn new_session(&self, id: String, s: LoginSession) {
        let mut m = self.sessions.lock().unwrap();
        m.retain(|_, o| !(o.network == s.network && o.slot == s.slot));
        m.insert(id, s);
    }

    /// A login that is done: its session goes.
    pub(crate) fn sk_end_session(&self, id: &str) {
        self.sessions.lock().unwrap().remove(id);
    }

    pub(crate) fn login_slot(&self, network: &str) -> R<u32> {
        let limit = self.account_limit();
        let full = |n: usize| limit > 0 && n >= limit;
        let slot = match network {
            "whatsapp" if full(self.wa.paired().len()) => None,
            "whatsapp" => Some(self.wa.free().slot()),
            "instagram" if full(self.ig.paired().len()) => None,
            "instagram" => Some(self.ig.free().slot()),
            "telegram" if full(self.tg.paired().len()) => None,
            "telegram" => Some(self.tg.free().slot()),
            "discord" if full(self.dc.paired().len()) => None,
            "discord" => Some(self.dc.free().slot()),
            // Snapchat: one signed-in web session at a time.
            "snapchat" if full(self.snap.paired().len()) => None,
            "snapchat" => Some(self.snap.free().slot()),
            "tiktok" if full(self.tt.paired().len()) => None,
            "tiktok" => Some(self.tt.free().slot()),
            "linkedin" if full(self.li.paired().len()) => None,
            "linkedin" => Some(self.li.free().slot()),
            "slack" if full(self.sk.paired().len()) => None,
            "slack" => Some(self.sk.free().slot()),
            "messenger" if full(self.msgr.paired().len()) => None,
            "messenger" => Some(self.msgr.free().slot()),
            "signal" if full(self.sg.paired().len()) => None,
            "signal" => Some(self.sg.free().slot()),
            _ => Some(0),
        };
        slot.ok_or_else(|| EngineError::msg(format!("account limit: {limit} per network on this plan")))
    }

    /// A login is done: the same account twice is refused (the new login is forgotten).
    pub(crate) fn finish_login(&self, network: &str, slot: u32) -> R<String> {
        use crate::accounts::Account;
        fn twice<T: Account>(s: &Slots<T>, slot: u32) -> (Option<String>, bool) {
            let me = s.slot(slot).and_then(|a| a.login_id());
            let dup = me.as_ref().is_some_and(|m| s.paired().iter().any(|a| a.slot() != slot && a.login_id().as_ref() == Some(m)));
            (me, dup)
        }
        let (me, dup) = match network {
            "whatsapp" => twice(&self.wa, slot),
            "instagram" => twice(&self.ig, slot),
            "telegram" => twice(&self.tg, slot),
            "discord" => twice(&self.dc, slot),
            "tiktok" => twice(&self.tt, slot),
            "linkedin" => twice(&self.li, slot),
            // The same person in one of its workspaces is the same account.
            "slack" => (twice(&self.sk, slot).0, self.sk_already(slot)),
            "signal" => twice(&self.sg, slot),
            _ => (None, false),
        };
        if dup {
            match network {
                "whatsapp" => {
                    if let Some(wa) = self.wa.slot(slot) {
                        self.rt.block_on(async move { wa.logout().await });
                    }
                    self.wa.drop_unpaired(slot);
                }
                "instagram" => {
                    if let Some(ig) = self.ig.slot(slot) {
                        ig.logout();
                    }
                    self.ig.drop_unpaired(slot);
                }
                "telegram" => {
                    if let Some(tg) = self.tg.slot(slot) {
                        // A copy of an account already here: its own session ends if it can.
                        let _ = self.rt.block_on(async move { tg.logout().await });
                    }
                    self.tg.drop_unpaired(slot);
                }
                "discord" => {
                    if let Some(dc) = self.dc.slot(slot) {
                        dc.logout();
                    }
                    self.dc.drop_unpaired(slot);
                }
                // Only the copy's own settings go (tt#n.*): nothing is sent to TikTok.
                "tiktok" => {
                    if let Some(tt) = self.tt.slot(slot) {
                        tt.logout();
                    }
                    self.tt.drop_unpaired(slot);
                }
                // Logged in again: the account here takes the new session (engine_slack.rs).
                "slack" => {
                    if let Some(r) = self.sk_login_again(slot) {
                        return r;
                    }
                }
                // Only the copy's own settings go: its session may be the first one's.
                "linkedin" => {
                    // Logged in again: the account here takes the new session (engine_li.rs).
                    if let Some(r) = self.li_login_again(slot) {
                        return r;
                    }
                    if let Some(li) = self.li.slot(slot) {
                        li.forget_here();
                    }
                    self.li.drop_unpaired(slot);
                }
                // The copy is a device of its own: unlinked from the account, its store wiped
                // (its own file, signal-n.sqlite); the first link stays as it was.
                "signal" => {
                    if let Some(sg) = self.sg.slot(slot) {
                        // Unlinked if it can be; the copy goes either way (the phone can still
                        // remove it from its linked devices).
                        let copy = sg.clone();
                        if self.rt.block_on(async move { copy.logout().await }).is_err() {
                            sg.forget_here();
                        }
                    }
                    self.sg.drop_unpaired(slot);
                }
                _ => {}
            }
            self.inbox.emit("accounts", "", "", network, None);
            return Err(EngineError::msg("This account is already connected."));
        }
        // Logged in here: no longer through the paired phone.
        self.link_unhost(network);
        if matches!(network, "whatsapp" | "signal") {
            self.link_code_over(None);
        }
        self.inbox.emit("accounts", "", "", network, None);
        Ok(me.unwrap_or_default())
    }

    fn session_flow(&self, session_id: &str) -> String {
        self.sessions.lock().unwrap().get(session_id).map(|s| s.flow.clone()).unwrap_or_default()
    }

    /// An Instagram login step (ig_login.rs) as the app shows it; the session remembers what
    /// it waits for.
    fn ig_step(&self, session_id: &str, slot: u32, s: crate::ig_login::Step) -> R<Value> {
        use crate::ig_login::Step;
        let (flow, step) = match s {
            Step::Done(cookies) => {
                self.ig_logins.lock().unwrap().remove(session_id);
                let ig = self.ig.slot(slot).ok_or_else(login_gone)?;
                self.rt.block_on(async move { ig.connect(Some(cookies)).await })?;
                return self.ig_complete(session_id, slot);
            }
            Step::TwoFactor { totp, whatsapp, sms, .. } => ("2fa", json!({ "type": "user_input", "step_id": "2fa",
                "instructions": if totp { "The code from your authenticator app, or a backup code." }
                    else if whatsapp && !sms { "The code Instagram sent you on WhatsApp, or a backup code." }
                    else { "The code Instagram sent you by text message, or a backup code." },
                "user_input": { "fields": [{ "type": "2fa_code", "id": "code", "name": "Code", "backup": true }] } })),
            Step::Web { url, cookies, reason } => {
                // Instagram's page goes on from where its server stopped, with this login's cookies.
                log::info!("instagram login: on to instagram.com ({reason})");
                self.ig_logins.lock().unwrap().remove(session_id);
                self.ig_native_logins.lock().unwrap().remove(session_id);
                let field = |name: &str, required: bool| json!({ "id": name, "required": required, "sources": [{ "type": "cookie", "name": name, "cookie_domain": "instagram.com" }] });
                let initial: Vec<Value> = cookies.iter().map(|(k, v)| json!({ "domain": ".instagram.com", "name": k, "value": v })).collect();
                // The page opens as the browser that started the login: the cookies were made for
                // it, and the phone's own WebView, another browser to Instagram, failed its captcha.
                let user_agent = self.ig.slot(slot).map(|a| a.browser().user_agent()).unwrap_or_else(|| crate::client_id::web_user_agent("instagram"));
                ("cookies", json!({ "type": "cookies", "step_id": "cookies",
                    "instructions": "Instagram wants to check this login on its own page.",
                    "cookies": {
                        "url": url,
                        "user_agent": user_agent,
                        "initial_cookies": initial,
                        "fields": [field("sessionid", true), field("csrftoken", true), field("ds_user_id", true),
                                   field("mid", false), field("ig_did", false), field("datr", false), field("rur", false)],
                    } }))
            }
        };
        if let Some(s) = self.sessions.lock().unwrap().get_mut(session_id) {
            s.flow = flow.to_string();
        }
        Ok(step)
    }

    /// An Instagram login connected: the login session ends and the account is added.
    fn ig_complete(&self, session_id: &str, slot: u32) -> R<Value> {
        self.sessions.lock().unwrap().remove(session_id);
        self.ig_native_logins.lock().unwrap().remove(session_id);
        let id = self.finish_login("instagram", slot)?;
        Ok(json!({ "type": "complete", "step_id": "done", "complete": { "user_login_id": id } }))
    }

    /// The Instagram login typed in Mosaik, done as the Android app does (CAA): every typed
    /// login. The native token is kept (ig/native) and the account runs on the app's API (its
    /// mode set to native, ig/native_sync.rs): instagram.com refuses the app's session. A code
    /// it asks for (two-factor, or one sent to check the device) is asked for here
    /// (`NATIVE_CODE`); what it can't finish (another check, a session refused right away, a
    /// login that broke before an answer) goes on on Instagram's own page, never with a second
    /// password try.
    fn ig_native_login(&self, session_id: &str, slot: u32, user: &str, pw: &str) -> R<Value> {
        use crate::ig::native::Native;
        let native = Arc::new(Native::new(self.inbox.clone(), slot)?);
        let (n, user_c, pw_c) = (native.clone(), user.to_string(), pw.to_string());
        let outcome = match self.rt.block_on(async move { n.login_caa(&user_c, &pw_c).await }) {
            Ok(o) => o,
            // No connection: tried again from the same form.
            Err(e) if connection_error(&e.to_string()) => return Err(e),
            Err(e) => {
                log::warn!("instagram native login: {e}");
                self.auto_report("instagram login", "failed", None, &e.to_string());
                return self.ig_step(session_id, slot, self.ig_login_page(slot, user, "native login failed"));
            }
        };
        self.ig_native_outcome(session_id, slot, native, user, outcome)
    }

    /// Instagram's login page, for what the login as the app can't finish: as the browser
    /// device of this account's (or this slot's) last login.
    fn ig_login_page(&self, slot: u32, user: &str, reason: &str) -> crate::ig_login::Step {
        let cookies = crate::ig::device::for_login(&self.inbox, slot, Some(user).filter(|u| !u.is_empty()));
        crate::ig_login::Step::Web { url: "https://www.instagram.com/accounts/login/".into(), cookies, reason: reason.into() }
    }

    /// What a login as the app (or the code it asked for) ended as, as the app shows it: the
    /// account connected on the app's API, a code to type, Instagram's page, or its refusal.
    fn ig_native_outcome(&self, session_id: &str, slot: u32, native: Arc<crate::ig::native::Native>, user: &str, outcome: crate::ig::native::LoginOutcome) -> R<Value> {
        use crate::ig::native::LoginOutcome;
        if !matches!(outcome, LoginOutcome::Code(_)) {
            self.ig_native_logins.lock().unwrap().remove(session_id);
        }
        match outcome {
            LoginOutcome::Done(_) => {
                let ig = self.ig.slot(slot).ok_or_else(login_gone)?;
                ig.set_native_mode(true);
                let conn = ig.clone();
                match self.rt.block_on(async move { conn.connect(None).await }) {
                    Ok(()) => self.ig_complete(session_id, slot),
                    Err(e) => {
                        log::warn!("instagram native login: the app's API refused the new session ({e})");
                        self.auto_report("instagram login", "session refused", None, &e.to_string());
                        ig.set_native_mode(false);
                        self.ig_step(session_id, slot, self.ig_login_page(slot, user, "native session refused"))
                    }
                }
            }
            LoginOutcome::Code(pending) => {
                let step = ig_native_code_step(&pending.kind);
                self.ig_native_logins.lock().unwrap().insert(session_id.to_string(), NativeLogin { native, pending, user: user.to_string() });
                if let Some(s) = self.sessions.lock().unwrap().get_mut(session_id) {
                    s.flow = NATIVE_CODE.into();
                }
                Ok(step)
            }
            LoginOutcome::Checkpoint { raw } => {
                self.auto_report("instagram login", "checkpoint", Some(&raw), "");
                self.ig_step(session_id, slot, self.ig_login_page(slot, user, "native login: checkpoint"))
            }
            // The same form again (its flow unchanged), with Instagram's words.
            LoginOutcome::Refused(msg) => Err(EngineError::msg(msg)),
        }
    }

    /// The Google Messages pairing's next step: its QR code to show, or done.
    fn gm_step(&self, session_id: &str) -> R<Value> {
        let gm = self.gm.clone();
        match self.rt.block_on(async move { gm.next_pair_event().await }) {
            crate::gm::PairEvent::Qr(url) => Ok(json!({ "type": "display_and_wait", "step_id": "qr",
                "instructions": "In Google Messages on your phone: your profile picture → Device pairing → QR code scanner, then scan this code.",
                "display_and_wait": { "type": "qr", "data": url } })),
            crate::gm::PairEvent::Emoji(e) => Ok(json!({ "type": "display_and_wait", "step_id": "emoji",
                "instructions": "Google Messages on your phone asks which emoji Mosaik shows: pick this one.",
                "display_and_wait": { "type": "emoji", "data": e } })),
            crate::gm::PairEvent::Done => {
                self.sessions.lock().unwrap().remove(session_id);
                self.inbox.emit("accounts", "", "", crate::gm::NET, None);
                Ok(json!({ "type": "complete", "step_id": "done", "complete": { "user_login_id": crate::gm::LOGIN } }))
            }
            crate::gm::PairEvent::Failed(e) => {
                self.sessions.lock().unwrap().remove(session_id);
                Err(EngineError::msg(e))
            }
        }
    }

    /// The Signal link's next step: a QR code to show (a new one when the last expired), or done.
    fn sg_step(&self, session_id: &str) -> R<Value> {
        let slot = self.session_slot(session_id);
        let sg = self.sg.slot(slot).ok_or_else(login_gone)?;
        let account = sg.clone();
        match self.rt.block_on(async move { sg.next_link_event().await }) {
            crate::signal::link::Event::Qr(url) => Ok(json!({ "type": "display_and_wait", "step_id": "qr",
                "instructions": "On your phone: Signal → Settings → Linked devices → Link a new device, then scan this code.",
                "display_and_wait": { "type": "qr", "data": url } })),
            crate::signal::link::Event::Transfer(t) => {
                // The phone's message history on its way: what the app shows while it waits
                // (a "Skip" button submits {"skip_history": "1"}).
                use crate::signal::link::Transfer;
                let (phase, done, total) = match t {
                    Transfer::Waiting => ("waiting", 0, 0),
                    Transfer::Downloading(n, of) => ("downloading", n, of),
                    Transfer::Importing(n) => ("importing", n, 0),
                };
                Ok(json!({ "type": "display_and_wait", "step_id": "history",
                    "instructions": "Keep Signal open on your phone while it sends your messages.",
                    "display_and_wait": { "type": "progress", "phase": phase, "done": done, "total": total, "skip": "skip_history" } }))
            }
            crate::signal::link::Event::Done => {
                // The link started the chat connection itself. An account linked here already
                // is known only now (the phone names it): this second device is unlinked again.
                self.sessions.lock().unwrap().remove(session_id);
                let id = self.finish_login(crate::signal::NET, slot)?;
                Ok(json!({ "type": "complete", "step_id": "done", "complete": { "user_login_id": id } }))
            }
            crate::signal::link::Event::Failed(e) => {
                self.sessions.lock().unwrap().remove(session_id);
                if !account.paired() {
                    self.sg.drop_unpaired(slot);
                }
                Err(EngineError::msg(e))
            }
        }
    }

    /// A Discord login step as the app shows it; the session remembers what it waits for.
    fn dc_step(&self, session_id: &str, s: crate::dc::Step) -> R<Value> {
        let (flow, step) = match s {
            crate::dc::Step::Mfa => ("mfa", json!({ "type": "user_input", "step_id": "mfa",
                "instructions": "The code from your authenticator app, or a backup code.",
                "user_input": { "fields": [{ "type": "2fa_code", "id": "code", "name": "Code" }] } })),
            crate::dc::Step::Captcha { sitekey, rqdata } => ("captcha", json!({ "type": "user_input", "step_id": "captcha",
                "instructions": "Discord wants to check that you're not a robot.",
                "user_input": { "fields": [{ "type": "token", "id": "discord.captcha", "name": "Captcha",
                    "description": json!({ "sitekey": sitekey, "rqdata": rqdata }).to_string() }] } })),
            crate::dc::Step::Qr(url) => ("qr", json!({ "type": "display_and_wait", "step_id": "qr",
                "instructions": "In the Discord app on another phone: Settings → Scan QR code, then scan this code.",
                "display_and_wait": { "type": "qr", "data": url } })),
            crate::dc::Step::Done => {
                let slot = self.session_slot(session_id);
                self.sessions.lock().unwrap().remove(session_id);
                let id = self.finish_login("discord", slot)?;
                return Ok(json!({ "type": "complete", "step_id": "done", "complete": { "user_login_id": id } }));
            }
        };
        if let Some(s) = self.sessions.lock().unwrap().get_mut(session_id) {
            s.flow = flow.to_string();
        }
        Ok(step)
    }

    fn next_login_step(&self, session_id: &str) -> R<String> {
        let slot = self.session_slot(session_id);
        let wa = self.wa.slot(slot).ok_or_else(login_gone)?;
        let alive = || self.sessions.lock().unwrap().contains_key(session_id);
        let ev = self.rt.block_on(wa.next_login_event(alive));
        let step = match ev {
            LoginEvent::Qr(code) => json!({ "type": "display_and_wait", "step_id": "qr",
                "instructions": "On your phone: WhatsApp → Settings → Linked devices → Link a device, then scan this code.",
                "display_and_wait": { "type": "qr", "data": code } }),
            LoginEvent::Code(code) => {
                self.link_code_again(session_id, &code);
                json!({ "type": "display_and_wait", "step_id": "code",
                    "instructions": "On your phone: WhatsApp → Settings → Linked devices → Link a device → Link with phone number instead, then type this code.",
                    "display_and_wait": { "type": "code", "data": code } })
            }
            LoginEvent::Done => {
                self.sessions.lock().unwrap().remove(session_id);
                let id = self.finish_login("whatsapp", slot)?;
                json!({ "type": "complete", "step_id": "done", "complete": { "user_login_id": id } })
            }
            // The session stays: the person can correct the number or ask for a new code with
            // the same login (cancel_login ends it).
            LoginEvent::Failed(e) => return Err(EngineError::msg(e)),
        };
        let flow = self.sessions.lock().unwrap().get(session_id).map(|s| s.flow.clone()).unwrap_or_default();
        let _ = flow;
        Ok(json!({ "session_id": session_id, "network": "whatsapp", "step": step }).to_string())
    }

    /// Downloads an https URL of a network's CDN (Instagram, Facebook, TikTok, Discord,
    /// Snapchat) into the cache, once. Other hosts are refused.
    pub(crate) fn remote_media(&self, url: &str) -> R<String> {
        let file = remote_cache_file(&self.dir, url);
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| EngineError::msg(e.to_string()))?;
        }
        // The same picture asked twice at once: the second waits and finds it in the cache.
        let _once = if file.metadata().is_ok_and(|m| m.len() > 0) { None } else { Some(DownloadOnce::take(&file.to_string_lossy())) };
        if let Some(m) = file.metadata().ok().filter(|m| m.len() > 0) {
            // Used again: kept longer by the cache's clean-up (oldest first).
            if m.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > std::time::Duration::from_secs(86_400))
                && let Ok(f) = std::fs::File::options().append(true).open(&file) {
                    let _ = f.set_modified(std::time::SystemTime::now());
                }
            return Ok(file.to_string_lossy().to_string());
        }
        static IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let busy = IN_FLIGHT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let t0 = std::time::Instant::now();
        // Pictures are public links: any account of their network fetches them.
        let u = url.to_string();
        let got = if crate::dc::is_cdn(url) {
            let dc = self.dc.main();
            self.rt.block_on(async move { dc.download(&json!({ "url": u })).await })
        } else if crate::snap::is_cdn(url) {
            let snap = self.snap.main();
            self.rt.block_on(async move { snap.fetch_cdn(&u).await }).map_err(EngineError::msg)
        } else if crate::tt::is_cdn(url) {
            let tt = self.tt.main();
            self.rt.block_on(async move { tt.fetch_cdn(&u).await })
        } else if crate::messenger::is_cdn(url) && let Some(msgr) = self.msgr.paired().into_iter().next() {
            self.rt.block_on(async move { msgr.fetch_cdn(&u).await })
        } else if crate::linkedin::is_cdn(url) && let Some(li) = self.li.paired().into_iter().next() {
            self.rt.block_on(async move { li.fetch_cdn(&u).await })
        } else if crate::slack::api::is_cdn(url) && let Some(sk) = self.sk.paired().into_iter().next() {
            self.rt.block_on(async move { sk.fetch_cdn(&u).await })
        } else if crate::ig::is_cdn(url) {
            let ig = self.ig.main();
            self.rt.block_on(async move { ig.fetch_cdn(&u).await })
        } else {
            // Any other host: never asked (links come in messages from anyone).
            Err(EngineError::msg("media not allowed"))
        };
        IN_FLIGHT.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        let data = got?;
        let fetched = t0.elapsed().as_millis();
        publish_file(&file, &data).map_err(|e| EngineError::msg(e.to_string()))?;
        // Timing, to find where pictures are slow (with how many downloads ran alongside).
        log::info!("remote media {} KB: fetch {fetched} ms, total {} ms, {busy} others in flight", data.len() / 1024, t0.elapsed().as_millis());
        Ok(file.to_string_lossy().to_string())
    }

    pub(crate) fn portal(&self, room: &str) -> R<(String, String, String)> {
        self.inbox.portal(room).ok_or_else(|| {
            log::info!("room {room} not found");
            EngineError::msg("This chat isn't here any more.")
        })
    }

    fn set_tag(&self, room: &str, tag: &str, on: bool) -> R<()> {
        let raw: String = self.inbox.db().query_row("SELECT tags FROM room WHERE room_id=?", [room], |r| r.get(0))?;
        let mut tags = tags_of(&raw);
        tags.retain(|t| t != tag);
        if on {
            tags.push(tag.to_string());
        }
        self.inbox.db().execute("UPDATE room SET tags=? WHERE room_id=?", params![json!(tags).to_string(), room])?;
        self.inbox.emit("room", room, "", "", None);
        Ok(())
    }

    // display_name: see names.rs (one fallback for every network).

    fn read_upto(&self, room: &str) -> i64 {
        self.inbox
            .db()
            .query_row(
                "SELECT CASE WHEN COALESCE((SELECT is_dm FROM room WHERE room_id = ?1), 0) = 1 THEN MAX(ev.ts) ELSE MIN(ev.ts) END
                 FROM receipt r JOIN event ev ON ev.event_id = r.event_id WHERE r.room_id = ?1 AND r.user_id != ?2",
                params![room, ME],
                |r| r.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
            .unwrap_or(0)
    }
}

fn reactions_of(db: &rusqlite::Connection, event: &str) -> rusqlite::Result<Vec<Value>> {
    let mut st = db.prepare("SELECT event_id, sender, key FROM reaction WHERE target=? ORDER BY ts")?;
    let mut out: Vec<Value> = vec![];
    for row in st.query_map([event], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))? {
        let (id, sender, key) = row?;
        let i = match out.iter().position(|o| o["key"] == key) {
            Some(i) => i,
            None => {
                out.push(json!({ "key": key, "count": 0, "mine": false, "events": [], "senders": [] }));
                out.len() - 1
            }
        };
        out[i]["count"] = json!(out[i]["count"].as_i64().unwrap_or(0) + 1);
        out[i]["events"].as_array_mut().unwrap().push(json!(id));
        out[i]["senders"].as_array_mut().unwrap().push(json!(sender));
        if sender == ME {
            out[i]["mine"] = json!(true);
            out[i]["my_event"] = json!(id);
        }
    }
    Ok(out)
}

/// For a photo, video or file message, the kind of message a caption edit carries on WhatsApp
/// (image, video or document); `None` for text and for what has no caption (stickers, voice).
fn caption_kind(inbox: &crate::inbox::Inbox, event: &str) -> Option<&'static str> {
    let raw: String = inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [event], |r| r.get(0)).ok()?;
    caption_kind_of(&serde_json::from_str(&raw).ok()?)
}

fn caption_kind_of(c: &Value) -> Option<&'static str> {
    if c["type"] == "m.sticker" || c.get("org.matrix.msc3245.voice").is_some() {
        return None;
    }
    match c["msgtype"].as_str()? {
        "m.image" => Some("image"),
        "m.video" => Some("video"),
        "m.file" => Some("document"),
        _ => None,
    }
}

/// Whether an Instagram chat's shared posts are due to be looked at again (once a minute).
fn shares_due(room: &str) -> bool {
    static LAST: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, i64>>> = std::sync::OnceLock::new();
    let now = now_ms();
    let mut last = LAST.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let due = last.get(room).is_none_or(|t| now - *t >= 60_000);
    if due {
        last.insert(room.to_string(), now);
    }
    due
}

/// What the app may offer in a chat of this network: only what the engine really does there
/// (anything missing or false is hidden by the apps, never shown then refused). A network's own
/// code narrows it further for one chat (Messenger's encrypted chats, Telegram topics, Signal
/// groups), on top of this.
///
/// Sending: `send_text`, `send_media` (photos and videos, GIFs), `send_file` (any file),
/// `send_voice` (voice notes), `send_sticker`, `location`, `contact`, `view_once`, `polls`.
/// Messages: `reply`, `reply_media` (a file or voice note as the answer: `send_file_reply`),
/// `reply_in_channel` (a thread's answer shown in the channel too), `edit`, `edit_caption`, `react`, `unsend` (one's own, for everyone),
/// `msg_info` (who read it), `pin`; WhatsApp's `events`, `group_invite`, `answers` (business
/// buttons). Calls: `call` (voice), `video_call`. The chat: `mute`,
/// `mark_unread`, `delete` (hidden here), `block`, `disappear`, `rename`, `topic`, `avatar`,
/// `members` (`add_only`: people are added, none removed), `leave`.
pub(crate) fn room_caps(network: &str, is_dm: bool) -> Value {
    let snap = crate::snap::direct_send();
    match network {
        "whatsapp" => json!({
            // Polls: off for now (the votes don't come back reliably, so a poll made here would
            // show no result). Received polls still show.
            "mute": true, "mark_unread": true, "block": is_dm, "delete": true, "disappear": true, "polls": false,
            "rename": !is_dm, "topic": !is_dm, "avatar": !is_dm, "members": !is_dm, "edit_caption": true,
            "send_text": true, "send_media": true, "send_file": true, "send_voice": true, "send_sticker": true,
            "location": true, "contact": true, "view_once": true,
            "reply": true, "edit": true, "react": true, "unsend": true, "msg_info": true, "pin": true,
            // Events (made and answered), invites to the user's groups, business answers.
            "events": true, "group_invite": true, "answers": true,
            "call": true, "video_call": true,
        }),
        // "delete" hides the chat here (every network); "leave" leaves a group on the network.
        // Instagram: no group photo yet (only its app's API sets one); voice and video calls
        // in one-to-one chats only; places go as a map link.
        "instagram" => json!({
            "mute": true, "mark_unread": true, "delete": true, "block": is_dm,
            "rename": !is_dm, "members": !is_dm, "leave": !is_dm,
            "send_text": true, "send_media": true, "send_voice": true, "send_sticker": true, "location": true,
            "reply": true, "edit": true, "react": true, "unsend": true, "pin": true,
            // Polls: off for now, like WhatsApp's (votes not read back reliably).
            "call": is_dm, "video_call": is_dm, "polls": false,
        }),
        // Telegram: narrowed by tg::groups::caps (polls, topics, groups).
        "telegram" => json!({
            "mute": true, "mark_unread": true, "delete": true, "leave": !is_dm, "edit_caption": true,
            "send_text": true, "send_media": true, "send_file": true, "send_voice": true, "send_sticker": true,
            "location": true, "view_once": true,
            "reply": true, "edit": true, "react": true, "unsend": true,
            "call": is_dm,
        }),
        "discord" => json!({
            "mute": true, "mark_unread": true, "delete": true, "leave": !is_dm, "polls": true,
            "send_text": true, "send_media": true, "send_file": true, "send_voice": true, "send_sticker": true, "location": true,
            "reply": true, "edit": true, "react": true, "unsend": true,
            "call": is_dm,
        }),
        // Snapchat: no files, no editing; Snaps have their own camera (network caps "send_snap").
        "snapchat" => json!({
            "mute": true, "mark_unread": true, "delete": true,
            "send_text": snap, "send_media": snap, "send_voice": snap, "send_sticker": snap, "location": snap,
            "reply": snap, "react": true, "unsend": true,
            // Its web client removes nobody else from a group.
            "rename": snap && !is_dm, "members": snap && !is_dm, "add_only": true, "leave": snap && !is_dm,
        }),
        // TikTok: text only; its replies and edits aren't carried.
        "tiktok" => json!({
            "mute": true, "mark_unread": true, "delete": true,
            "send_text": true, "react": true, "unsend": true,
        }),
        // LinkedIn: photos and files go as attachments, voice notes as AAC; narrowed by what
        // the chat turned off (linkedin.rs).
        "linkedin" => json!({
            "mute": true, "mark_unread": true, "delete": true,
            "rename": !is_dm, "members": !is_dm, "leave": !is_dm, "block": is_dm,
            "send_text": true, "send_media": true, "send_file": true, "send_voice": true,
            "reply": true, "edit": true, "react": true, "unsend": true,
        }),
        // Slack: narrowed by the channel's state (slack.rs).
        "slack" => json!({
            "mute": true, "mark_unread": true, "delete": is_dm, "rename": !is_dm, "topic": !is_dm, "members": !is_dm, "leave": !is_dm,
            "send_text": true, "send_media": true, "send_file": true, "send_voice": true, "location": true,
            "reply": true, "reply_media": true, "reply_in_channel": !is_dm, "edit": true, "react": true, "unsend": true,
        }),
        // Signal: one-to-one chats here, groups narrowed by the group's state (signal/groups.rs).
        "signal" => crate::signal::room_caps(is_dm),
        // Messenger: narrowed by whether the chat is end-to-end encrypted (messenger.rs).
        "messenger" => json!({
            "mute": true, "mark_unread": true, "delete": true, "block": is_dm,
            "send_text": true, "send_media": true, "send_file": true, "send_voice": true, "send_sticker": true,
            "reply": true, "edit": true, "react": true, "unsend": true,
        }),
        // SMS: text only, sent by the phone.
        "sms" => json!({ "mute": true, "mark_unread": true, "delete": true, "send_text": true }),
        // RCS through Google Messages, sent by the phone: no unsend nor edit in RCS (a message
        // is deleted for the user, on the phone too).
        "rcs" => json!({
            "mute": true, "mark_unread": true, "delete": true,
            "send_text": true, "send_media": true, "send_file": true, "send_voice": true,
            "reply": true, "react": true,
        }),
        _ => json!({ "mute": true, "mark_unread": true, "delete": true }),
    }
}

/// Lays a network's own caps for one chat over the defaults of [`room_caps`].
pub(crate) fn merge_caps(caps: &mut Value, over: Value) {
    match (caps.as_object_mut(), over) {
        (Some(c), Value::Object(o)) => c.extend(o),
        (None, over) => *caps = over,
        _ => {}
    }
}

/// Writes a cache file whole or not at all (any file there with bytes in it is taken as complete).
fn publish_file(file: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    let mut tmp = file.as_os_str().to_owned();
    tmp.push(".part");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, data).and_then(|()| std::fs::rename(&tmp, file)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Held while one file of a chat comes down: a second caller for the same file waits for it
/// (and then finds it saved) rather than downloading it again; other files are not held up.
struct DownloadOnce(String);

impl DownloadOnce {
    fn table() -> &'static (Mutex<std::collections::HashSet<String>>, std::sync::Condvar) {
        static TABLE: std::sync::OnceLock<(Mutex<std::collections::HashSet<String>>, std::sync::Condvar)> = std::sync::OnceLock::new();
        TABLE.get_or_init(Default::default)
    }

    fn take(uri: &str) -> Self {
        let (busy, done) = Self::table();
        let mut busy = busy.lock().unwrap_or_else(|e| e.into_inner());
        while busy.contains(uri) {
            busy = done.wait(busy).unwrap_or_else(|e| e.into_inner());
        }
        busy.insert(uri.to_string());
        DownloadOnce(uri.to_string())
    }
}

impl Drop for DownloadOnce {
    fn drop(&mut self) {
        let (busy, done) = Self::table();
        busy.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
        done.notify_all();
    }
}

/// Where a picture from a network's servers is kept once downloaded (its address without the
/// signature, which changes and expires).
/// Removes the files of a cache folder left unused for `max_age_s`, then the oldest until it
/// holds `max_bytes` at most.
fn prune_cache(dir: &std::path::Path, max_age_s: u64, max_bytes: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let now = std::time::SystemTime::now();
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            Some((m.modified().unwrap_or(now), m.len(), e.path()))
        })
        .collect();
    files.sort_by_key(|f| f.0);
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    let (mut removed, before) = (0, files.len());
    for (at, len, path) in files {
        let old = now.duration_since(at).map(|d| d.as_secs() > max_age_s).unwrap_or(false);
        if !old && total <= max_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
            removed += 1;
        }
    }
    if removed > 0 {
        log::info!("cache: {removed} of {before} files removed, {} MB left", total >> 20);
    }
}

pub(crate) fn remote_cache_file(data_dir: &std::path::Path, url: &str) -> PathBuf {
    let path_part = url.split('?').next().unwrap_or(url);
    let ext = path_part.rsplit('/').next().and_then(|f| f.rsplit_once('.')).filter(|(_, e)| !e.is_empty() && e.len() <= 4 && e.bytes().all(|b| b.is_ascii_alphanumeric())).map(|(_, e)| format!(".{e}")).unwrap_or_default();
    // Rotating signatures are irrelevant, but two renditions can share the exact same path.
    let query = url.split_once('?').map(|(_, q)| q).unwrap_or_default();
    let size = if crate::dc::is_cdn(url) {
        query.split('&').find(|s| s.starts_with("size="))
    } else if crate::ig::is_cdn(url) {
        query.split('&').find(|s| s.starts_with("stp="))
    } else {
        None
    };
    let variant = size.map(|s| format!("{path_part}?{s}"));
    let key = variant.as_deref().unwrap_or(path_part);
    data_dir.join("cache").join("remote").join(format!("{}{ext}", hex(&sha256(key.as_bytes())[..16])))
}

fn remote_identifier(user: &str) -> Option<String> {
    let rest = user.strip_prefix("@whatsapp_")?;
    let local = rest.split(':').next()?;
    let digits = local.split('_').next()?;
    if local.contains("s.whatsapp.net") && digits.chars().all(|c| c.is_ascii_digit()) {
        return Some(format!("+{digits}"));
    }
    None
}

/// A list's line for a message, and, when the engine wrote it (a kind of message, a notice, a
/// text it marked, see crate::said), what the apps write in their language: `{t, a?}`. Without
/// it, the line is the person's own text, shown as it is.
fn preview_of(content: &str, redacted: bool) -> (String, Option<Value>) {
    let fixed = |t: &str| (t.to_string(), Some(json!({ "t": t })));
    if redacted {
        return fixed("Message deleted");
    }
    let Ok(v) = serde_json::from_str::<Value>(content) else { return (String::new(), None) };
    let body = v["body"].as_str().unwrap_or_default();
    let caption = || if v.get("filename").is_some() && v["filename"].as_str() != Some(body) { body.to_string() } else { String::new() };
    if v["type"] == "m.sticker" {
        return fixed("💟 Sticker");
    }
    let msgtype = v["msgtype"].as_str().unwrap_or_default();
    match msgtype {
        "m.image" | "m.video" => {
            let (icon, word) = if msgtype == "m.image" { ("📷", "📷 Photo") } else { ("🎥", "🎥 Video") };
            match Some(caption()).filter(|c| !c.is_empty()) {
                Some(c) => (format!("{icon} {c}"), None),
                None => fixed(word),
            }
        }
        "m.audio" => fixed("🎤 Audio"),
        "m.file" => (format!("📎 {body}"), None),
        "m.location" => fixed("📍 Location"),
        _ => match crate::said::of(&v) {
            Some(said) => (body.to_string(), Some(said)),
            // A notice or a stand-in the engine wrote: looked up as it is (line by line).
            None if msgtype == "m.notice" || v["com.omnichat.unsupported"] == true => fixed(body),
            None => (body.to_string(), None),
        },
    }
}

/// A phone number typed in international form (+ or 00) as "+digits", without the trunk 0
/// often typed after the country code ("+41 078…", "0033 06…"): with it WhatsApp gives no
/// code and Telegram calls the number invalid. Italy and the few countries whose numbers keep
/// their 0 keep it. Any other input is returned as typed.
fn international_phone(raw: &str) -> String {
    let t = raw.trim();
    let digits: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
    let digits = match (t.starts_with('+'), digits.strip_prefix("00")) {
        (true, _) => digits.as_str(),
        (false, Some(rest)) => rest,
        _ => return t.to_string(),
    };
    // Country codes are prefix-free: the first one that matches is the number's.
    const CODES: &[&str] = &[
        "1", "7", "20", "27", "30", "31", "32", "33", "34", "36", "39", "40", "41", "43", "44", "45", "46", "47", "48", "49", "51", "52", "53",
        "54", "55", "56", "57", "58", "60", "61", "62", "63", "64", "65", "66", "81", "82", "84", "86", "90", "91", "92", "93", "94", "95",
        "98", "211", "212", "213", "216", "218", "220", "221", "222", "223", "224", "225", "226", "227", "228", "229", "230", "231", "232",
        "233", "234", "235", "236", "237", "238", "239", "240", "241", "242", "243", "244", "245", "248", "249", "250", "251", "252", "253",
        "254", "255", "256", "257", "258", "260", "261", "262", "263", "264", "265", "266", "267", "268", "269", "291", "297", "298", "299",
        "350", "351", "352", "353", "354", "355", "356", "357", "358", "359", "370", "371", "372", "373", "374", "375", "376", "377", "378",
        "379", "380", "381", "382", "383", "385", "386", "387", "389", "420", "421", "423", "501", "502", "503", "504", "505", "506", "507",
        "508", "509", "590", "591", "592", "593", "594", "595", "596", "597", "598", "599", "670", "673", "674", "675", "676", "677", "678",
        "679", "680", "685", "686", "687", "688", "689", "691", "692", "850", "852", "853", "855", "856", "880", "886", "960", "961", "962",
        "963", "964", "965", "966", "967", "968", "970", "971", "972", "973", "974", "975", "976", "977", "992", "993", "994", "995", "996",
        "998",
    ];
    const KEEPS_ZERO: &[&str] = &["39", "378", "379", "225", "242"];
    match CODES.iter().find(|c| digits.starts_with(**c)) {
        Some(code) if !KEEPS_ZERO.contains(code) && digits[code.len()..].starts_with('0') => {
            format!("+{code}{}", digits[code.len()..].trim_start_matches('0'))
        }
        _ => format!("+{digits}"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn picture_cache_separates_resolutions_but_not_signatures() {
        let file = |url| super::remote_cache_file(std::path::Path::new("data"), url);
        let small = file("https://cdninstagram.com/avatar.jpg?stp=s150&sig=a");
        assert_eq!(small, file("https://cdninstagram.com/avatar.jpg?sig=b&stp=s150"));
        assert_ne!(small, file("https://cdninstagram.com/avatar.jpg?stp=s1080"));
        assert_ne!(file("https://cdn.discordapp.com/avatars/12/x.png?size=256"),
                   file("https://cdn.discordapp.com/avatars/12/x.png?size=1024"));
    }

    #[test]
    fn phone_numbers_lose_the_trunk_zero_after_their_country_code() {
        use super::international_phone as p;
        assert_eq!(p("+41 078 000 45 67"), "+41780004567");
        assert_eq!(p("0033 06 12 34 56 78"), "+33612345678");
        assert_eq!(p("+33 6 12 34 56 78"), "+33612345678");
        assert_eq!(p("+39 06 1234 5678"), "+390612345678");
        assert_eq!(p("+1 (212) 555-1234"), "+12125551234");
        assert_eq!(p("+225 07 12 34 56 78"), "+2250712345678");
        // Not international: left as typed (WhatsApp then asks for the country code).
        assert_eq!(p(" 0780004567 "), "0780004567");
    }

    use super::*;
    use crate::inbox::NewMessage;

    struct Sink(Mutex<Vec<String>>);
    impl ChangeListener for Sink {
        fn on_change(&self, change_json: String) {
            self.0.lock().unwrap().push(change_json);
        }
    }

    #[test]
    fn one_download_per_file_at_a_time() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let at_once = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let (at_once, most) = (at_once.clone(), most.clone());
                std::thread::spawn(move || {
                    let _one = DownloadOnce::take("mxc://test/same-snap");
                    let n = at_once.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(n, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    at_once.fetch_sub(1, Ordering::SeqCst);
                })
            })
            .collect();
        // Another file is never held up by the one coming down.
        let started = std::time::Instant::now();
        drop(DownloadOnce::take("mxc://test/other-snap"));
        assert!(started.elapsed() < std::time::Duration::from_millis(15));
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(most.load(Ordering::SeqCst), 1, "the same file came down twice at once");
        assert!(DownloadOnce::table().0.lock().unwrap().is_empty(), "nothing left in flight");
    }

    #[test]
    fn cache_keeps_the_newest_files_under_the_limit() {
        let dir = std::env::temp_dir().join(format!("omnicore-cache-{}", session_id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (i, name) in ["a", "b", "c"].iter().enumerate() {
            let p = dir.join(name);
            std::fs::write(&p, vec![0u8; 1000]).unwrap();
            let t = std::time::SystemTime::now() - std::time::Duration::from_secs(3600 * (3 - i as u64));
            std::fs::File::options().append(true).open(&p).unwrap().set_modified(t).unwrap();
        }
        super::prune_cache(&dir, 86_400, 2000);
        assert!(!dir.join("a").exists(), "the oldest goes first");
        assert!(dir.join("b").exists() && dir.join("c").exists());
        super::prune_cache(&dir, 60, 1 << 30);
        assert!(!dir.join("b").exists() && !dir.join("c").exists(), "unused for too long");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn several_accounts_per_network() {
        use crate::accounts::Account;
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        let open = || Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        let e = open();
        // A chat filed before its account was known (one account, older versions).
        let (old, _) = e.inbox.room_for("telegram", "", "777", true, "Old");
        e.inbox.set_setting("tg.me", "500");
        // The first Instagram account, as older versions kept it; then a second one.
        e.inbox.set_setting("ig.cookies", "sessionid=a; ds_user_id=1");
        e.inbox.set_setting("ig.user_id", "1");
        let second = e.ig.free();
        assert_eq!(second.slot(), 1);
        e.inbox.set_setting("ig#1.cookies", "sessionid=b; ds_user_id=2");
        e.inbox.set_setting("ig#1.user_id", "2");
        let (a, _) = e.inbox.room_for("instagram", "1", "k|l", true, "Same person");
        let (b, _) = e.inbox.room_for("instagram", "2", "k|l", true, "Same person");
        assert_ne!(a, b, "each account has its own chat with the same person");
        assert_eq!(e.ig_of(&a).me().as_deref(), Some("1"));
        assert_eq!(e.ig_of(&b).me().as_deref(), Some("2"));
        drop(e);

        // Opened again: both accounts are there, and the old chat is the first account's.
        let e = open();
        assert_eq!(e.ig.paired().len(), 2);
        let nets: Value = serde_json::from_str(&e.networks().unwrap()).unwrap();
        let ig = nets.as_array().unwrap().iter().find(|n| n["id"] == "instagram").unwrap();
        assert_eq!(ig["logins"].as_array().unwrap().len(), 2);
        assert_eq!(e.login_of(&old), "500");

        // The same account logged in twice is refused, and its slot forgotten.
        let again = e.ig.free();
        e.inbox.set_setting(&again.skey("cookies"), "sessionid=c");
        e.inbox.set_setting(&again.skey("user_id"), "2");
        assert!(e.finish_login("instagram", again.slot()).is_err());
        assert_eq!(e.ig.paired().len(), 2);

        // Logging out the second one leaves the first, and its chats only.
        e.logout("instagram".into(), "2".into()).unwrap();
        assert_eq!(e.ig.paired().len(), 1);
        assert!(e.inbox.portal(&b).is_none());
        assert!(e.inbox.portal(&a).is_some());
        assert_eq!(e.ig.main().me().as_deref(), Some("1"));
        assert_eq!(e.inbox.setting("slots.instagram").as_deref(), Some("0"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn several_messenger_accounts() {
        use crate::accounts::Account;
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        let open = || Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        let e = open();
        // The first account under the keys it always had; a second one in slot 1.
        e.inbox.set_setting("msgr.cookies", "c_user=100; xs=a");
        e.inbox.set_setting("msgr.fbid", "100");
        assert_eq!(e.msgr.main().me().as_deref(), Some("100"));
        let second = e.msgr.free();
        assert_eq!(second.slot(), 1);
        assert_eq!(second.key("cookies"), "msgr#1.cookies");
        assert!(!second.paired(), "a new slot doesn't see the first account's session");
        e.inbox.set_setting("msgr#1.cookies", "c_user=200; xs=b");
        e.inbox.set_setting("msgr#1.fbid", "200");
        // A group both accounts are in: one chat each, each sent from its own account.
        let (a, _) = e.inbox.room_for("messenger", "100", "556", false, "G");
        let (b, _) = e.inbox.room_for("messenger", "200", "556", false, "G");
        assert_ne!(a, b);
        assert_eq!(e.msgr_of(&a).slot(), 0);
        assert_eq!(e.msgr_of(&b).slot(), 1);
        assert_eq!(e.msgr_of(&b).key("older.x"), "msgr#1.older.x");
        drop(e);

        let e = open();
        assert_eq!(e.msgr.paired().len(), 2);
        let nets: Value = serde_json::from_str(&e.networks().unwrap()).unwrap();
        let m = nets.as_array().unwrap().iter().find(|n| n["id"] == "messenger").unwrap();
        let ids: Vec<&str> = m["logins"].as_array().unwrap().iter().filter_map(|l| l["id"].as_str()).collect();
        assert_eq!(ids, ["100", "200"]);
        assert_eq!(crate::messenger::cookie_fbid("c_user=200; xs=b").as_deref(), Some("200"));

        // Logging out the second one leaves the first, its session and its chats.
        e.logout("messenger".into(), "200".into()).unwrap();
        assert_eq!(e.msgr.paired().len(), 1);
        assert!(e.inbox.portal(&b).is_none());
        assert!(e.inbox.portal(&a).is_some());
        assert_eq!(e.inbox.setting("msgr.cookies").as_deref(), Some("c_user=100; xs=a"));
        assert_eq!(e.inbox.setting("slots.messenger").as_deref(), Some("0"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn labs_are_off_until_turned_on_and_odd_json_is_refused() {
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        // The login as the Instagram app is no longer a Labs feature: every typed login is one.
        assert_eq!(serde_json::from_str::<Value>(&e.labs()).unwrap(), json!({"messenger_backup": false}));
        assert!(e.set_lab("instagram_native".into(), true).is_err());
        assert!(!e.lab("messenger_backup"));
        e.set_lab("messenger_backup".into(), true).unwrap();
        assert!(e.lab("messenger_backup"));
        e.set_lab("messenger_backup".into(), false).unwrap();
        assert!(!e.lab("messenger_backup"));
        assert!(e.set_lab("anything".into(), true).is_err());
        // Ghost settings and popup requests that are not objects: an error, not a panic.
        for bad in ["5", "[]", "\"x\"", "null"] {
            assert!(e.set_ghost(bad.into()).is_err(), "{bad}");
            assert!(e.server_popups(bad.into()).is_err(), "{bad}");
        }
        e.inbox.set_setting("ghost", "[1]");
        assert!(e.ghost().is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn whatsapp_pairing_completes_before_reconnect_even_for_a_known_number() {
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        let wa = e.wa.slot(0).unwrap();
        for flow in ["phone", "qr"] {
            let id = session_id();
            e.new_session(id.clone(), LoginSession { network: "whatsapp".into(), flow: flow.into(), slot: 0 });
            e.rt.block_on(wa.simulate_pair_success());
            let result: Value = serde_json::from_str(&e.wait_login(id.clone()).unwrap()).unwrap();
            assert_eq!(result["step"]["type"], "complete");
            assert_eq!(result["step"]["complete"]["user_login_id"], "15550100000@s.whatsapp.net");
            assert!(wa.paired());
            assert!(e.session(&id).is_err());
        }
        drop(e);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_second_login_on_the_same_slot_ends_the_first() {
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        let s = |slot| LoginSession { network: "whatsapp".into(), flow: "qr".into(), slot };
        e.new_session("a".into(), s(1));
        e.new_session("b".into(), s(1));
        e.new_session("c".into(), s(2));
        let mut left: Vec<String> = e.sessions.lock().unwrap().keys().cloned().collect();
        left.sort();
        assert_eq!(left, vec!["b".to_string(), "c".to_string()]);
        // A login whose slot is gone is never continued on the first account.
        assert!(e.wa.slot(7).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn several_tiktok_accounts() {
        use crate::accounts::Account;
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        // The first account under the keys it always had; a second one in slot 1.
        e.inbox.set_setting("tt.cookies", "sessionid=a");
        e.inbox.set_setting("tt.user_id", "11");
        e.inbox.set_setting("tt.read.0:1:11:22", "5");
        let second = e.tt.free();
        assert_eq!(second.slot(), 1);
        assert!(!second.paired());
        e.inbox.set_setting("tt#1.cookies", "sessionid=b");
        e.inbox.set_setting("tt#1.user_id", "22");
        // The two accounts writing to each other: one conversation, a chat on each side.
        let (a, _) = e.inbox.room_for("tiktok", "11", "0:1:11:22", true, "B");
        let (b, _) = e.inbox.room_for("tiktok", "22", "0:1:11:22", true, "A");
        assert_ne!(a, b);
        assert_eq!(e.tt_of(&a).me().as_deref(), Some("11"));
        assert_eq!(e.tt_of(&b).me().as_deref(), Some("22"));
        assert_eq!(e.tt_of(&b).key("read.0:1:11:22"), "tt#1.read.0:1:11:22", "each side reads at its own pace");
        // The social side follows the web view's login (the last one), else the first account.
        assert_eq!(e.tt_social().slot(), 0);
        e.inbox.set_setting(TT_SOCIAL, "1");
        assert_eq!(e.tt_social().slot(), 1);

        // The same account logged in twice is refused, and its slot forgotten.
        let again = e.tt.free();
        e.inbox.set_setting(&again.key("cookies"), "sessionid=c");
        e.inbox.set_setting(&again.key("user_id"), "22");
        assert!(e.finish_login("tiktok", again.slot()).is_err());
        assert_eq!(e.tt.paired().len(), 2);

        // Logging out the second one leaves the first, and its chats only.
        e.inbox.set_setting("tt#1.read.0:1:11:22", "7");
        e.logout("tiktok".into(), "22".into()).unwrap();
        assert_eq!(e.tt.paired().len(), 1);
        assert!(e.inbox.portal(&b).is_none());
        assert!(e.inbox.setting("tt#1.read.0:1:11:22").is_none() && e.inbox.setting("tt#1.cookies").is_none(), "its own marks go");
        assert_eq!(e.inbox.setting("tt.cookies").as_deref(), Some("sessionid=a"));
        assert!(e.inbox.portal(&a).is_some());
        assert_eq!(e.inbox.setting("tt.read.0:1:11:22").as_deref(), Some("5"));
        assert_eq!(e.tt_social().slot(), 0);
        assert_eq!(e.inbox.setting("slots.tiktok").as_deref(), Some("0"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_account() {
        use crate::accounts::Account;
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("snapchat-session.json"), r#"{"id":"aaa","cookies":"x"}"#).unwrap();
        std::fs::write(dir.join("snapchat-session-1.json"), r#"{"id":"bbb","cookies":"y"}"#).unwrap();
        let open = || Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        let e = open();
        e.inbox.set_setting("slots.snapchat", "0,1");
        drop(e);
        let e = open();
        let default_of = |e: &Engine| -> Vec<String> {
            let nets: Value = serde_json::from_str(&e.networks().unwrap()).unwrap();
            let n = nets.as_array().unwrap().iter().find(|n| n["id"] == "snapchat").unwrap().clone();
            n["logins"].as_array().unwrap().iter().filter(|l| l["default"] == true).filter_map(|l| l["id"].as_str().map(String::from)).collect()
        };
        // None chosen: the first one.
        assert_eq!(e.default_account("snapchat".into()), "aaa");
        assert_eq!(default_of(&e), ["aaa"]);
        // The second one chosen: used when no account is named, and kept after a restart.
        assert!(e.set_default_account("snapchat".into(), "zzz".into()).is_err());
        e.set_default_account("snapchat".into(), "bbb".into()).unwrap();
        assert_eq!(e.snap.main().login_id().as_deref(), Some("bbb"));
        assert_eq!(e.snap.of("").slot(), 1);
        // A chat of an older version (filed under no account) stays the first account's.
        assert_eq!(e.snap.of_room("").slot(), 0);
        drop(e);
        let e = open();
        assert_eq!(e.default_account("snapchat".into()), "bbb");
        assert_eq!(default_of(&e), ["bbb"]);
        // An account no longer here: an error, never the main one logged out in its place.
        assert!(e.logout("snapchat".into(), "zzz".into()).is_err());
        assert!(e.snap.of("zzz").login_id().is_none());
        assert_eq!(e.snap.paired().len(), 2);
        // Logged out: the first one stands in, and the choice is forgotten.
        e.logout("snapchat".into(), "bbb".into()).unwrap();
        assert_eq!(e.default_account("snapchat".into()), "aaa");
        assert_eq!(default_of(&e), ["aaa"]);
        assert_eq!(e.inbox.setting("default.snapchat").unwrap_or_default(), "");
        assert!(e.set_default_account("sms".into(), "".into()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn several_snapchat_accounts() {
        use crate::accounts::Account;
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        std::fs::create_dir_all(&dir).unwrap();
        // The first account in the files it always had; a second one as slot 1 keeps it.
        std::fs::write(dir.join("snapchat-session.json"), r#"{"id":"aaa","cookies":"x"}"#).unwrap();
        std::fs::write(dir.join("snapchat-session-1.json"), r#"{"id":"bbb","cookies":"y"}"#).unwrap();
        let open = || Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        let e = open();
        assert_eq!(e.snap.paired().len(), 1, "slot 1 isn't listed yet");
        e.inbox.set_setting("slots.snapchat", "0,1");
        drop(e);
        let e = open();
        assert_eq!(e.snap.paired().len(), 2);
        assert_eq!(e.snap.main().login_id().as_deref(), Some("aaa"));
        let nets: Value = serde_json::from_str(&e.networks().unwrap()).unwrap();
        let n = nets.as_array().unwrap().iter().find(|n| n["id"] == "snapchat").unwrap();
        let ids: Vec<&str> = n["logins"].as_array().unwrap().iter().filter_map(|l| l["id"].as_str()).collect();
        assert_eq!(ids, ["aaa", "bbb"]);
        // A group both accounts are in: one chat each, each written from its own account.
        let (a, _) = e.inbox.room_for("snapchat", "aaa", "g1", false, "G");
        let (b, _) = e.inbox.room_for("snapchat", "bbb", "g1", false, "G");
        assert_eq!(e.snap_of(&a).slot(), 0);
        assert_eq!(e.snap_of(&b).slot(), 1);
        // A new login goes to a new slot, with files of its own.
        assert_eq!(e.snap.free().slot(), 2);
        e.cancel_login(String::new());
        e.snap.drop_unpaired(2);

        // Logging out the second one leaves the first, its session file, chats and settings.
        e.inbox.set_setting("snap.sync.bbb", "{}");
        e.inbox.set_setting("snap.sync.aaa", "{}");
        e.inbox.set_setting("snap#1.browser", "linux/140");
        assert!(e.inbox.setting("snap#1.browser").is_some());
        e.logout("snapchat".into(), "bbb".into()).unwrap();
        assert_eq!(e.snap.paired().len(), 1);
        assert!(dir.join("snapchat-session.json").exists());
        assert!(!dir.join("snapchat-session-1.json").exists());
        assert!(!dir.join("snapchat-fidelius-1.json").exists());
        assert!(e.inbox.portal(&b).is_none() && e.inbox.portal(&a).is_some());
        assert!(e.inbox.setting("snap.sync.bbb").is_none() && e.inbox.setting("snap#1.browser").is_none());
        assert!(e.inbox.setting("snap.sync.aaa").is_some(), "the other account keeps its own");
        assert_eq!(e.inbox.setting("slots.snapchat").as_deref(), Some("0"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn captions_of_photos_videos_and_files_only() {
        assert_eq!(caption_kind_of(&json!({ "msgtype": "m.image", "body": "x" })), Some("image"));
        assert_eq!(caption_kind_of(&json!({ "msgtype": "m.video", "body": "x" })), Some("video"));
        assert_eq!(caption_kind_of(&json!({ "msgtype": "m.file", "body": "a.pdf" })), Some("document"));
        assert_eq!(caption_kind_of(&json!({ "msgtype": "m.image", "type": "m.sticker", "body": "Sticker" })), None);
        assert_eq!(caption_kind_of(&json!({ "msgtype": "m.text", "body": "hi" })), None);
        assert_eq!(caption_kind_of(&json!({ "msgtype": "m.audio", "body": "Voice message", "org.matrix.msc3245.voice": {} })), None);
        let mut c = json!({ "msgtype": "m.file", "body": "a.pdf", "filename": "a.pdf" });
        crate::inbox::set_caption(&mut c, " Here ");
        assert_eq!((c["body"].as_str(), c["caption"].as_str()), (Some("Here"), Some("Here")));
        crate::inbox::set_caption(&mut c, "");
        assert_eq!(c["body"], "a.pdf");
        assert!(c.get("caption").is_none());
    }

    #[test]
    fn discord_requires_a_known_target_for_replies_only() {
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        assert!(e.text_reply("discord", "chat", "missing").is_err());
        assert!(e.text_reply("discord", "chat", "").unwrap().is_none());
        drop(e);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_connection_failures_are_retried() {
        assert!(super::connection_error("error sending request for url (https://i.instagram.com/)"));
        assert!(super::connection_error("WhatsApp: not connected"));
        // Taken or maybe taken: never sent twice.
        assert!(!super::connection_error("operation timed out"));
        assert!(!super::connection_error("Discord: Missing Permissions"));
    }

    #[test]
    fn instagram_login_as_the_app_asks_for_its_codes_in_the_app() {
        use crate::ig::native::{LoginOutcome, Native, Pending, PendingKind};
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        let v: Value = serde_json::from_str(&e.start_login("instagram".into(), "".into()).unwrap()).unwrap();
        let sid = v["session_id"].as_str().unwrap().to_string();
        let slot = e.session_slot(&sid);
        let native = || Arc::new(Native::new(e.inbox.clone(), slot).unwrap());
        // Two-factor by text: the web login's code step, its flow the app's.
        let two_step = Pending::for_test(PendingKind::TwoStep { context: "c".into(), method: "sms".into() });
        let step = e.ig_native_outcome(&sid, slot, native(), "someone", LoginOutcome::Code(two_step)).unwrap();
        assert_eq!(step["step_id"], "2fa");
        assert_eq!(step["user_input"]["fields"][0]["type"], "2fa_code");
        assert_eq!(step["user_input"]["fields"][0]["backup"], true);
        assert!(step["instructions"].as_str().unwrap().contains("text message"));
        assert_eq!(e.session_flow(&sid), NATIVE_CODE);
        // An empty code: refused before anything is sent, the same step stays.
        let err = e.submit_login(sid.clone(), json!({"code": " "}).to_string()).unwrap_err();
        assert!(err.to_string().contains("Enter the code"));
        assert_eq!(e.session_flow(&sid), NATIVE_CODE);
        assert!(e.ig_native_logins.lock().unwrap().contains_key(&sid));
        // The authenticator app's code; a code sent by email has no backup code.
        let totp = ig_native_code_step(&PendingKind::TwoStep { context: "c".into(), method: "totp".into() });
        assert!(totp["instructions"].as_str().unwrap().contains("authenticator"));
        let emailed = Pending::for_test(PendingKind::ProfileCode { context: "p".into() });
        let step = e.ig_native_outcome(&sid, slot, native(), "someone", LoginOutcome::Code(emailed)).unwrap();
        assert_eq!(step["step_id"], "2fa");
        assert!(step["user_input"]["fields"][0].get("backup").is_none());
        assert!(matches!(e.ig_native_logins.lock().unwrap()[&sid].pending.kind, PendingKind::ProfileCode { .. }));
        // A check the app can't take: Instagram's page, the pending code forgotten.
        let step = e.ig_native_outcome(&sid, slot, native(), "someone", LoginOutcome::Checkpoint { raw: json!({}) }).unwrap();
        assert_eq!(step["type"], "cookies");
        assert_eq!(step["cookies"]["url"], "https://www.instagram.com/accounts/login/");
        assert_eq!(e.session_flow(&sid), "cookies");
        assert!(!e.ig_native_logins.lock().unwrap().contains_key(&sid));
        // Instagram's refusal: its words, the form as it was.
        let v: Value = serde_json::from_str(&e.start_login("instagram".into(), "".into()).unwrap()).unwrap();
        let sid = v["session_id"].as_str().unwrap().to_string();
        let err = e.ig_native_outcome(&sid, slot, native(), "someone", LoginOutcome::Refused("Wrong password.".into())).unwrap_err();
        assert_eq!(err.to_string(), "Wrong password.");
        assert_eq!(e.session_flow(&sid), "password");
        // A code step left behind: cancelling the login forgets it.
        let p = Pending::for_test(PendingKind::ProfileCode { context: "p".into() });
        e.ig_native_outcome(&sid, slot, native(), "someone", LoginOutcome::Code(p)).unwrap();
        e.cancel_login(sid.clone());
        assert!(!e.ig_native_logins.lock().unwrap().contains_key(&sid));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn instagram_login_in_the_app_falls_back_to_the_page() {
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        let v: Value = serde_json::from_str(&e.start_login("instagram".into(), "".into()).unwrap()).unwrap();
        assert_eq!(v["step"]["type"], "user_input");
        assert_eq!(v["step"]["user_input"]["fields"][0]["id"], "username");
        let sid = v["session_id"].as_str().unwrap().to_string();
        assert_eq!(e.session_flow(&sid), "password");
        // A two-factor answer asks for the code…
        let step = e.ig_step(&sid, 0, crate::ig_login::Step::TwoFactor { totp: true, sms: false, whatsapp: false, phone: String::new() }).unwrap();
        assert_eq!(step["user_input"]["fields"][0]["type"], "2fa_code");
        assert_eq!(e.session_flow(&sid), "2fa");
        // …and a checkpoint opens Instagram's page with the login's cookies.
        let web = crate::ig_login::Step::Web {
            url: "https://www.instagram.com/challenge/action/AX1/".into(),
            cookies: vec![("csrftoken".into(), "c".into())],
            reason: "checkpoint".into(),
        };
        let step = e.ig_step(&sid, 0, web).unwrap();
        assert_eq!(step["type"], "cookies");
        assert_eq!(step["cookies"]["url"], "https://www.instagram.com/challenge/action/AX1/");
        assert_eq!(step["cookies"]["initial_cookies"][0]["name"], "csrftoken");
        // As the browser that started the login, not the phone's WebView.
        assert!(step["cookies"]["user_agent"].as_str().is_some_and(|ua| ua.starts_with("Mozilla/5.0")));
        assert_eq!(e.session_flow(&sid), "cookies");
        let v: Value = serde_json::from_str(&e.start_login("instagram".into(), "cookies".into()).unwrap()).unwrap();
        assert_eq!(v["step"]["type"], "cookies");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn whatsapp_mentions_show_names() {
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "123@g.us", false, "Groupe");
        let bob = Inbox::user_id("whatsapp", "41790000001@s.whatsapp.net");
        e.inbox.set_profile(&bob, "Bob", "");
        let lid = Inbox::user_id("whatsapp", "999@lid");
        let mut c = json!({ "msgtype": "m.text", "body": "salut @41790000001 et @999 !",
            "com.omnichat.mentions": { "41790000001": bob, "999": lid } });
        e.render_mentions(&room, &mut c);
        // A LID never shows its digits: "Someone" (names.rs) until its number is known.
        assert_eq!(c["body"], "salut @Bob et @Someone !");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapchat_read_receipt_targets_only_new_incoming_chat() {
        let dir = std::env::temp_dir().join(format!("omnicore-test-snap-read-{}", session_id()));
        let e = Engine::open(dir.to_string_lossy().into(), Arc::new(Sink(Mutex::new(vec![])))).unwrap();
        let (room, _) = e.inbox.room_for("snapchat", "", "11111111-2222-3333-4444-000000000001", true, "Ana");
        let add = |id: &str, mine: bool, ts: i64, content: Value| {
            e.inbox.add_message("snapchat", NewMessage {
                room: &room, remote_id: id, remote_sender: if mine { "me" } else { "bob" },
                mine, ts, content, status: "", live: true,
            }).unwrap();
        };
        let text = || json!({"msgtype":"m.text","body":"hi"});
        add("10", false, 1000, text());
        add("11", false, 1100, json!({"msgtype":"m.image","com.omnichat.view_once":"phone_only"}));
        add("12", false, 1200, json!({"msgtype":"m.video","com.omnichat.snap":{"kind":"video"}}));
        add("13", false, 1300, json!({"msgtype":"m.text","com.omnichat.snap":{"kind":"encrypted"}}));
        add("14", true, 1400, text());
        add("15/part", false, 1500, text());
        add("16", false, 1600, json!({"msgtype":"m.notice","body":"notice"}));
        assert_eq!(e.snap_chat_read_target(&room, 0).unwrap(), Some(10));
        assert_eq!(e.snap_chat_read_target(&room, 1000).unwrap(), None);
        add("17", false, 1700, text());
        assert_eq!(e.snap_chat_read_target(&room, 1000).unwrap(), Some(17));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A Snapchat chat says whether it holds a chat at all (`has_chat`): one whose latest thing
    /// is a Snap still has its texts, one of Snaps only has none.
    #[test]
    fn a_snapchat_chat_says_whether_it_holds_a_chat() {
        let dir = std::env::temp_dir().join(format!("omnicore-test-haschat-{}", session_id()));
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let e = Engine::open(dir.to_string_lossy().into(), sink.clone()).unwrap();
        let snap = |room: &str, id: &str, ts: i64, content: Value| {
            e.inbox.add_message("snapchat", NewMessage { room, remote_id: id, remote_sender: "bob", mine: false, ts, content, status: "", live: true }).unwrap();
        };
        let a_snap = || json!({ "msgtype": "m.image", "body": "Snap", "com.omnichat.view_once": "replayed", "com.omnichat.snap": { "kind": "photo" } });
        let (talk, _) = e.inbox.room_for("snapchat", "", "11111111-2222-3333-4444-000000000001", true, "Ana");
        snap(&talk, "1", 1000, json!({ "msgtype": "m.text", "body": "salut", "com.omnichat.snap": {} }));
        snap(&talk, "2", 2000, a_snap());
        let (snaps, _) = e.inbox.room_for("snapchat", "", "11111111-2222-3333-4444-000000000002", true, "Ben");
        snap(&snaps, "3", 1500, a_snap());
        snap(&snaps, "4", 1600, json!({ "msgtype": "m.notice", "body": "Took a screenshot of a Snap!" }));
        let rooms: Value = serde_json::from_str(&e.list_rooms("snapchat".into(), 0, false).unwrap()).unwrap();
        let row = |id: &str| rooms.as_array().unwrap().iter().find(|r| r["id"] == id).unwrap().clone();
        assert_eq!((row(&talk)["has_chat"].as_bool(), row(&talk)["last_is_snap"].as_bool()), (Some(true), Some(true)));
        assert_eq!((row(&snaps)["has_chat"].as_bool(), row(&snaps)["last_is_snap"].as_bool()), (Some(false), Some(true)));
        // When the last chat was: neither the Snap after it nor a notice about one counts.
        assert_eq!((row(&talk)["last_chat_ts"].as_i64(), row(&snaps)["last_chat_ts"].as_i64()), (Some(1000), Some(0)));
        drop(e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inbox_answers_like_the_go_engine() {
        let dir = std::env::temp_dir().join(format!("omnicore-test-{}", session_id()));
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let e = Engine::open(dir.to_string_lossy().into(), sink.clone()).unwrap();
        let (room, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33611111111@s.whatsapp.net", true, "Alice");
        let first = e.inbox.add_message("whatsapp", NewMessage { room: &room, remote_id: "A1", remote_sender: "33611111111@s.whatsapp.net", mine: false, ts: 1000, content: json!({"msgtype": "m.text", "body": "salut"}), status: "", live: true }).unwrap();
        e.inbox.set_profile(&Inbox::user_id("whatsapp", "33611111111@s.whatsapp.net"), "Alice", "");
        e.inbox.react("whatsapp", &room, "A1", "", true, "👍", 1100);
        e.inbox.edit(&room, "A1", json!({"msgtype": "m.text", "body": "salut toi"}), 1200);
        let rooms: Value = serde_json::from_str(&e.list_rooms(String::new(), 0, false).unwrap()).unwrap();
        assert_eq!(rooms[0]["name"], "Alice");
        assert_eq!(rooms[0]["unread"], 1);
        assert_eq!(rooms[0]["preview"], "salut toi");
        // Archived chats are told apart before the limit; pinned ones come first; one chat
        // reads on its own, even before its first message.
        let (other, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33622222222@s.whatsapp.net", true, "Bob");
        e.inbox.add_message("whatsapp", NewMessage { room: &other, remote_id: "B1", remote_sender: "33622222222@s.whatsapp.net", mine: false, ts: 2000, content: json!({"msgtype": "m.text", "body": "yo"}), status: "", live: true }).unwrap();
        e.set_archived(other.clone(), true).unwrap();
        let one: Value = serde_json::from_str(&e.list_rooms(String::new(), 1, false).unwrap()).unwrap();
        assert_eq!(one[0]["name"], "Alice");
        let arch: Value = serde_json::from_str(&e.list_rooms(String::new(), 1, true).unwrap()).unwrap();
        assert_eq!(arch[0]["name"], "Bob");
        e.set_archived(other.clone(), false).unwrap();
        e.set_pinned(room.clone(), true).unwrap();
        let all: Value = serde_json::from_str(&e.list_rooms(String::new(), 0, false).unwrap()).unwrap();
        assert_eq!(all[0]["name"], "Alice");
        let (empty, _) = e.inbox.room_for("whatsapp", "33600000000@s.whatsapp.net", "33633333333@s.whatsapp.net", true, "Carol");
        let got: Value = serde_json::from_str(&e.get_room(empty).unwrap()).unwrap();
        assert_eq!(got["name"], "Carol");
        let none: Value = serde_json::from_str(&e.get_room("!nope:omni.local".into()).unwrap()).unwrap();
        assert!(none.get("id").is_none());
        e.set_pinned(room.clone(), false).unwrap();
        let tl: Value = serde_json::from_str(&e.timeline(room.clone(), 0, 0).unwrap()).unwrap();
        assert_eq!(tl[0]["id"], first.as_str());
        assert_eq!(tl[0]["sender_name"], "Alice");
        assert_eq!(tl[0]["edited"], true);
        assert_eq!(tl[0]["reactions"][0]["key"], "👍");
        assert_eq!(tl[0]["reactions"][0]["mine"], true);
        // Deleted by Alice: kept, and shown (development build = premium).
        e.inbox.redact(&room, "A1");
        let tl: Value = serde_json::from_str(&e.timeline(room.clone(), 0, 0).unwrap()).unwrap();
        assert_eq!(tl[0]["redacted"], true);
        assert_eq!(tl[0]["kept"]["body"], "salut toi");
        // Scheduled messages, media page, export, delete here.
        let id = e.schedule_message(room.clone(), "plus tard".into(), String::new(), String::new(), now_ms() + 60_000).unwrap();
        let sch: Value = serde_json::from_str(&e.scheduled(room.clone()).unwrap()).unwrap();
        assert_eq!(sch[0]["id"], id);
        assert!(e.next_scheduled() > now_ms());
        e.edit_scheduled(id, "encore plus tard".into(), 0).unwrap();
        e.cancel_scheduled(id).unwrap();
        assert_eq!(e.next_scheduled(), 0);
        e.inbox.add_message("whatsapp", NewMessage { room: &room, remote_id: "A2", remote_sender: "33611111111@s.whatsapp.net", mine: false, ts: 1300, content: json!({"msgtype": "m.image", "body": "photo", "url": "mxc://omni.local/x"}), status: "", live: true }).unwrap();
        let media: Value = serde_json::from_str(&e.room_media(room.clone(), "media".into(), 0, 0).unwrap()).unwrap();
        assert_eq!(media[0]["content"]["body"], "photo");
        let export = e.export_chat(room.clone()).unwrap();
        assert!(std::fs::read_to_string(&export).unwrap().contains("Alice: <photo omitted>"));
        // Polls: each person's latest answer counts.
        let poll = e.inbox.add_message("whatsapp", NewMessage { room: &room, remote_id: "P1", remote_sender: "33611111111@s.whatsapp.net", mine: false, ts: 1400, content: crate::wa::poll_content("Pizza ?", &["Oui".into(), "Non".into()], 1), status: "", live: true }).unwrap();
        e.inbox.poll_response(&room, &poll, "@whatsapp_a:omni.local", &["0".into()], 1500);
        e.inbox.poll_response(&room, &poll, "@whatsapp_a:omni.local", &["1".into()], 1600);
        e.inbox.poll_response(&room, &poll, ME, &["1".into()], 1700);
        let votes: Value = serde_json::from_str(&e.poll_votes(poll.clone()).unwrap()).unwrap();
        assert_eq!(votes["counts"]["1"], 2);
        assert_eq!(votes["voters"], 2);
        assert_eq!(votes["mine"][0], "1");
        // Local features.
        e.set_pinned(room.clone(), true).unwrap();
        e.set_draft(room.clone(), "brouillon".into()).unwrap();
        assert_eq!(e.draft(room.clone()), "brouillon");
        let rooms: Value = serde_json::from_str(&e.list_rooms(String::new(), 0, false).unwrap()).unwrap();
        assert_eq!(rooms[0]["pinned"], true);
        e.mark_read_here(room.clone()).unwrap();
        let rooms: Value = serde_json::from_str(&e.list_rooms(String::new(), 0, false).unwrap()).unwrap();
        assert_eq!(rooms[0]["unread"], 0);
        let found: Value = serde_json::from_str(&e.search("ali".into(), 0).unwrap()).unwrap();
        assert_eq!(found[0]["room_name"], "Alice");
        assert!(sink.0.lock().unwrap().iter().any(|c| c.contains("\"notify\"")));
        let _ = std::fs::remove_dir_all(dir);
    }
}

impl Engine {
    pub(crate) fn text_reply(&self, network: &str, room: &str, event: &str) -> R<Option<(String, String, String)>> {
        if event.is_empty() {
            return Ok(None);
        }
        let target = self.inbox.remote_of(event);
        // Never silently post a standalone message when a Discord quote (or a Slack thread) is unavailable.
        if matches!(network, "discord" | "slack") && target.as_ref().is_none_or(|(id, remote, _)| id != room || remote.is_empty()) {
            return Err(EngineError::msg("message not found"));
        }
        Ok(target)
    }

    /// `mentions`: WhatsApp IDs mentioned in the text; `mention_map`: their "@<number>" → person.
    pub(crate) fn send_text_with(&self, room_id: String, text: String, reply_to: String, mentions: Vec<String>, mention_map: Value) -> R<String> {
        let (network, _, portal) = self.portal(&room_id)?;
        if network == crate::snap::NET && !crate::snap::direct_send() {
            return Err(EngineError::msg("Sending Snapchat messages is unavailable."));
        }
        let mut content = json!({ "msgtype": "m.text", "body": text });
        if mention_map.is_object() {
            content["com.omnichat.mentions"] = mention_map;
        }
        let reply = self.text_reply(&network, &room_id, &reply_to)?;
        if !reply_to.is_empty() {
            content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": reply_to } });
        }
        let text = wire_text(&network, text, &content);
        let event = self.pending(&network, &room_id, content)?;
        self.dispatch_text(&room_id, &event, &network, portal, text, reply, mentions);
        Ok(event)
    }

    /// A page of a chat's messages, or only some of them (`only`), oldest first.
    fn timeline_rows(&self, room_id: String, before_ts: i64, limit: i64, only: Option<&[String]>) -> R<String> {
        self.private_guard(&room_id)?;
        let limit = if limit <= 0 { 50 } else { limit };
        let before = if before_ts <= 0 { i64::MAX } else { before_ts };
        // Deleted messages shown as they were: Premium, unless this chat says not to.
        let premium = self.chat_on(&room_id, "keep_deleted");
        let mut out = vec![];
        {
            let db = self.inbox.db();
            let mut st = db.prepare(
                "SELECT event_id, sender, type, ts, content, edited_ts, redacted, status, status_msg FROM event
                 WHERE room_id=? AND state_key IS NULL AND ts < ? AND type IN ('m.room.message', 'm.sticker', 'org.matrix.msc3381.poll.start')
                   AND event_id NOT IN (SELECT event_id FROM hidden) AND (?='' OR event_id IN (SELECT value FROM json_each(?)))
                 ORDER BY ts DESC, stream_order DESC LIMIT ?",
            )?;
            let (filter, list) = match only {
                Some(ids) => ("only", json!(ids).to_string()),
                None => ("", "[]".to_string()),
            };
            let rows = st.query_map(params![room_id, before, filter, list, limit], |r| {
                Ok((
                    r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?, r.get::<_, bool>(6)?, r.get::<_, String>(7)?, r.get::<_, String>(8)?,
                ))
            })?;
            for row in rows {
                let (id, sender, ty, ts, content, edited, redacted, status, status_msg) = row?;
                let mut o = json!({
                    "id": id, "sender": sender, "mine": sender == ME, "type": ty, "ts": ts,
                    "content": serde_json::from_str::<Value>(&content).unwrap_or(json!({})),
                    "edited": edited > 0, "redacted": redacted,
                });
                if !status.is_empty() {
                    o["status"] = json!(status);
                }
                if !status_msg.is_empty() {
                    o["status_msg"] = json!(status_msg);
                }
                if redacted && premium {
                    let kept: Option<String> = db.query_row("SELECT content FROM deleted_kept WHERE event_id=?", [&o["id"].as_str()], |r| r.get(0)).optional()?;
                    if let Some(k) = kept.and_then(|k| serde_json::from_str::<Value>(&k).ok()) {
                        o["kept"] = k;
                    }
                }
                out.push(o);
            }
        }
        // Scrolled past the oldest message here: the page before it is fetched from the network.
        // Only for the chat screen (it asks 50 at a time): notifications and the activity log
        // read a few messages and must not send WhatsApp history requests to the phone.
        // A Discord channel opened while it fell behind (not among those caught up at READY).
        if only.is_none() && before_ts <= 0
            && let Some((network, _, portal)) = self.inbox.portal(&room_id)
        {
            let _rt = self.rt.enter();
            match network.as_str() {
                "discord" => self.dc_of(&room_id).want_fresh(&room_id),
                crate::slack::NET => self.sk_of(&room_id).want_fresh(&room_id, &portal),
                _ => {}
            }
        }
        let slack = self.inbox.portal(&room_id).filter(|p| p.0 == crate::slack::NET).map(|p| (self.sk_of(&room_id), p.2));
        if only.is_none() && (out.len() as i64) < limit && limit >= 20 {
            self.ask_older(&room_id);
        }
        let read_upto = self.read_upto(&room_id);
        for o in out.iter_mut() {
            let id = o["id"].as_str().unwrap_or_default().to_string();
            let sender = o["sender"].as_str().unwrap_or_default().to_string();
            let mine = o["mine"].as_bool().unwrap_or(false);
            if mine && o["ts"].as_i64().unwrap_or(0) <= read_upto {
                o["read"] = json!(true);
            }
            let db = self.inbox.db();
            if db.query_row("SELECT 1 FROM starred WHERE event_id=?", [&id], |_| Ok(())).optional()?.is_some() {
                o["starred"] = json!(true);
            }
            let mut reactions = reactions_of(&db, &id)?;
            drop(db);
            // A workspace's own emoji (":name:"): its picture.
            if let Some((sk, portal)) = &slack {
                for r in reactions.iter_mut() {
                    if let Some(url) = sk.reaction_url(portal, r["key"].as_str().unwrap_or_default()) {
                        r["url"] = json!(url);
                    }
                }
            }
            if !reactions.is_empty() {
                o["reactions"] = json!(reactions);
            }
            o["sender_name"] = json!(self.display_name(&room_id, &sender));
            if o["content"].get("com.omnichat.mentions").is_some() {
                let mut c = o["content"].take();
                self.render_mentions(&room_id, &mut c);
                o["content"] = c;
            }
            if o["content"].get(crate::names::NOTICE).is_some() {
                let mut c = o["content"].take();
                self.notice_names(&room_id, &mut c);
                o["content"] = c;
            }
        }
        // Shared posts' cards filled in again: on opening, at most once a minute per chat, not
        // on each of the reloads every new message or receipt in the chat causes.
        if only.is_none() && before_ts <= 0 && shares_due(&room_id)
            && let Some((net, _, _)) = self.inbox.portal(&room_id)
                && net == "instagram" {
                    let ig = self.ig_of(&room_id);
                    let _g = self.rt.enter();
                    ig.refresh_room_shares(&room_id);
                }
        out.reverse();
        Ok(Value::Array(out).to_string())
    }

    /// Connects Instagram or Telegram, trying again while the failure comes from the
    /// connection (no network yet when the phone starts): waits of 5 s growing to 5 min,
    /// until connected, logged out, or the account turned off.
    fn connect_until_online(&self, ig: Option<crate::ig::Ig>, tg: Option<crate::tg::Tg>) {
        let network = if ig.is_some() { "instagram" } else { "telegram" };
        let inbox = self.inbox.clone();
        let (Some(ig), Some(tg)) = (ig.or_else(|| Some(self.ig.main())), tg.or_else(|| Some(self.tg.main()))) else { return };
        self.rt.spawn(async move {
            let mut wait = 5;
            loop {
                let res = match network {
                    "instagram" => ig.connect(None).await,
                    _ => tg.connect().await,
                };
                let Err(e) = res else { break };
                log::warn!("{network}: {e}");
                if !connection_error(&e.to_string()) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                wait = (wait * 2).min(300);
                let paused = inbox.setting("paused").map(|s| tags_of(&s).iter().any(|n| n == network)).unwrap_or(false);
                let paired = if network == "instagram" { ig.paired() } else { tg.paired() };
                if paused || !paired || (network == "telegram" && tg.is_connected()) {
                    break;
                }
            }
        });
    }

    /// Sends a text already shown as pending (`event`). A failure from the connection (no
    /// network, the account reconnecting) is tried again a few times before the message shows
    /// as failed; other refusals show at once. Not retried after a timeout: the network may
    /// have taken it, and it would arrive twice.
    #[allow(clippy::too_many_arguments)]
    fn dispatch_text(&self, room: &str, event: &str, network: &str, portal: String, text: String, reply: Option<(String, String, String)>, mentions: Vec<String>) {
        let (wa, dc, tg, ig, inbox) = (self.wa_of(room), self.dc_of(room), self.tg_of(room), self.ig_of(room), self.inbox.clone());
        let (ev, network) = (event.to_string(), network.to_string());
        if network == crate::snap::NET {
            // One try: Snapchat may have taken a message whose answer was lost.
            let snap = self.snap_of(room);
            let reply_id = reply.as_ref().and_then(|r| crate::snap::message_id(&r.1));
            self.rt.spawn(async move {
                match snap.send_text(&portal, &text, reply_id).await {
                    Ok(id) => inbox.sent(&ev, Some(&id), None),
                    Err(e) => {
                        log::warn!("snapchat send failed: {e}");
                        inbox.sent(&ev, None, Some(&e));
                    }
                }
            });
            return;
        }
        if network == crate::sms::NET {
            return crate::sms::dispatch(self, room, &ev, &text);
        }
        if network == crate::gm::NET {
            let (gm, inbox) = (self.gm.clone(), self.inbox.clone());
            let reply_to = reply.as_ref().map(|r| r.1.clone());
            self.rt.spawn(async move {
                if let Err(e) = gm.send_text(&ev, &portal, &text, reply_to).await {
                    inbox.sent(&ev, None, Some(&e.to_string()));
                }
            });
            return;
        }
        if network == crate::messenger::NET {
            let msgr = self.msgr_of(room);
            let reply = reply.map(|r| (r.1, r.2));
            // Mentions: "<name>\t<user ID>" (engine_msgr.rs).
            let mentions: Vec<(String, String)> = mentions.iter().filter_map(|m| m.split_once('\t')).map(|(n, u)| (n.to_string(), u.to_string())).collect();
            self.rt.spawn(async move {
                match msgr.send_text_mentioning(&portal, &text, reply, &mentions).await {
                    Ok(id) => inbox.sent(&ev, Some(&id), None),
                    Err(e) => {
                        log::warn!("messenger send failed: {e}");
                        inbox.sent(&ev, None, Some(&e.to_string()));
                    }
                }
            });
            return;
        }
        if network == crate::signal::NET {
            let sg = self.sg_of(room);
            let reply = reply.map(|r| (r.1, r.2));
            // Mentions: "<name>\t<user ID>" (engine_sg.rs).
            let mentions: Vec<(String, String)> = mentions.iter().filter_map(|m| m.split_once('\t')).map(|(n, u)| (n.to_string(), u.to_string())).collect();
            self.rt.spawn(async move {
                match sg.send_text_mentioning(&portal, &text, reply, &mentions).await {
                    Ok(id) => inbox.sent(&ev, Some(&id), None),
                    Err(e) => {
                        log::warn!("signal send failed: {e}");
                        inbox.sent(&ev, None, Some(&e));
                    }
                }
            });
            return;
        }
        if network == crate::linkedin::NET {
            return self.li_dispatch_text(room, &ev, portal, text, reply, mentions);
        }
        if network == crate::slack::NET {
            return self.sk_dispatch_text(room, &ev, portal, text, reply);
        }
        if network == crate::tt::NET {
            let tt = self.tt_of(room);
            self.rt.spawn(async move {
                match tt.send_text(&portal, &text).await {
                    Ok(id) => inbox.sent(&ev, Some(&id), None),
                    Err(e) => {
                        log::warn!("tiktok send failed: {e}");
                        inbox.sent(&ev, None, Some(&e.to_string()));
                    }
                }
            });
            return;
        }
        if !matches!(network.as_str(), "whatsapp" | "discord" | "telegram" | "instagram") {
            self.inbox.sent(&ev, None, Some("network not available"));
            return;
        }
        self.rt.spawn(async move {
            let mut last = String::new();
            for wait in RETRY_WAITS {
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                let res: Result<String, String> = match network.as_str() {
                    "whatsapp" => wa.send_text(&portal, &text, reply.clone(), mentions.clone()).await.map_err(|e| e.to_string()),
                    "discord" => dc.send_text(&portal, &text, reply.as_ref().map(|r| r.1.as_str())).await.map_err(|e| e.to_string()),
                    "telegram" => tg.send_text(&portal, &text, reply.as_ref().and_then(|r| r.1.parse::<i32>().ok())).await.map_err(|e| e.to_string()),
                    _ => ig.send_text(&portal, &text, reply.as_ref().map(|r| r.1.clone())).await.map_err(|e| e.to_string()),
                };
                match res {
                    Ok(id) => return inbox.sent(&ev, Some(&id), None),
                    Err(e) if connection_error(&e) => last = e,
                    Err(e) => {
                        log::warn!("{network} send failed: {e}");
                        return inbox.sent(&ev, None, Some(&e));
                    }
                }
            }
            log::warn!("{network} send failed after retries: {last}");
            inbox.sent(&ev, None, Some(&last));
        });
    }

    /// A text that failed, sent again (the same message, not a new one).
    pub(crate) fn resend_text(&self, event_id: &str) -> R<()> {
        let (room, content, status): (String, String, String) = self.inbox.db().query_row(
            "SELECT room_id, content, status FROM event WHERE event_id=? AND sender=?",
            params![event_id, ME],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).map_err(|_| EngineError::msg("unknown message"))?;
        if status != "failed" {
            return Ok(());
        }
        let c: Value = serde_json::from_str(&content).unwrap_or(json!({}));
        if c["msgtype"] != "m.text" {
            return Err(EngineError::msg("only texts can be sent again; send the file again"));
        }
        let (network, _, portal) = self.portal(&room)?;
        let text = c["body"].as_str().unwrap_or_default().to_string();
        let event = c.pointer("/m.relates_to/m.in_reply_to/event_id").and_then(Value::as_str).unwrap_or_default();
        let reply = self.text_reply(&network, &room, event)?;
        // WhatsApp mentions: the number in the text and the person (`send_text_mentions`).
        let mentions: Vec<String> = c.get("com.omnichat.mentions").and_then(Value::as_object)
            .map(|m| m.values().filter_map(Value::as_str).filter_map(crate::wa::jid_of_user).collect())
            .unwrap_or_default();
        let text = wire_text(&network, text, &c);
        // Claimed once: two taps (or the app and a computer) send it once.
        if self.inbox.db().execute("UPDATE event SET status='pending', status_msg='' WHERE event_id=? AND status='failed'", [event_id])? == 0 {
            return Ok(());
        }
        self.inbox.emit("message_status", &room, event_id, "", None);
        self.dispatch_text(&room, event_id, &network, portal, text, reply, mentions);
        Ok(())
    }

    /// "@<number>" in a WhatsApp text, as the people's names (`com.omnichat.mentions` maps the
    /// numbers to people). Their current names: an address-book change shows at once.
    pub(crate) fn render_mentions(&self, room: &str, content: &mut Value) {
        let Some(map) = content.get("com.omnichat.mentions").and_then(Value::as_object).cloned() else { return };
        // Discord's map is by name: the text already shows them.
        if !map.keys().all(|k| k.chars().all(|c| c.is_ascii_digit())) {
            return;
        }
        let Some(body) = content.get("body").and_then(Value::as_str).map(str::to_string) else { return };
        let mut body = body;
        // Longest first: "@123" must not eat the start of "@1234".
        let mut keys: Vec<&String> = map.keys().collect();
        keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
        for k in keys {
            let Some(uid) = map[k].as_str() else { continue };
            let at = format!("@{k}");
            if body.contains(&at) {
                let name = self.mention_name(room, uid);
                body = body.replace(&at, &format!("@{name}"));
            }
        }
        content["body"] = json!(body);
    }

    fn mention_name(&self, room: &str, uid: &str) -> String {
        // The user themselves: their own name, as WhatsApp shows it.
        let wa = self.wa_of(room);
        let me = wa.me().map(|m| crate::inbox::Inbox::user_id("whatsapp", &m));
        if me.as_deref() == Some(uid) {
            let n = wa.my_name();
            if !n.is_empty() {
                return n;
            }
        }
        self.display_name(room, uid)
    }
}

/// The text as the network takes it: on Discord, the "@Name" mentions picked in the app
/// (`com.omnichat.mentions`: name → person) as `<@id>`. WhatsApp's text already has them.
fn wire_text(network: &str, text: String, content: &Value) -> String {
    match content.get("com.omnichat.mentions").and_then(Value::as_object) {
        Some(map) if network == "discord" => crate::dc_guild::to_wire(&text, map),
        _ => crate::engine::text_for_network(network, text),
    }
}

/// A text as typed (with the app's markers) as `network` takes it: Telegram, Discord and
/// Signal turn the markers into their own formatting when sending; the others get
/// `[label](address)` links written out ("label (address)"), their only marker they lack.
pub(crate) fn text_for_network(network: &str, text: String) -> String {
    match network {
        "telegram" | "discord" | crate::signal::NET | crate::slack::NET => text,
        _ => crate::richtext::links_as_text(&text),
    }
}

/// Waits before each try of a send (seconds): at once, then again over about 50 seconds.
const RETRY_WAITS: [u64; 5] = [0, 3, 8, 15, 25];

/// A send that failed because of the connection, before the network got the message.
fn connection_error(e: &str) -> bool {
    let e = e.to_lowercase();
    if e.contains("timed out") || e.contains("timeout") {
        return false;
    }
    ["not connected", "disconnected", "connection", "io error", "lookup", "unreachable", "connect error", "error sending request", "dns", "network is unreachable", "no route", "broken pipe", "reset by peer", "logged in yet", "not logged", "websocket", "socket"]
        .iter()
        .any(|k| e.contains(k))
}

impl Engine {
    /// A WhatsApp group's community (name and room, to open it), or a community's groups.
    fn wa_community_info(&self, room: &str, o: &mut Value) {
        let db = self.inbox.db();
        let (portal, kind): (String, String) =
            match db.query_row("SELECT portal_id, kind FROM room WHERE room_id=?", [room], |r| Ok((r.get(0)?, r.get(1)?))) {
                Ok(x) => x,
                Err(_) => return,
            };
        if kind == "community" {
            let children: Vec<Value> = db
                .prepare(
                    "SELECT r.room_id, r.name, r.avatar, r.last_ts FROM setting s JOIN room r ON r.room_id = substr(s.key, 14)
                     WHERE s.key LIKE 'wa.community.%' AND (s.value = ?1 OR s.value LIKE ?1 || '|%')
                     ORDER BY (s.value LIKE '%|announcement') DESC, r.last_ts DESC",
                )
                .and_then(|mut q| {
                    q.query_map([&portal], |r| {
                        Ok(json!({ "id": r.get::<_, String>(0)?, "network": "whatsapp", "name": r.get::<_, String>(1)?,
                                   "avatar": r.get::<_, String>(2)?, "is_dm": false, "last_ts": r.get::<_, i64>(3)? }))
                    })
                    .map(|rows| rows.flatten().collect())
                })
                .unwrap_or_default();
            o["is_community"] = json!(true);
            o["children"] = json!(children);
            return;
        }
        let link: Option<String> = db.query_row("SELECT value FROM setting WHERE key=?", [format!("wa.community.{room}")], |r| r.get(0)).ok();
        if let Some(link) = link {
            let jid = link.split('|').next().unwrap_or_default();
            if let Ok((id, name)) = db.query_row(
                "SELECT room_id, name FROM room WHERE network='whatsapp' AND kind='community' AND portal_id=?",
                [jid],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            ) {
                o["community"] = json!(name);
                o["community_id"] = json!(id);
            }
        }
    }
}
