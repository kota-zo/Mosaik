//! Discord, as the web client in a browser: login (password with captcha and two-factor,
//! QR code scanned with the Discord app, or a token), direct and group messages into the
//! inbox over the gateway, sending text and files, edits, deletions, reactions, reads.
//!
//! Written from Discord's public behaviour (the unofficial API docs); no code taken from
//! other clients.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_websockets::Message as WsMessage;

use crate::dc_guild::{self, Guilds, snowflake};
use crate::engine::EngineError;
use crate::inbox::{Inbox, NewMessage, now_ms};

pub const NET: &str = "discord";

const API: &str = "https://discord.com/api/v9";
/// The page the web client's requests come from (their Referer and fetch metadata).
const PAGE: &str = "https://discord.com/channels/@me";
const GATEWAY: &str = "wss://gateway.discord.gg/?encoding=json&v=9";
const REMOTE_AUTH: &str = "wss://remote-auth-gateway.discord.gg/?v=2";
/// The web client's build number when discord.com could not be read (see `build_number`).
const BUILD_NUMBER: i64 = crate::client_id::DISCORD_BUILD_FALLBACK;
/// The build number discord.com's page gives (its GLOBAL_ENV), read again once a day.
static BUILD: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
const BUILD_KEY: &str = "discord.build_number";
const BUILD_AT_KEY: &str = "discord.build_number_at";
const BUILD_EVERY_MS: i64 = 24 * 3600 * 1000;

/// The web client's build number in discord.com's page (`"BUILD_NUMBER":"684317"`).
fn parse_build_number(html: &str) -> Option<i64> {
    let i = html.find("\"BUILD_NUMBER\":\"")? + "\"BUILD_NUMBER\":\"".len();
    let digits: String = html[i..].chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|&n| n > 0)
}
const CAPABILITIES: i64 = 1734653;

/// The user's server order from their settings (base64 protobuf, as READY and
/// USER_SETTINGS_PROTO_UPDATE carry them): server → place.
fn settings_order(v: &Value) -> Option<std::collections::HashMap<String, i64>> {
    let bytes = B64.decode(v.as_str()?).ok()?;
    let ids = dc_guild::guild_order(&bytes)?;
    Some(ids.into_iter().enumerate().map(|(i, id)| (id, i as i64)).collect())
}
/// Discord's epoch, for message nonces (snowflakes).
const EPOCH_MS: i64 = 1_420_070_400_000;

type R<T> = Result<T, EngineError>;

/// DM calls (ringing, the voice connection, DAVE and Opus).
#[path = "dc_call.rs"]
pub(crate) mod call;

/// Bots' commands and components, servers' voice channels, stickers.
#[path = "dc_interact.rs"]
pub(crate) mod interact;
#[path = "dc_read.rs"]
pub(crate) mod read;
/// Group members, friend nicknames and server roles changing while connected.
#[path = "dc_people.rs"]
pub(crate) mod people;
/// A message's several files, stickers and GIFs, its later changes and deletions.
#[path = "dc_parts.rs"]
pub(crate) mod parts;
/// A chat's sound and "unread" mark, both ways.
#[path = "dc_state.rs"]
pub(crate) mod state;

fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::msg(e.to_string())
}

/// What the login waits for next.
pub enum Step {
    /// Two-factor code (authenticator app or backup code).
    Mfa,
    /// hCaptcha to solve: site key and rqdata.
    Captcha { sitekey: String, rqdata: String },
    /// QR code to scan with the Discord app.
    Qr(String),
    Done,
}

#[derive(Default)]
struct Inner {
    connected: bool,
    error: String,
    stop: Option<tokio::sync::watch::Sender<bool>>,
    /// Which `connect` loop owns `stop`: an older loop ending late must not clear a newer one's.
    run: u64,
    /// Two-factor ticket while the login waits for the code, and the login's instance ID
    /// (sent back with the code, as the web client does).
    mfa_ticket: String,
    login_instance: String,
    /// The two-factor code while Discord asks for a captcha before taking it.
    mfa_code: Option<String>,
    /// Discord's browser fingerprint for this login (`x-fingerprint`, from /experiments).
    fingerprint: String,
    /// Login and password while a captcha is solved.
    pending: Option<(String, String, String)>,
    /// QR login events.
    qr_rx: Option<Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<Result<Step, String>>>>>,
}

#[derive(Clone)]
pub struct Dc {
    inbox: Arc<Inbox>,
    /// The account's slot (several Discord accounts: see accounts.rs).
    slot: u32,
    http: wreq::Client,
    inner: Arc<Mutex<Inner>>,
    launch_id: String,
    /// Servers and their channels, as the gateway last said (see dc_guild.rs).
    guilds: Arc<Mutex<Guilds>>,
    /// Server channels being caught up over REST; true when another update came meanwhile.
    catching: Arc<Mutex<std::collections::HashMap<String, bool>>>,
    /// A READY was handled in this process: the server map above is filled, so a session can
    /// be resumed (a resume brings no READY: after a restart the map would stay empty).
    readied: Arc<std::sync::atomic::AtomicBool>,
    /// Which READY's loading runs: a newer READY (or a disconnect) stops an older one's.
    ready_gen: Arc<std::sync::atomic::AtomicU64>,
    /// Read marks waiting to be told to Discord (channel → last message read), and whether
    /// they are being sent: a whole server marked read goes in a few requests, not hundreds.
    acks: Arc<Mutex<(std::collections::HashMap<String, String>, bool)>>,
    /// Channel → time (ms) before which no typing signal goes out (see `typing`).
    typing_at: Arc<Mutex<std::collections::HashMap<String, i64>>>,
    /// Messages to send on the main gateway while it runs (calls' op 4).
    gw: Arc<Mutex<Option<mpsc::UnboundedSender<String>>>>,
    /// The nicknames the user gave friends (user → nickname): their direct chats' names.
    nicks: Arc<Mutex<std::collections::HashMap<String, String>>>,
}

/// Discord shows "typing" for 10 s after one signal: one every 8 s while typing is enough.
const TYPING_EVERY_MS: i64 = 8_000;

/// Whether a typing signal may go out to `channel` at `now`; if so, the next one waits.
fn typing_due(at: &mut std::collections::HashMap<String, i64>, channel: &str, now: i64) -> bool {
    if at.get(channel).is_some_and(|&until| now < until) {
        return false;
    }
    at.insert(channel.to_string(), now + TYPING_EVERY_MS);
    true
}

fn uuid4() -> String {
    crate::instagram::uuid4()
}

impl Dc {
    pub fn new(inbox: Arc<Inbox>, slot: u32) -> Self {
        // Cookies kept like a browser: Discord sets them on the login and expects them back with the code.
        let http = crate::chrome_net::client(crate::client_id::peek_browser(&inbox, &crate::accounts::slot_key("dc", slot, "browser"), crate::client_id::network_platform(NET))).cookie_store(true).timeout(Duration::from_secs(60)).build().expect("http client");
        Self {
            inbox,
            slot,
            http,
            inner: Arc::new(Mutex::new(Inner::default())),
            launch_id: uuid4(),
            guilds: Arc::default(),
            catching: Arc::default(),
            readied: Arc::default(),
            ready_gen: Arc::default(),
            acks: Arc::default(),
            typing_at: Arc::default(),
            gw: Arc::default(),
            nicks: Arc::default(),
        }
    }

    /// Whether the READY numbered `ready_gen` is still the one to load (not replaced by a newer
    /// one, nor stopped by a disconnect or a logout).
    fn still(&self, ready_gen: u64) -> bool {
        self.ready_gen.load(std::sync::atomic::Ordering::Acquire) == ready_gen && self.paired()
    }

    /// This account's setting key ("dc.token", "dc#2.token").
    pub(crate) fn skey(&self, name: &str) -> String {
        crate::accounts::slot_key("dc", self.slot, name)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn token(&self) -> Option<String> {
        self.inbox.setting(&self.skey("token")).filter(|t| !t.is_empty())
    }

    pub fn paired(&self) -> bool {
        self.token().is_some()
    }

    pub fn me(&self) -> Option<String> {
        self.inbox.setting(&self.skey("me")).filter(|m| !m.is_empty())
    }

    pub fn my_name(&self) -> String {
        self.inbox.setting(&self.skey("name")).unwrap_or_default()
    }

    pub fn bridge_state(&self) -> &'static str {
        let i = self.lock();
        if i.connected {
            "CONNECTED"
        } else if !i.error.is_empty() {
            "TRANSIENT_DISCONNECT"
        } else if self.paired() {
            "CONNECTING"
        } else {
            "LOGGED_OUT"
        }
    }

    fn changed(&self) {
        self.inbox.emit("bridge_state", "", "", NET, None);
        self.inbox.emit("accounts", "", "", NET, None);
    }

    // ---- Looking like the web client ----

    /// The web client's current build number: the one discord.com's page last gave, else
    /// the fallback.
    fn build_number(&self) -> i64 {
        let b = BUILD.load(std::sync::atomic::Ordering::Relaxed);
        if b > 0 {
            return b;
        }
        let b = self.inbox.setting(BUILD_KEY).and_then(|s| s.parse().ok()).filter(|&n: &i64| n > 0).unwrap_or(BUILD_NUMBER);
        BUILD.store(b, std::sync::atomic::Ordering::Relaxed);
        b
    }

    /// Reads the build number from discord.com's login page (as the web client loads it)
    /// when the last reading is a day old.
    async fn refresh_build_number(&self) {
        let at: i64 = self.inbox.setting(BUILD_AT_KEY).and_then(|s| s.parse().ok()).unwrap_or(0);
        if now_ms() - at < BUILD_EVERY_MS {
            return;
        }
        self.inbox.set_setting(BUILD_AT_KEY, &now_ms().to_string());
        let page = crate::chrome_net::navigate(self.http.get("https://discord.com/login").headers(self.browser().headers()), "none").send()
            .await;
        let html = match page {
            Ok(r) if r.status().is_success() => r.text().await.unwrap_or_default(),
            _ => return,
        };
        if let Some(n) = parse_build_number(&html) {
            self.inbox.set_setting(BUILD_KEY, &n.to_string());
            BUILD.store(n, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// The browser this account's Discord web client runs in, kept with the account
    /// (client_id.rs): the User-Agent, client hints and super properties all name it.
    pub(crate) fn browser(&self) -> crate::client_id::Browser {
        crate::client_id::account_browser(&self.inbox, &self.skey("browser"), crate::client_id::network_platform(NET))
    }

    fn base_properties(&self) -> Value {
        let b = self.browser();
        let (os, os_version) = b.platform.discord_os();
        json!({
            "os": os, "browser": "Chrome", "device": "", "system_locale": crate::client_id::locale(), "has_client_mods": false,
            "browser_user_agent": b.user_agent(), "browser_version": b.version(), "os_version": os_version,
            "referrer": "", "referring_domain": "", "referrer_current": "", "referring_domain_current": "",
            "release_channel": "stable", "client_build_number": self.build_number(), "client_event_source": null,
            "client_launch_id": self.launch_id, "client_app_state": "focused",
        })
    }

    fn request(&self, method: wreq::Method, path: &str, auth: bool) -> wreq::RequestBuilder {
        let props = B64.encode(self.base_properties().to_string());
        let url = format!("{API}{path}");
        // A fetch of discord.com's page: Accept, Origin only when writing, fetch metadata,
        // Referer and priority as Chrome sends them.
        let r = self.http.request(method.clone(), &url).headers(self.browser().headers());
        let r = crate::chrome_net::in_order(r, crate::chrome_net::Order::DiscordApi);
        let mut r = crate::chrome_net::fetch(r, &method, &url, PAGE, None)
            .header("x-super-properties", props)
            .header("x-discord-locale", crate::client_id::discord_locale())
            .header("x-discord-timezone", crate::client_id::time_zone())
            .header("x-debug-options", "bugReporterEnabled");
        if auth
            && let Some(t) = self.token() {
                r = r.header("authorization", t);
            }
        r
    }

    async fn call(&self, method: wreq::Method, path: &str, body: Option<Value>) -> R<Value> {
        let (status, text) = {
            let mut tries = 0;
            loop {
                let mut r = self.request(method.clone(), path, true);
                if let Some(b) = &body {
                    r = r.json(b);
                }
                let resp = r.send().await.map_err(err)?;
                let status = resp.status();
                let text = resp.text().await.map_err(err)?;
                // Too many requests: Discord says how long to wait (it didn't take this one).
                if status.as_u16() == 429 && tries < 2 {
                    let wait = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["retry_after"].as_f64()).unwrap_or(1.0);
                    if wait <= 15.0 {
                        tries += 1;
                        log::info!("discord: rate limited on {path}, waiting {wait:.1} s");
                        tokio::time::sleep(Duration::from_millis((wait * 1000.0) as u64 + 100)).await;
                        continue;
                    }
                }
                break (status, text);
            }
        };
        if status.as_u16() == 401 {
            self.lock().error = "logged out".into();
            self.changed();
            return Err(err("Discord logged this session out"));
        }
        if !status.is_success() {
            let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
            if v["code"].as_i64() == Some(40002) {
                log::warn!("discord: the account must be verified (40002) on {path}");
            }
            return Err(err(refusal(status.as_u16(), &v)));
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    // ---- Login ----

    /// Email (or phone) and password. Discord may ask for a captcha or a two-factor code.
    pub async fn login_password(&self, login: &str, password: &str, captcha: Option<(&str, &str)>) -> R<Step> {
        self.refresh_build_number().await;
        if captcha.is_none() {
            self.fetch_fingerprint().await;
        }
        let mut body = json!({ "login": login, "password": password, "undelete": false, "login_source": null, "gift_code_sku_id": null });
        let r = self.login_request("/auth/login", &mut body, captcha);
        let resp = r.json(&body).send().await.map_err(err)?;
        let v: Value = resp.json().await.map_err(err)?;
        if let Some(t) = v["token"].as_str() {
            return self.logged_in(t).await;
        }
        if v["mfa"].as_bool() == Some(true) {
            let mut i = self.lock();
            i.mfa_ticket = v["ticket"].as_str().unwrap_or_default().to_string();
            i.login_instance = v["login_instance_id"].as_str().unwrap_or_default().to_string();
            i.mfa_code = None;
            return Ok(Step::Mfa);
        }
        if let Some(step) = self.captcha_step(&v) {
            let rqtoken = v["captcha_rqtoken"].as_str().unwrap_or_default().to_string();
            self.lock().pending = Some((login.to_string(), password.to_string(), rqtoken));
            return Ok(step);
        }
        Err(err(error_text(&v, "Discord refused the login")))
    }

    /// `/experiments` gives the browser fingerprint the web client sends while logging in.
    async fn fetch_fingerprint(&self) {
        let r = self.request(wreq::Method::GET, "/experiments", false).send().await;
        let fp = match r {
            Ok(r) => r.json::<Value>().await.ok().and_then(|v| v["fingerprint"].as_str().map(String::from)).unwrap_or_default(),
            Err(_) => String::new(),
        };
        self.lock().fingerprint = fp;
    }

    /// A login request (no account token yet), with the fingerprint and a captcha answer if any.
    fn login_request(&self, path: &str, body: &mut Value, captcha: Option<(&str, &str)>) -> wreq::RequestBuilder {
        let mut r = self.request(wreq::Method::POST, path, false);
        let fp = self.lock().fingerprint.clone();
        if !fp.is_empty() {
            r = r.header("x-fingerprint", fp);
        }
        if let Some((key, rqtoken)) = captcha {
            body["captcha_key"] = json!(key);
            r = r.header("x-captcha-key", key);
            if !rqtoken.is_empty() {
                body["captcha_rqtoken"] = json!(rqtoken);
                r = r.header("x-captcha-rqtoken", rqtoken);
            }
        }
        r
    }

    fn captcha_step(&self, v: &Value) -> Option<Step> {
        v.get("captcha_key")?;
        let sitekey = v["captcha_sitekey"].as_str().unwrap_or_default().to_string();
        let rqdata = v["captcha_rqdata"].as_str().unwrap_or_default().to_string();
        Some(Step::Captcha { sitekey, rqdata })
    }

    /// The captcha's answer: the step that asked for it (two-factor code or password) is tried
    /// again with it.
    pub async fn login_captcha(&self, answer: &str) -> R<Step> {
        let (mfa, pending) = {
            let mut i = self.lock();
            (i.mfa_code.take().map(|c| (c, i.pending.as_ref().map(|p| p.2.clone()).unwrap_or_default())), i.pending.take())
        };
        if let Some((code, rqtoken)) = mfa {
            return self.mfa(&code, Some((answer, &rqtoken))).await;
        }
        let (login, password, rqtoken) = pending.ok_or_else(|| err("no login waits for a captcha"))?;
        self.login_password(&login, &password, Some((answer, &rqtoken))).await
    }

    pub async fn login_mfa(&self, code: &str) -> R<Step> {
        let code: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
        self.mfa(&code, None).await
    }

    async fn mfa(&self, code: &str, captcha: Option<(&str, &str)>) -> R<Step> {
        let (ticket, instance) = {
            let i = self.lock();
            (i.mfa_ticket.clone(), i.login_instance.clone())
        };
        if ticket.is_empty() {
            return Err(err("The login has expired: go back and log in again."));
        }
        // Six digits: the authenticator app; anything else: a backup code.
        let path = if code.len() == 6 && code.chars().all(|c| c.is_ascii_digit()) { "/auth/mfa/totp" } else { "/auth/mfa/backup" };
        let mut body = json!({ "code": code, "ticket": ticket, "login_source": null, "gift_code_sku_id": null });
        if !instance.is_empty() {
            body["login_instance_id"] = json!(instance);
        }
        let r = self.login_request(path, &mut body, captcha);
        let resp = r.json(&body).send().await.map_err(err)?;
        let v: Value = resp.json().await.map_err(err)?;
        if let Some(t) = v["token"].as_str() {
            return self.logged_in(t).await;
        }
        if let Some(step) = self.captcha_step(&v) {
            let rqtoken = v["captcha_rqtoken"].as_str().unwrap_or_default().to_string();
            let mut i = self.lock();
            i.mfa_code = Some(code.to_string());
            i.pending = Some((String::new(), String::new(), rqtoken));
            return Ok(step);
        }
        if v.pointer("/errors/ticket").is_some() {
            self.lock().mfa_ticket.clear();
            return Err(err("The login has expired: go back and log in again."));
        }
        Err(err(error_text(&v, "Discord refused the code")))
    }

    pub async fn login_token(&self, token: &str) -> R<Step> {
        self.refresh_build_number().await;
        self.logged_in(token.trim().trim_matches('"')).await
    }

    async fn logged_in(&self, token: &str) -> R<Step> {
        self.inbox.set_setting(&self.skey("token"), token);
        let me = match self.call(wreq::Method::GET, "/users/@me", None).await {
            Ok(me) => me,
            Err(e) => {
                self.inbox.set_setting(&self.skey("token"), "");
                return Err(e);
            }
        };
        self.inbox.set_setting(&self.skey("me"), me["id"].as_str().unwrap_or_default());
        let name = me["global_name"].as_str().filter(|s| !s.is_empty()).or(me["username"].as_str()).unwrap_or_default();
        self.inbox.set_setting(&self.skey("name"), name);
        {
            let mut i = self.lock();
            i.mfa_ticket.clear();
            i.login_instance.clear();
            i.mfa_code = None;
            i.pending = None;
        }
        let dc = self.clone();
        tokio::spawn(async move { dc.connect().await });
        Ok(Step::Done)
    }

    /// QR login: the Discord app on a phone scans the code (Settings → Scan QR code).
    pub async fn login_qr_start(&self) -> R<Step> {
        self.refresh_build_number().await;
        use rsa::pkcs8::EncodePublicKey;
        let key = rsa::RsaPrivateKey::new(&mut rand_core::OsRng, 2048).map_err(err)?;
        let public = key.to_public_key().to_public_key_der().map_err(err)?;
        let (tx, rx) = mpsc::unbounded_channel();
        self.lock().qr_rx = Some(Arc::new(tokio::sync::Mutex::new(rx)));
        let mut ws = ws_connect(REMOTE_AUTH, &self.browser().user_agent()).await?;
        let dc = self.clone();
        let public_b64 = B64.encode(public.as_bytes());
        tokio::spawn(async move {
            let decrypt = |data: &str| -> Option<Vec<u8>> {
                let raw = B64.decode(data).ok()?;
                key.decrypt(rsa::Oaep::new::<sha2::Sha256>(), &raw).ok()
            };
            let mut beat = tokio::time::interval(Duration::from_secs(40));
            beat.tick().await;
            loop {
                tokio::select! {
                    _ = beat.tick() => {
                        if ws.send(WsMessage::text(json!({ "op": "heartbeat" }).to_string())).await.is_err() { break; }
                    }
                    msg = ws.next() => {
                        let Some(Ok(msg)) = msg else { let _ = tx.send(Err("Discord closed the QR login".into())); break };
                        let Some(text) = msg.as_text() else { continue };
                        let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
                        match v["op"].as_str().unwrap_or_default() {
                            "hello" => {
                                if let Some(ms) = v["heartbeat_interval"].as_u64() {
                                    beat = tokio::time::interval(Duration::from_millis(ms));
                                    beat.tick().await;
                                }
                                let _ = ws.send(WsMessage::text(json!({ "op": "init", "encoded_public_key": public_b64 }).to_string())).await;
                            }
                            "nonce_proof" => {
                                let Some(nonce) = decrypt(v["encrypted_nonce"].as_str().unwrap_or_default()) else { break };
                                let proof = B64URL.encode(<sha2::Sha256 as sha2::Digest>::digest(&nonce));
                                let _ = ws.send(WsMessage::text(json!({ "op": "nonce_proof", "proof": proof }).to_string())).await;
                            }
                            "pending_remote_init" => {
                                let url = format!("https://discord.com/ra/{}", v["fingerprint"].as_str().unwrap_or_default());
                                let _ = tx.send(Ok(Step::Qr(url)));
                            }
                            "pending_login" => {
                                let ticket = v["ticket"].as_str().unwrap_or_default().to_string();
                                let res = dc.call(wreq::Method::POST, "/users/@me/remote-auth/login", Some(json!({ "ticket": ticket }))).await;
                                let token = res.ok().and_then(|r| decrypt(r["encrypted_token"].as_str().unwrap_or_default()));
                                match token.and_then(|t| String::from_utf8(t).ok()) {
                                    Some(t) => { let _ = tx.send(dc.logged_in(&t).await.map_err(|e| e.to_string())); }
                                    None => { let _ = tx.send(Err("Discord refused the QR login".into())); }
                                }
                                break;
                            }
                            "cancel" => { let _ = tx.send(Err("The login was cancelled on the phone".into())); break; }
                            _ => {}
                        }
                    }
                }
            }
        });
        self.login_qr_next().await
    }

    /// The phone's side of a QR login (what scanning a discord.com/ra/ code does in the Discord
    /// app): lets the device showing that code in, with its own token. Used for the paired
    /// computer, so it never gets a copy of this device's token.
    pub async fn approve_remote_auth(&self, fingerprint: &str) -> R<()> {
        let r = self.call(wreq::Method::POST, "/users/@me/remote-auth", Some(json!({ "fingerprint": fingerprint }))).await?;
        let handshake = r["handshake_token"].as_str().ok_or_else(|| err("Discord did not start the QR login"))?;
        self.call(wreq::Method::POST, "/users/@me/remote-auth/finish", Some(json!({ "handshake_token": handshake, "temporary_token": false }))).await?;
        Ok(())
    }

    /// The QR login's next step (the code, then the end).
    pub async fn login_qr_next(&self) -> R<Step> {
        let rx = self.lock().qr_rx.clone().ok_or_else(|| err("no QR login is running"))?;
        let mut rx = rx.lock().await;
        match tokio::time::timeout(Duration::from_secs(180), rx.recv()).await {
            Ok(Some(Ok(step))) => Ok(step),
            Ok(Some(Err(e))) => Err(err(e)),
            Ok(None) => Err(err("the QR login ended")),
            Err(_) => Err(err("The code expired. Start again.")),
        }
    }

    pub fn logout(&self) {
        self.disconnect();
        crate::accounts::forget_settings(&self.inbox, "dc", self.slot, &["token", "me", "name", "resume", "browser"], &[]);
        // The servers were this account's: another one logging in here starts from its own.
        *self.guilds.lock().unwrap_or_else(|e| e.into_inner()) = Guilds::default();
        self.readied.store(false, std::sync::atomic::Ordering::Release);
        self.changed();
    }

    pub fn disconnect(&self) {
        // The READY still loading (history, servers) stops.
        self.ready_gen.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let stop = {
            let mut i = self.lock();
            i.connected = false;
            i.stop.take()
        };
        if let Some(s) = stop {
            let _ = s.send(true);
        }
        self.changed();
    }

    // ---- Gateway ----

    /// Connects and keeps the gateway open (reconnecting as needed) until disconnect.
    pub async fn connect(&self) {
        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let run = {
            let mut i = self.lock();
            if i.stop.is_some() {
                return;
            }
            i.run += 1;
            i.stop = Some(stop_tx);
            i.run
        };
        self.refresh_build_number().await;
        let mut delay = 2;
        while !*stop_rx.borrow() && self.paired() {
            let dc = self.clone();
            let mut stop2 = stop_rx.clone();
            let began = std::time::Instant::now();
            let res = tokio::select! {
                r = dc.session() => r,
                _ = stop2.changed() => break,
            };
            // A session that ran a while dropped for its own reasons: reconnect quickly again
            // (the wait only grows while connecting keeps failing).
            if began.elapsed() > Duration::from_secs(120) {
                delay = 2;
            }
            {
                let mut i = self.lock();
                i.connected = false;
                if let Err(e) = &res {
                    i.error = e.to_string();
                }
            }
            self.changed();
            if let Err(e) = res {
                log::warn!("discord: {e}");
                if e.to_string().contains("logged this session out") {
                    break;
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(crate::client_id::jitter(Duration::from_secs(delay), 0.2)) => {}
                _ = stop_rx.changed() => break,
            }
            delay = (delay * 2).min(60);
        }
        let mut i = self.lock();
        if i.run == run {
            i.stop = None;
        }
    }

    /// One gateway session: identify (or resume), then events until it closes.
    async fn session(&self) -> R<()> {
        let token = self.token().ok_or_else(|| err("not logged in"))?;
        // Force one fresh READY after upgrading so all server channels and message requests
        // get tagged in SQLite immediately without requiring a logout. A resume also needs the
        // server map of an earlier READY in this process (a resume brings none).
        let need_fresh = self.inbox.setting(&self.skey("req_v1")).unwrap_or_default() != "1"
            || !self.readied.load(std::sync::atomic::Ordering::Acquire);
        let resume: Value = if need_fresh {
            Value::Null
        } else {
            self.inbox.setting(&self.skey("resume")).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
        };
        let url = resume["url"].as_str().map(|u| format!("{u}/?encoding=json&v=9")).unwrap_or_else(|| GATEWAY.to_string());
        let mut ws = ws_connect(&url, &self.browser().user_agent()).await?;
        let (gw_tx, mut gw_rx) = mpsc::unbounded_channel::<String>();
        *self.gw.lock().unwrap_or_else(|e| e.into_inner()) = Some(gw_tx);
        let mut seq: Option<i64> = resume["seq"].as_i64();
        let mut beat = tokio::time::interval(Duration::from_secs(40));
        beat.tick().await;
        let mut acked = true;
        loop {
            tokio::select! {
                _ = beat.tick() => {
                    if !acked {
                        return Err(err("the gateway stopped answering"));
                    }
                    acked = false;
                    ws.send(WsMessage::text(json!({ "op": 1, "d": seq }).to_string())).await.map_err(err)?;
                }
                Some(out) = gw_rx.recv() => {
                    ws.send(WsMessage::text(out)).await.map_err(err)?;
                }
                msg = ws.next() => {
                    let msg = match msg {
                        Some(Ok(m)) => m,
                        Some(Err(e)) => return Err(err(e)),
                        None => return Err(err("the gateway closed")),
                    };
                    if msg.is_close() {
                        let code = msg.as_close().map(|(c, _)| u16::from(c)).unwrap_or(0);
                        if code == 4004 {
                            self.inbox.set_setting(&self.skey("token"), "");
                            return Err(err("Discord logged this session out"));
                        }
                        if matches!(code, 4007 | 4009) {
                            // Bad sequence or timed-out session: it can't be resumed.
                            self.inbox.set_setting(&self.skey("resume"), "");
                        }
                        return Err(err(format!("the gateway closed ({code})")));
                    }
                    let Some(text) = msg.as_text() else { continue };
                    let v: Value = match serde_json::from_str(text) { Ok(v) => v, Err(_) => continue };
                    if let Some(s) = v["s"].as_i64() {
                        seq = Some(s);
                    }
                    match v["op"].as_i64().unwrap_or(-1) {
                        10 => {
                            let ms = v["d"]["heartbeat_interval"].as_u64().unwrap_or(41250);
                            beat = tokio::time::interval(Duration::from_millis(ms));
                            beat.tick().await;
                            let hello = if let (Some(sid), Some(s)) = (resume["session_id"].as_str(), seq) {
                                json!({ "op": 6, "d": { "token": token, "session_id": sid, "seq": s } })
                            } else {
                                let mut props = self.base_properties();
                                props["is_fast_connect"] = json!(false);
                                props["gateway_connect_reasons"] = json!("AppSkeleton");
                                json!({ "op": 2, "d": {
                                    "token": token, "capabilities": CAPABILITIES, "properties": props,
                                    "presence": { "status": "unknown", "since": 0, "activities": [], "afk": false },
                                    "compress": false, "client_state": { "guild_versions": {} },
                                }})
                            };
                            ws.send(WsMessage::text(hello.to_string())).await.map_err(err)?;
                        }
                        11 => acked = true,
                        1 => { ws.send(WsMessage::text(json!({ "op": 1, "d": seq }).to_string())).await.map_err(err)?; }
                        7 => return Err(err("the gateway asked to reconnect")),
                        9 => {
                            // Session can't be resumed: start a new one.
                            self.inbox.set_setting(&self.skey("resume"), "");
                            return Err(err("the gateway session ended"));
                        }
                        0 => {
                            let t = v["t"].as_str().unwrap_or_default().to_string();
                            if t == "READY" {
                                let d = &v["d"];
                                self.inbox.set_setting(&self.skey("resume"), &json!({
                                    "session_id": d["session_id"], "url": d["resume_gateway_url"], "seq": seq,
                                }).to_string());
                                {
                                    let mut i = self.lock();
                                    i.connected = true;
                                    i.error.clear();
                                }
                                self.changed();
                                let ready_gen = self.ready_gen.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
                                let dc = self.clone();
                                let d = d.clone();
                                tokio::spawn(async move { dc.ready(d, ready_gen).await });
                            } else if t == "RESUMED" {
                                {
                                    let mut i = self.lock();
                                    i.connected = true;
                                    i.error.clear();
                                }
                                self.changed();
                            } else {
                                self.dispatch(&t, &v["d"]);
                            }
                            if let Some(s) = seq {
                                // Keeps the sequence for a resume after a short drop.
                                if s % 50 == 0 {
                                    let mut r: Value = self.inbox.setting(&self.skey("resume")).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(json!({}));
                                    r["seq"] = json!(s);
                                    self.inbox.set_setting(&self.skey("resume"), &r.to_string());
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// The account's direct and group chats; their last messages are loaded.
    async fn ready(&self, d: Value, ready_gen: u64) {
        if let Some(me) = d.get("user") {
            self.inbox.set_setting(&self.skey("me"), me["id"].as_str().unwrap_or_default());
            let name = me["global_name"].as_str().filter(|s| !s.is_empty()).or(me["username"].as_str()).unwrap_or_default();
            self.inbox.set_setting(&self.skey("name"), name);
        }
        // Friends' nicknames first: they name the direct chats made below.
        self.nicknames_from_ready(&d["relationships"]);
        let users: Vec<Value> = d["users"].as_array().cloned().unwrap_or_default();
        for u in &users {
            self.profile(u);
        }
        // Servers first: materialize every visible server channel locally RIGHT AWAY (zero HTTP
        // calls) so the Discord server rail populates immediately before DM history fetches run.
        let server_mentions = self.ready_guilds(&d);
        self.readied.store(true, std::sync::atomic::Ordering::Release);
        if !self.still(ready_gen) {
            return;
        }
        // Servers left (or deleted) while the app was away: their chats go, as in Discord.
        // READY lists every server the user is in, unavailable ones too (by ID).
        if let Some(list) = d["guilds"].as_array().filter(|l| !l.is_empty()) {
            let ids: Vec<&str> = list.iter().filter_map(|g| g["id"].as_str()).collect();
            let me = self.me().unwrap_or_default();
            let gone: Vec<String> = {
                let db = self.inbox.db();
                db.prepare("SELECT room_id, parent FROM room WHERE network=? AND login_id=? AND server<>'' AND parent<>''")
                    .and_then(|mut st| {
                        st.query_map(rusqlite::params![NET, me], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                            .map(|rows| rows.flatten().filter(|(_, gid)| !ids.contains(&gid.as_str())).map(|(room, _)| room).collect())
                    })
                    .unwrap_or_default()
            };
            if !gone.is_empty() {
                log::info!("discord servers: {} chats of servers left removed", gone.len());
                self.forget_rooms(&gone);
            }
        }
        self.materialize(None);
        let mut channels: Vec<Value> = d["private_channels"].as_array().cloned().unwrap_or_default();
        {
            let kinds = |list: &[Value]| {
                let mut k = std::collections::BTreeMap::<i64, usize>::new();
                for c in list {
                    *k.entry(c["type"].as_i64().unwrap_or(-1)).or_default() += 1;
                }
                k
            };
            let guilds = d["guilds"].as_array().cloned().unwrap_or_default();
            let guild_channels: Vec<Value> = guilds.iter().flat_map(|g| g["channels"].as_array().cloned().unwrap_or_default()).collect();
            let reqs = channels.iter().filter(|c| c["is_message_request"].as_bool() == Some(true)).count();
            let spams = channels.iter().filter(|c| c["is_spam"].as_bool() == Some(true)).count();
            log::info!(
                "discord ready: private channels {:?} (requests {}, spam {}), users {} ({} with a picture), guilds {} (keys {:?}), guild channels {:?}, keys {:?}",
                kinds(&channels),
                reqs,
                spams,
                users.len(),
                users.iter().filter(|u| u["avatar"].is_string()).count(),
                guilds.len(),
                guilds.first().and_then(Value::as_object).map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
                kinds(&guild_channels),
                d.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
            );
        }
        // Newest first: the chats someone is most likely to open.
        channels.sort_by_key(|c| std::cmp::Reverse(c["last_message_id"].as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0)));
        // Materialize & classify EVERY private channel locally first (including message requests & spam)
        // so existing SQLite rooms are tagged cleanly with zero extra HTTP calls.
        let mut fetch_targets: Vec<(String, String)> = Vec::new();
        let mut normal_n = 0usize;
        let mut req_n = 0usize;
        for c in &channels {
            let Some(room) = self.channel_room(c, &users) else { continue };
            let id = c["id"].as_str().unwrap_or_default();
            let is_req = c["is_message_request"].as_bool() == Some(true) || c["is_spam"].as_bool() == Some(true);
            let want = if is_req {
                req_n += 1;
                req_n <= 20
            } else {
                normal_n += 1;
                normal_n <= 60
            };
            if want && self.inbox.db().query_row("SELECT 1 FROM rs_message WHERE room_id=? LIMIT 1", [&room], |_| Ok(())).is_err() {
                fetch_targets.push((room, id.to_string()));
            }
        }
        self.inbox.set_setting(&self.skey("req_v1"), "1");
        // Chats muted there (or no longer): here too, once their rooms exist.
        self.mutes_from_settings(&d["user_guild_settings"]);
        for (room, id) in fetch_targets {
            if !self.still(ready_gen) {
                return;
            }
            if let Ok(Value::Array(msgs)) = self.call(wreq::Method::GET, &format!("/channels/{id}/messages?limit=30"), None).await {
                for m in msgs.iter().rev() {
                    self.store(&room, m, false);
                }
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        // Direct messages unread as Discord counts them (read on another device meanwhile).
        for c in &channels {
            let Some(id) = c["id"].as_str() else { continue };
            if let Some(room) = self.room_of_channel(id) {
                self.dm_unread_from_discord(&room, id, crate::dc_guild::snowflake(&c["last_message_id"]));
            }
        }
        let private: Vec<String> = channels.iter().filter_map(|c| c["id"].as_str().map(String::from)).collect();
        self.ready_servers(&server_mentions, &private, ready_gen).await;
    }

    /// Every visible text channel (of one server, or of all) as a chat here, without any
    /// request: the servers and their categories show at once, messages load when opened.
    fn materialize(&self, guild: Option<&str>) {
        let visible = {
            let me = self.me().unwrap_or_default();
            self.guilds.lock().unwrap_or_else(|e| e.into_inner()).all_visible(&me, guild)
        };
        for ch in &visible {
            if let Some(room) = self.server_room(ch) {
                self.unread_from_discord(&room, ch);
            }
        }
    }

    /// Chats of channels or servers that are gone (deleted, left, no longer visible): removed
    /// here with their messages, as Discord no longer shows them.
    fn forget_rooms(&self, rooms: &[String]) {
        for room in rooms {
            {
                let db = self.inbox.db();
                let _ = db.execute_batch("BEGIN");
                for sql in [
                    // What its messages left elsewhere first (deletions kept, transcripts,
                    // receipts, hidden marks), found through the events.
                    "DELETE FROM deleted_kept WHERE event_id IN (SELECT event_id FROM event WHERE room_id=?1)",
                    "DELETE FROM transcript WHERE event_id IN (SELECT event_id FROM event WHERE room_id=?1)",
                    "DELETE FROM msg_receipt WHERE event_id IN (SELECT event_id FROM event WHERE room_id=?1)",
                    "DELETE FROM hidden WHERE event_id IN (SELECT event_id FROM event WHERE room_id=?1)",
                    "DELETE FROM chat_setting WHERE room_id=?1",
                    "DELETE FROM reaction WHERE room_id=?1",
                    "DELETE FROM receipt WHERE room_id=?1",
                    "DELETE FROM member WHERE room_id=?1",
                    "DELETE FROM draft WHERE room_id=?1",
                    "DELETE FROM scheduled WHERE room_id=?1",
                    "DELETE FROM starred WHERE room_id=?1",
                    "DELETE FROM rs_media WHERE room_id=?1",
                    "DELETE FROM rs_message WHERE room_id=?1",
                    "DELETE FROM event WHERE room_id=?1",
                    "DELETE FROM room WHERE room_id=?1",
                ] {
                    let _ = db.execute(sql, [room]);
                }
                let _ = db.execute_batch("COMMIT");
            }
            self.inbox.emit("room_deleted", room, "", NET, None);
        }
    }

    /// The chats of one server (`parent` is its ID).
    fn rooms_of_guild(&self, guild: &str) -> Vec<String> {
        let me = self.me().unwrap_or_default();
        let db = self.inbox.db();
        db.prepare("SELECT room_id FROM room WHERE network=? AND login_id=? AND server<>'' AND parent=?")
            .and_then(|mut st| st.query_map(rusqlite::params![NET, me, guild], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().collect()))
            .unwrap_or_default()
    }

    /// A server channel's chat was opened: what it missed while the app was away (or while
    /// its server was passive) is fetched, once, if Discord has newer messages than here.
    /// Cheap when it is up to date: no request.
    pub(crate) fn want_fresh(&self, room: &str) {
        let Some((_, _, channel)) = self.inbox.portal(room) else { return };
        let last = self.guilds.lock().unwrap_or_else(|e| e.into_inner()).chans.get(&channel).map(|c| c.last).unwrap_or(0);
        let newest = self.newest_here(room);
        // Nothing here yet: the timeline's first page loads it (`want_older`).
        if newest != 0 && last > newest {
            self.want_catch_up(room.to_string(), channel);
        }
    }

    /// READY's servers, channels, the user's roles and read states into the map. Returns the
    /// unread mentions per channel.
    fn ready_guilds(&self, d: &Value) -> std::collections::HashMap<String, i64> {
        let me = self.me().unwrap_or_default();
        let guilds = d["guilds"].as_array().cloned().unwrap_or_default();
        let merged = d["merged_members"].as_array().cloned().unwrap_or_default();
        let mut g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
        // READY is the whole state: servers left and channels deleted meanwhile go. Threads
        // looked up one by one (READY lists only the active ones) are kept for their server.
        let threads: Vec<(String, dc_guild::Chan)> =
            g.chans.iter().filter(|(_, c)| matches!(c.kind, 10..=12)).map(|(id, c)| (id.clone(), c.clone())).collect();
        *g = Guilds::default();
        if let Some(order) = settings_order(&d["user_settings_proto"]) {
            g.order = order;
        }
        let mut with_roles = 0;
        for (i, guild) in guilds.iter().enumerate() {
            if guild["unavailable"].as_bool() == Some(true) {
                continue; // comes later as GUILD_CREATE
            }
            let mine = merged.get(i).and_then(Value::as_array).and_then(|l| l.iter().find(|m| m["user_id"].as_str() == Some(&me)));
            with_roles += mine.is_some() as usize;
            g.add_guild(guild, mine);
            let gid = guild["id"].as_str().unwrap_or_default();
            for t in guild["threads"].as_array().into_iter().flatten() {
                g.add_channel(t, gid);
            }
            self.note_voice_states(gid, &guild["voice_states"]);
        }
        for (id, c) in threads {
            if g.guilds.contains_key(&c.guild) {
                g.chans.entry(id).or_insert(c);
            }
        }
        let mentions = g.add_read_state(&d["read_state"]);
        let settings = g.add_settings(&d["user_guild_settings"]);
        let overrides: usize = g.guilds.values().map(|x| x.overrides.len()).sum();
        log::info!(
            "discord servers: {} servers ({} with the user's roles, {} with settings, {} channel overrides, levels {:?}), {} channels, {} read states, {} with unread mentions",
            g.guilds.len(),
            with_roles,
            settings,
            overrides,
            g.guilds.values().filter(|x| !x.name.is_empty()).map(|x| (x.name.chars().take(16).collect::<String>(), x.notif.level, x.default_level, x.no_push, x.notif.muted_until != 0)).collect::<Vec<_>>(),
            g.chans.len(),
            g.read.len(),
            mentions.values().filter(|n| **n > 0).count(),
        );
        mentions
    }

    /// The server channels shown as chats: those picked from READY and those already here;
    /// what they missed is fetched.
    async fn ready_servers(&self, mentions: &std::collections::HashMap<String, i64>, private: &[String], ready_gen: u64) {
        let me = self.me().unwrap_or_default();
        // Every visible channel is already a chat here (`materialize`): only those Discord
        // picks (recent, with a read state, or with unread mentions) and those that concern the
        // user here (moved up, mentions) are caught up now; the others when they are opened.
        let picked = self.guilds.lock().unwrap_or_else(|e| e.into_inner()).pick(&me, mentions, now_ms(), 30, 50);
        let mut rooms: Vec<(String, String)> = vec![];
        // (room, channel, server, concerns the user here)
        let here: Vec<(String, String, String, bool)> = {
            let db = self.inbox.db();
            let mut st = match db.prepare("SELECT room_id, portal_id, server, (last_ts > 0 OR mentions > 0) FROM room WHERE network=? AND login_id=? AND is_dm=0") {
                Ok(st) => st,
                Err(_) => return,
            };
            st.query_map(rusqlite::params![NET, me], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|r| r.flatten().collect()).unwrap_or_default()
        };
        // A server chat whose channel READY doesn't list (a thread, a channel opened on a
        // mention) and never marked as its server's: Discord says which server it is in, so it
        // leaves "All" like the others.
        let unknown: Vec<String> = {
            let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            here.iter().filter(|(_, c, server, _)| server.is_empty() && !g.chans.contains_key(c) && !private.contains(c)).map(|x| x.1.clone()).collect()
        };
        for c in unknown.iter().take(20) {
            if !self.still(ready_gen) {
                return;
            }
            if let Ok(ch) = self.call(wreq::Method::GET, &format!("/channels/{c}"), None).await
                && let Some(gid) = ch["guild_id"].as_str() {
                    self.guilds.lock().unwrap_or_else(|e| e.into_inner()).add_channel(&ch, gid);
                    self.server_room(c);
                }
        }
        if !unknown.is_empty() {
            log::info!("discord servers: {} chats without their server looked up", unknown.len());
        }
        {
            let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            let mut mine: Vec<(String, String)> =
                here.into_iter().filter(|(_, c, _, concerns)| *concerns && g.chans.contains_key(c)).map(|(r, c, _, _)| (r, c)).collect();
            // The most recently active first, at most 60 (each is one to three requests).
            mine.sort_by_key(|(_, c)| std::cmp::Reverse(g.chans.get(c).map(|x| x.last).unwrap_or(0)));
            mine.truncate(60);
            rooms.extend(mine);
        }
        let before = rooms.len();
        for c in &picked {
            if rooms.iter().any(|(_, x)| x == c) {
                continue;
            }
            if let Some(room) = self.server_room(c) {
                rooms.push((room, c.clone()));
            }
        }
        log::info!("discord servers: {} chats ({} already here, {} picked now)", rooms.len(), before, picked.len());
        // Chats from the first version were muted when created and ordered by every message:
        // unmuted (Discord's settings decide now), ordered by the user's own messages.
        let flag = self.skey("servers_v2");
        if self.inbox.setting(&flag).is_none() {
            for (room, channel) in &rooms {
                self.server_room(channel);
                let _ = self.inbox.db().execute(
                    "UPDATE room SET muted_until=CASE WHEN muted_until=-1 THEN 0 ELSE muted_until END,
                        last_ts=COALESCE((SELECT MAX(ts) FROM event WHERE room_id=?1 AND sender=?2), 0) WHERE room_id=?1",
                    rusqlite::params![room, crate::inbox::ME],
                );
            }
            self.inbox.set_setting(&flag, "1");
            log::info!("discord servers: {} chats moved to mention ordering", rooms.len());
        }
        let mut fetched = 0;
        for (room, channel) in &rooms {
            if !self.still(ready_gen) {
                return;
            }
            let last = self.guilds.lock().unwrap_or_else(|e| e.into_inner()).chans.get(channel).map(|c| c.last).unwrap_or(0);
            let newest = self.newest_here(room);
            if newest != 0 && newest >= last {
                // Refreshed name and picture, nothing missed.
                self.server_room(channel);
                self.unread_from_discord(room, channel);
                continue;
            }
            self.server_room(channel);
            match self.catch_up(room, channel, false).await {
                Ok(n) => fetched += n,
                Err(e) => log::warn!("discord server catch-up: {e}"),
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        log::info!("discord servers: {fetched} messages caught up");
    }

    /// The chat of a server channel, created or renamed, marked as its server's. None for a
    /// channel not in the map.
    fn server_room(&self, channel: &str) -> Option<String> {
        let (name, icon, server, gid) = {
            let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            let c = g.chans.get(channel)?;
            let server = g.guilds.get(&c.guild).map(|x| x.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Discord".into());
            (g.room_name(channel)?, g.icon(&c.guild), server, c.guild.clone())
        };
        let me = self.me().unwrap_or_default();
        let (room, _) = self.inbox.room_for(NET, &me, channel, false, &name);
        self.inbox.set_server(&room, &server, &gid);
        if let Some(icon) = icon {
            self.inbox.set_room_field(&room, "avatar", &icon);
        }
        Some(room)
    }

    /// A server channel as the app lists it under its server: its own name, its category,
    /// their places, its kind, and whether it has messages the user hasn't read on Discord.
    pub(crate) fn channel_meta(&self, channel: &str) -> Option<Value> {
        let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
        let c = g.chans.get(channel)?;
        // A thread sits under its channel, in that channel's category (as in Discord).
        let thread = matches!(c.kind, 10..=12);
        let parent = if thread { g.chans.get(&c.parent) } else { None };
        let cat_id = parent.map(|p| &p.parent).unwrap_or(&c.parent);
        let cat = g.chans.get(cat_id).filter(|p| p.kind == 4);
        Some(json!({
            "channel": c.name, "channel_type": c.kind,
            "channel_pos": parent.map(|p| p.position).unwrap_or(c.position),
            "category": cat.map(|p| p.name.clone()).unwrap_or_default(),
            "category_pos": cat.map(|p| p.position).unwrap_or(-1),
            // The server's place in the user's own list (Discord's folders); -1 when unknown.
            "server_pos": g.order.get(&c.guild).copied().unwrap_or(-1),
            // Unread as Discord's list shows it: never opened counts from the join, muted
            // channels (or servers) don't show it.
            "has_new": g.has_new(channel, now_ms()),
        }))
    }

    /// A server channel Discord has unread messages in: its last message (to mark read up to).
    pub(crate) fn unread_last(&self, channel: &str) -> Option<String> {
        let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
        let c = g.chans.get(channel)?;
        (c.last > g.read_or_joined(channel).unwrap_or(0)).then(|| c.last.to_string())
    }

    /// The last message the user read in a server channel, as Discord keeps it.
    pub(crate) fn read_marker(&self, channel: &str) -> Option<u64> {
        let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
        g.chans.contains_key(channel).then(|| g.read.get(channel).copied()).flatten()
    }

    /// The newest message here from Discord (its snowflake), 0 for none.
    fn newest_here(&self, room: &str) -> u64 {
        self.inbox
            .db()
            .query_row("SELECT COALESCE(MAX(CAST(remote_id AS INTEGER)), 0) FROM rs_message WHERE room_id=? AND remote_id GLOB '[0-9]*'", [room], |r| r.get::<_, i64>(0))
            .unwrap_or(0) as u64
    }

    /// Unread as Discord counts it: its unread mentions (every message after the read state
    /// in a channel the user follows for all). A chat with unread mentions moves up to its
    /// last message.
    fn unread_from_discord(&self, room: &str, channel: &str) {
        let (marker, mentions, follows) = {
            let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            let Some(marker) = g.read.get(channel).copied() else { return };
            let guild = g.chans.get(channel).map(|c| c.guild.clone()).unwrap_or_default();
            let (level, chosen, muted) = g.level(channel, &guild, now_ms());
            (marker, g.mention_counts.get(channel).copied().unwrap_or(0), level == 0 && chosen && !muted)
        };
        let db = self.inbox.db();
        let unread: i64 = if follows {
            db.query_row(
                "SELECT COUNT(*) FROM rs_message m JOIN event e ON e.event_id=m.event_id
                  WHERE m.room_id=?1 AND e.sender<>?3 AND m.remote_id GLOB '[0-9]*' AND CAST(m.remote_id AS INTEGER)>?2",
                rusqlite::params![room, marker as i64, crate::inbox::ME],
                |r| r.get::<_, i64>(0),
            )
            .unwrap_or(0)
            // Mentions are unread messages too (some may not be fetched here).
            .max(mentions)
        } else {
            mentions
        };
        // Only a change is told (every channel goes through here at each READY).
        let n = db
            .execute(
                "UPDATE room SET unread=?2, mentions=?3 WHERE room_id=?1 AND marked_unread=0 AND (unread<>?2 OR mentions<>?3)",
                rusqlite::params![room, unread, mentions],
            )
            .unwrap_or(0);
        if mentions > 0 {
            let _ = db.execute("UPDATE room SET last_ts=MAX(last_ts, COALESCE((SELECT MAX(ts) FROM event WHERE room_id=?1), 0)) WHERE room_id=?1", [room]);
        }
        drop(db);
        if n > 0 {
            self.inbox.emit("room", room, "", NET, None);
        }
    }

    /// Fetches what a server chat missed (its last 30 messages when it has none): at READY
    /// quietly, on a passive server's update as live messages. Returns how many came.
    async fn catch_up(&self, room: &str, channel: &str, live: bool) -> R<usize> {
        let mut newest = self.newest_here(room);
        let mut stored = 0;
        if newest == 0 {
            let page = self.call(wreq::Method::GET, &format!("/channels/{channel}/messages?limit=30"), None).await?;
            for m in page.as_array().into_iter().flatten().rev() {
                stored += self.store_server(room, m, false).is_some() as usize;
            }
        } else {
            for _ in 0..3 {
                let page = self.call(wreq::Method::GET, &format!("/channels/{channel}/messages?after={newest}&limit=100"), None).await?;
                let mut page: Vec<Value> = page.as_array().cloned().unwrap_or_default();
                page.sort_by_key(|m| snowflake(&m["id"]));
                for m in &page {
                    stored += self.store_server(room, m, live).is_some() as usize;
                }
                newest = page.last().map(|m| snowflake(&m["id"])).unwrap_or(newest).max(newest);
                if page.len() < 100 {
                    break;
                }
            }
        }
        if !live {
            self.unread_from_discord(room, channel);
        }
        Ok(stored)
    }

    /// A passive server's channel moved on: its new messages are fetched (once at a time per
    /// channel; an update meanwhile fetches again after).
    fn want_catch_up(&self, room: String, channel: String) {
        {
            let mut c = self.catching.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(dirty) = c.get_mut(&channel) {
                *dirty = true;
                return;
            }
            c.insert(channel.clone(), false);
        }
        let dc = self.clone();
        tokio::spawn(async move {
            loop {
                match dc.catch_up(&room, &channel, true).await {
                    Ok(n) => {
                        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                        let total = N.fetch_add(n, std::sync::atomic::Ordering::Relaxed) + n;
                        log::info!("discord passive server: {n} new messages ({total} so far)");
                    }
                    Err(e) => log::warn!("discord server update: {e}"),
                }
                let mut c = dc.catching.lock().unwrap_or_else(|e| e.into_inner());
                if c.get(&channel) == Some(&true) {
                    c.insert(channel.clone(), false);
                    continue;
                }
                c.remove(&channel);
                break;
            }
        });
    }

    /// A server message stored, and what it is to the user (Discord's notification settings):
    /// a mention for them moves the chat up, counts and notifies (even in a chat muted here);
    /// in a channel they follow for every message, like a group; otherwise it only shows in
    /// its chat. Caught up (not live), only what Discord hasn't seen read counts.
    fn store_server(&self, room: &str, m: &Value, live: bool) -> Option<String> {
        let event = self.store(room, m, live)?;
        let me = self.me().unwrap_or_default();
        let channel = m["channel_id"].as_str().unwrap_or_default();
        let (interest, read) = {
            let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            (g.interest(channel, m, &me, now_ms()), g.read.get(channel).copied().unwrap_or(0))
        };
        if interest == dc_guild::Interest::Quiet {
            return Some(event);
        }
        let ts = m["timestamp"].as_str().and_then(parse_time).unwrap_or_else(now_ms);
        let unread = live || snowflake(&m["id"]) > read;
        self.inbox.server_bump(room, ts, interest == dc_guild::Interest::Mention, unread);
        let (pushes, follows, label) = {
            let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            (g.pushes(channel), g.channel_follows(channel, now_ms()), g.label(channel))
        };
        let notify = pushes && match interest {
            dc_guild::Interest::Mention => unread,
            _ => live && follows && self.inbox.notifies(room),
        };
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        log::info!("discord: server message for the user in {label} ({interest:?}, live {live}, notify {notify}; {n} so far)");
        if notify {
            self.inbox.emit("notify", room, &event, NET, None);
        }
        Some(event)
    }

    /// A message in a server channel without a chat here: one for the user opens the chat
    /// (with the channel's recent messages).
    fn mentioned_in_new_channel(&self, d: &Value) {
        let me = self.me().unwrap_or_default();
        let channel = d["channel_id"].as_str().unwrap_or_default().to_string();
        let guild = d["guild_id"].as_str().unwrap_or_default().to_string();
        let interest = self.guilds.lock().unwrap_or_else(|e| e.into_inner()).interest(&channel, d, &me, now_ms());
        if interest != dc_guild::Interest::Mention {
            return;
        }
        let (dc, m) = (self.clone(), d.clone());
        tokio::spawn(async move {
            let known = dc.guilds.lock().unwrap_or_else(|e| e.into_inner()).chans.contains_key(&channel);
            if !known {
                // A thread or a channel the map doesn't have: Discord says what it is.
                if let Ok(c) = dc.call(wreq::Method::GET, &format!("/channels/{channel}"), None).await {
                    dc.guilds.lock().unwrap_or_else(|e| e.into_inner()).add_channel(&c, &guild);
                }
            }
            let Some(room) = dc.server_room(&channel) else { return };
            dc.store_server(&room, &m, true);
            if let Ok(Value::Array(page)) = dc.call(wreq::Method::GET, &format!("/channels/{channel}/messages?limit=30"), None).await {
                for p in page.iter().rev() {
                    dc.store(&room, p, false);
                }
            }
        });
    }

    /// People shown without a name: their Discord profiles (`GET /users/{id}`), 40 at most and
    /// 1.5 to 3.5 s apart, and the chats they are in drawn again (see `names.rs`).
    pub(crate) async fn fetch_users(&self, ids: &[String]) {
        let mut learned = vec![];
        for (n, id) in ids.iter().filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit())).take(40).enumerate() {
            if n > 0 {
                tokio::time::sleep(crate::client_id::jitter(std::time::Duration::from_millis(2500), 0.4)).await;
            }
            if let Ok(u) = self.call(wreq::Method::GET, &format!("/users/{id}"), None).await
                && u["id"].as_str() == Some(id.as_str())
            {
                learned.push(self.profile(&u));
            }
        }
        self.inbox.names_learned(NET, &learned);
    }

    fn profile(&self, u: &Value) -> String {
        let id = u["id"].as_str().unwrap_or_default();
        let name = u["global_name"].as_str().filter(|s| !s.is_empty()).or(u["username"].as_str()).unwrap_or_default();
        let avatar = avatar_of(u);
        let uid = Inbox::user_id(NET, id);
        self.inbox.set_profile(&uid, name, &avatar);
        uid
    }

    /// The room of a direct (type 1) or group (type 3) chat.
    fn channel_room(&self, c: &Value, users: &[Value]) -> Option<String> {
        let kind = c["type"].as_i64().unwrap_or(-1);
        if kind != 1 && kind != 3 {
            return None;
        }
        let id = c["id"].as_str()?;
        let me = self.me().unwrap_or_default();
        let recipients: Vec<Value> = match c["recipients"].as_array() {
            Some(r) => r.clone(),
            None => c["recipient_ids"]
                .as_array()
                .map(|ids| ids.iter().filter_map(|i| users.iter().find(|u| u["id"] == *i).cloned()).collect())
                .unwrap_or_default(),
        };
        let names: Vec<String> = recipients
            .iter()
            .map(|u| u["global_name"].as_str().filter(|s| !s.is_empty()).or(u["username"].as_str()).unwrap_or_default().to_string())
            .collect();
        let mut name = c["name"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| names.join(", "));
        // A friend's nickname names the direct chat, as in Discord.
        if kind == 1
            && let Some(nick) = recipients.first().and_then(|u| u["id"].as_str()).and_then(|id| self.nickname(id)) {
                name = nick;
            }
        let (room, _) = self.inbox.room_for(NET, &me, id, kind == 1, &name);
        if !name.is_empty() {
            self.inbox.set_room_field(&room, "name", &name);
        }
        for u in &recipients {
            let uid = self.profile(u);
            let n = u["global_name"].as_str().filter(|s| !s.is_empty()).or(u["username"].as_str()).unwrap_or_default();
            self.inbox.set_member(&room, &uid, n, "");
        }
        if kind == 3 {
            // A group DM's own icon.
            if let Some(icon) = c["icon"].as_str() {
                self.inbox.set_room_field(&room, "avatar", &format!("https://cdn.discordapp.com/channel-icons/{id}/{icon}.png?size=256"));
            }
        }
        if kind == 1
            && let Some(u) = recipients.first().filter(|u| u["id"].is_string()) {
                self.inbox.set_room_field(&room, "avatar", &avatar_of(u));
            }
        // Discord message requests & spam DMs stay separate from regular DMs (mailbox icon in Discord).
        if c.get("is_message_request").is_some() || c.get("is_spam").is_some() {
            let is_req = c["is_message_request"].as_bool() == Some(true) || c["is_spam"].as_bool() == Some(true);
            self.inbox.set_request(&room, is_req);
        }
        Some(room)
    }

    /// Whether this DM is still a message request (or spam) the user hasn't accepted.
    fn pending_request(&self, channel: &str) -> bool {
        self.room_of_channel(channel).is_some_and(|room| self.inbox.is_request(&room))
    }

    fn room_of_channel(&self, channel: &str) -> Option<String> {
        let me = self.me().unwrap_or_default(); // before the database is locked
        self.inbox
            .db()
            .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, me, channel], |r| r.get(0))
            .ok()
    }

    fn dispatch(&self, t: &str, d: &Value) {
        {
            // Each kind of event once, and how many server messages arrive (counts only).
            static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
            static GUILD_MSGS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
            if !seen.iter().any(|s| s == t) {
                seen.push(t.to_string());
                log::info!("discord event {t}");
            }
            if t == "MESSAGE_CREATE" && d.get("guild_id").is_some_and(|g| !g.is_null()) {
                let n = GUILD_MSGS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                if n == 1 || n.is_multiple_of(50) {
                    log::info!("discord: {n} server messages so far");
                }
            }
        }
        if t == "VOICE_STATE_UPDATE" {
            // Who is in a server's voice channels (dc_interact.rs).
            self.note_voice_state(d);
        }
        if matches!(t, "CALL_CREATE" | "CALL_UPDATE" | "CALL_DELETE" | "VOICE_STATE_UPDATE" | "VOICE_SERVER_UPDATE") {
            self.on_call_event(t, d);
        }
        let channel = d["channel_id"].as_str().unwrap_or_default();
        let guild = d["guild_id"].as_str().filter(|g| !g.is_empty());
        match t {
            // The user rearranged their servers (on another device): the list follows.
            "USER_SETTINGS_PROTO_UPDATE" if d["settings"]["type"].as_i64() == Some(1) => {
                if let Some(order) = settings_order(&d["settings"]["proto"]) {
                    self.guilds.lock().unwrap_or_else(|e| e.into_inner()).order = order;
                    self.refresh_server_rooms(None);
                }
            }
            "GUILD_CREATE" | "GUILD_UPDATE" => {
                let me = self.me().unwrap_or_default();
                let mine = d["members"].as_array().and_then(|l| l.iter().find(|m| m["user"]["id"].as_str() == Some(&me) || m["user_id"].as_str() == Some(&me)));
                let gid = d["id"].as_str().unwrap_or_default().to_string();
                {
                    let mut g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
                    g.add_guild(d, mine);
                    for th in d["threads"].as_array().into_iter().flatten() {
                        g.add_channel(th, &gid);
                    }
                }
                if d.get("voice_states").is_some() {
                    self.note_voice_states(&gid, &d["voice_states"]);
                }
                self.refresh_server_rooms(Some(&gid));
                // A server joined (or one that came later than READY): its channels show at once.
                self.materialize(Some(&gid));
            }
            "GUILD_DELETE" => {
                if d["unavailable"].as_bool() != Some(true) {
                    // Left, kicked or deleted: the server goes from the list, as in Discord.
                    let gid = d["id"].as_str().unwrap_or_default().to_string();
                    {
                        let mut g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
                        g.guilds.remove(&gid);
                        g.chans.retain(|_, c| c.guild != gid);
                    }
                    if !gid.is_empty() {
                        let rooms = self.rooms_of_guild(&gid);
                        self.forget_rooms(&rooms);
                    }
                }
            }
            "GUILD_MEMBER_UPDATE" => {
                let me = self.me().unwrap_or_default();
                if d["user"]["id"].as_str() == Some(&me)
                    && let Some(gid) = guild {
                        let found = match self.guilds.lock().unwrap_or_else(|e| e.into_inner()).guilds.get_mut(gid) {
                            Some(g) => {
                                g.my_roles = Some(d["roles"].as_array().map(|r| r.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default());
                                true
                            }
                            None => false,
                        };
                        // New roles can open channels.
                        if found {
                            self.materialize(Some(gid));
                        }
                    }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE" if guild.is_some() => {
                self.guilds.lock().unwrap_or_else(|e| e.into_inner()).add_channel(d, guild.unwrap_or_default());
                let id = d["id"].as_str().unwrap_or_default();
                let me = self.me().unwrap_or_default();
                let (text, visible) = {
                    let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
                    (dc_guild::is_text(d["type"].as_i64().unwrap_or(-1)), g.can_view(id, &me))
                };
                match self.room_of_channel(id) {
                    // No longer visible (permissions changed): its chat goes, as in Discord.
                    Some(room) if text && !visible => self.forget_rooms(&[room]),
                    Some(_) => {
                        self.server_room(id);
                    }
                    // A new channel shows in its server's list at once.
                    None if text && visible => {
                        self.server_room(id);
                    }
                    None => {}
                }
            }
            "CHANNEL_DELETE" | "THREAD_DELETE" if guild.is_some() => {
                let id = d["id"].as_str().unwrap_or_default();
                self.guilds.lock().unwrap_or_else(|e| e.into_inner()).chans.remove(id);
                if let Some(room) = self.room_of_channel(id) {
                    self.forget_rooms(&[room]);
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => {
                self.channel_room(d, &[]);
            }
            "CHANNEL_DELETE" => self.on_private_channel_delete(d),
            "CHANNEL_RECIPIENT_ADD" | "CHANNEL_RECIPIENT_REMOVE" => self.on_recipient(t, d),
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" | "RELATIONSHIP_REMOVE" => self.on_relationship(t, d),
            "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" | "GUILD_ROLE_DELETE" => self.on_role(t, d),
            "PASSIVE_UPDATE_V1" | "PASSIVE_UPDATE_V2" => self.passive_update(t, d),
            "USER_GUILD_SETTINGS_UPDATE" => {
                self.guilds.lock().unwrap_or_else(|e| e.into_inner()).add_settings(d);
                self.mutes_from_settings(d);
            }
            "MESSAGE_CREATE" if guild.is_some() => {
                let me = self.me().unwrap_or_default();
                let (was_new, is_new, quiet) = {
                    let mut g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
                    let before = g.has_new(channel, now_ms());
                    if let Some(c) = g.chans.get_mut(channel) {
                        c.last = c.last.max(snowflake(&d["id"]));
                    }
                    (before, g.has_new(channel, now_ms()), g.interest(channel, d, &me, now_ms()) == dc_guild::Interest::Quiet)
                };
                match self.room_of_channel(channel) {
                    // A channel never loaded here (every visible one is a chat): its messages
                    // aren't kept one by one (busy servers would rewrite the lists all the
                    // time); it shows as unread, and loads when opened.
                    Some(room) if quiet && self.newest_here(&room) == 0 => {
                        if !was_new && is_new {
                            self.inbox.emit("room", &room, "", NET, None);
                        }
                    }
                    Some(room) => {
                        if self.store_server(&room, d, true).is_some() {
                            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
                            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                            if n == 1 || n.is_multiple_of(20) {
                                log::info!("discord: {n} live server messages stored in chats");
                            }
                        }
                    }
                    None => self.mentioned_in_new_channel(d),
                }
            }
            "MESSAGE_CREATE" => {
                let room = match self.room_of_channel(channel) {
                    Some(r) => r,
                    None => {
                        // A first message in a new direct chat: its channel comes from the author.
                        let author = &d["author"];
                        let c = json!({ "id": channel, "type": 1, "recipients": [author] });
                        match self.channel_room(&c, &[]) {
                            Some(r) => r,
                            None => return,
                        }
                    }
                };
                self.store(&room, d, true);
            }
            "MESSAGE_UPDATE" => {
                let Some(room) = self.room_of_channel(channel) else { return };
                // A poll's new results or its end: the poll changes in place, not "edited".
                if d["poll"].is_object() {
                    let p = d["poll"].clone();
                    self.inbox.update_content(&room, d["id"].as_str().unwrap_or_default(), |c| crate::polls::dc_update(c, &p));
                    return;
                }
                // A whole message (Discord sends all of it; an older partial one is left).
                if d.get("content").is_some() {
                    self.update_message(&room, d);
                }
            }
            "MESSAGE_DELETE" => {
                if let Some(room) = self.room_of_channel(channel) {
                    self.delete_message(&room, d["id"].as_str().unwrap_or_default());
                }
            }
            // A moderator (or a bot) deleted many messages at once.
            "MESSAGE_DELETE_BULK" => {
                if let Some(room) = self.room_of_channel(channel) {
                    for id in d["ids"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        self.delete_message(&room, id);
                    }
                }
            }
            // Someone chose an answer of a poll or took it back (one event per answer).
            "MESSAGE_POLL_VOTE_ADD" | "MESSAGE_POLL_VOTE_REMOVE" => {
                let Some(room) = self.room_of_channel(channel) else { return };
                let user = d["user_id"].as_str().unwrap_or_default();
                let mine = Some(user.to_string()) == self.me();
                let who = if mine { crate::inbox::ME.to_string() } else { Inbox::user_id(NET, user) };
                let answer = d["answer_id"].as_i64().map(|n| n.to_string()).unwrap_or_else(|| d["answer_id"].as_str().unwrap_or_default().to_string());
                let add = t == "MESSAGE_POLL_VOTE_ADD";
                self.inbox.update_content(&room, d["message_id"].as_str().unwrap_or_default(), |c| crate::polls::dc_vote(c, &answer, &who, mine, add));
            }
            "MESSAGE_REACTION_ADD" | "MESSAGE_REACTION_REMOVE" => {
                let Some(room) = self.room_of_channel(channel) else { return };
                let user = d["user_id"].as_str().unwrap_or_default();
                let mine = Some(user.to_string()) == self.me();
                let key = emoji_key(&d["emoji"]);
                self.inbox.react_emoji(NET, &room, d["message_id"].as_str().unwrap_or_default(), user, mine, &key, t == "MESSAGE_REACTION_ADD", now_ms());
            }
            // A moderator took all the reactions (or all of one emoji) off a message.
            "MESSAGE_REACTION_REMOVE_ALL" | "MESSAGE_REACTION_REMOVE_EMOJI" => {
                let Some(room) = self.room_of_channel(channel) else { return };
                let Some(target) = self.inbox.event_of(&room, d["message_id"].as_str().unwrap_or_default()) else { return };
                let n = if t == "MESSAGE_REACTION_REMOVE_ALL" {
                    self.inbox.db().execute("DELETE FROM reaction WHERE target=?", [&target]).unwrap_or(0)
                } else {
                    let key = emoji_key(&d["emoji"]);
                    self.inbox.db().execute("DELETE FROM reaction WHERE target=? AND key=?", rusqlite::params![target, key]).unwrap_or(0)
                };
                if n > 0 {
                    self.inbox.emit("reaction", &room, &target, NET, None);
                }
            }
            // A bot answered a command or a button with a form to fill in (dc_interact.rs).
            "INTERACTION_MODAL_CREATE" => self.on_modal(d),
            "TYPING_START" => {
                let Some(room) = self.room_of_channel(channel) else { return };
                let user = d["user_id"].as_str().unwrap_or_default();
                if Some(user.to_string()) == self.me() {
                    return;
                }
                self.inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": Inbox::user_id(NET, user), "timeout_ms": 10000, "type": "text" })));
            }
            // Read (or marked unread) on another device: see dc_read.rs.
            "MESSAGE_ACK" => {
                if let Some(ack) = read::ack_of(d) {
                    self.on_ack(ack);
                }
            }
            _ => {}
        }
    }

    /// A group chat's system message, the line Discord shows for it: who was added or removed
    /// (or left), a call, a new name or icon, a pin. Its author is the message's sender; the
    /// person concerned is named when shown (`com.omnichat.notice`, see `notice_names`). The
    /// other kinds (a server's welcome, boosts, threads…) are not shown here: None.
    fn system_notice(&self, m: &Value, kind: i64, text: &str) -> Option<Value> {
        let author = m["author"]["id"].as_str().unwrap_or_default();
        let target = m["mentions"].as_array().and_then(|a| a.first()).filter(|u| u["id"].is_string());
        // The user themselves: "you" in the line (the app's own ID, never their Discord one).
        let me = self.me().unwrap_or_default();
        let target_uid = target.map(|u| if !me.is_empty() && u["id"].as_str() == Some(me.as_str()) { crate::inbox::ME.to_string() } else { self.profile(u) });
        let (notice, body) = match kind {
            1 => ("member_added", "Added a member"),
            2 if target.is_some_and(|u| u["id"].as_str() == Some(author)) => ("member_left", "Left the group"),
            2 => ("member_removed", "Removed a member"),
            3 => ("call_started", "Started a call"),
            4 => ("group_renamed", "Changed the group name"),
            5 => ("group_icon", "Changed the group icon"),
            // As WhatsApp's pins: the chat draws "X pinned a message" and goes to it (the
            // message is its reference, see `store`).
            6 => return Some(json!({ "msgtype": "m.notice", "body": "Pinned a message" })),
            _ => return None,
        };
        let mut n = json!({ "kind": notice });
        if let Some(uid) = target_uid.filter(|_| matches!(kind, 1 | 2)) {
            n["target"] = json!(uid);
        }
        if kind == 4 && !text.is_empty() {
            n["text"] = json!(text);
        }
        Some(json!({ "msgtype": "m.notice", "body": body, (crate::names::NOTICE): n }))
    }

    /// A message as the app's content (None for what isn't shown).
    fn content(&self, room: &str, m: &Value) -> Option<Value> {
        let text = m["content"].as_str().unwrap_or_default().to_string();
        let kind = m["type"].as_i64().unwrap_or(0);
        // A forwarded message is empty itself: what was forwarded is in its snapshot (text,
        // pictures, files, embeds), shown as if it had been sent here, marked as forwarded.
        if let Some(fwd) = m["message_snapshots"].as_array().and_then(|a| a.first()).map(|s| &s["message"]).filter(|x| x.is_object()) {
            let mut inner = fwd.clone();
            inner["type"] = json!(0);
            for k in ["author", "id", "channel_id", "guild_id"] {
                if inner[k].is_null() {
                    inner[k] = m[k].clone();
                }
            }
            if let Some(mut c) = self.content(room, &inner) {
                c["com.omnichat.forwarded"] = json!(true);
                if !text.is_empty() {
                    c["caption"] = json!(text);
                }
                return Some(c);
            }
        }
        // Text, replies, and bots' answers to commands (common in servers).
        if !matches!(kind, 0 | 19 | 20 | 23) {
            return self.system_notice(m, kind, &text);
        }
        if let Some(a) = m["attachments"].as_array().and_then(|a| a.first()) {
            // The other files are parts of their own (dc_parts.rs).
            let mut c = self.attachment_content(room, a);
            if !text.is_empty() {
                c["caption"] = json!(text);
            }
            return Some(c);
        }
        if let Some(s) = m["sticker_items"].as_array().and_then(|s| s.first()) {
            return Some(self.sticker_content(room, s));
        }
        // Only a GIF picker's link: the GIF itself, as Discord shows it (dc_parts.rs).
        if parts::plain_gif(m)
            && let Some(c) = self.embed_media(room, &m["embeds"][0]) {
                return Some(c);
            }
        // GIFs and videos played from embeds are parts of their own: not drawn again as cards.
        let trimmed = parts::without_media_embeds(m);
        let m = trimmed.as_ref().unwrap_or(m);
        // Embeds, bots' buttons and menus, custom emoji and times: drawn by the app from
        // `com.omnichat.discord` (dc_rich.rs).
        let embeds = crate::dc_rich::embeds(m);
        let blocks = crate::dc_rich::components(m);
        let emojis = crate::dc_rich::custom_emojis(&text);
        let (text, times) = crate::dc_rich::times_and_commands(&text);
        if text.is_empty() {
            let body = match crate::dc_rich::components_text(&blocks) {
                t if t.is_empty() => crate::dc_rich::embed_summary(&embeds),
                t => t,
            };
            if body.is_empty() && blocks.is_empty() {
                // A poll: question, answers with their emoji, counts, the user's choice, its end
                // (polls.rs); still words for previews and search.
                return crate::polls::dc_content(&m["poll"]);
            }
            // `summary`: the body is made from the embeds or the layout, which the app shows instead.
            let mut d = json!({ "embeds": embeds, "summary": true });
            if !blocks.is_empty() {
                d["components"] = json!(blocks);
                d["source"] = crate::dc_rich::interaction_source(m);
            }
            return Some(json!({ "msgtype": "m.text", "body": body, "com.omnichat.discord": d }));
        }
        let g = &self.guilds;
        let (body, pills) = dc_guild::render(&text, m, |kind, id| {
            let g = g.lock().unwrap_or_else(|e| e.into_inner());
            match kind {
                '#' => g.chans.get(id).map(|c| (c.name.clone(), 0)),
                _ => g.guilds.values().find_map(|x| x.roles.get(id).map(|r| (r.name.clone(), r.color))),
            }
        });
        // Markdown: the body without it, the formatting as HTML (richtext.rs).
        let mut c = json!({ "msgtype": "m.text" });
        // Mentions and emoji, already written out, stay as they are.
        let keep: Vec<String> = pills.iter().chain(emojis.iter()).filter_map(|p| p["t"].as_str().map(String::from)).collect();
        crate::richtext::discord_content_keeping(&body, &keep, &mut c);
        // A server's message: its mentions in colour, the author's role colour, and whether
        // it is for the user (highlighted as in Discord).
        let channel = m["channel_id"].as_str().unwrap_or_default();
        let me = self.me().unwrap_or_default();
        let server = {
            let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            g.chans.get(channel).map(|ch| {
                let color = g.guilds.get(&ch.guild).and_then(|x| dc_guild::name_color(x, &m["member"]["roles"]));
                (color, g.interest(channel, m, &me, now_ms()) == dc_guild::Interest::Mention)
            })
        };
        let extras = !emojis.is_empty() || !times.is_empty() || !embeds.is_empty() || !blocks.is_empty();
        if !pills.is_empty() || server.is_some() || extras {
            let mut d = json!({ "pills": pills });
            for (k, v) in [("emojis", emojis), ("times", times), ("embeds", embeds)] {
                if !v.is_empty() {
                    d[k] = json!(v);
                }
            }
            if !blocks.is_empty() {
                d["components"] = json!(blocks);
                d["source"] = crate::dc_rich::interaction_source(m);
            }
            if let Some((color, for_me)) = server {
                if let Some(color) = color {
                    d["color"] = json!(format!("#{color:06x}"));
                }
                if for_me {
                    d["for_me"] = json!(true);
                }
            }
            c["com.omnichat.discord"] = d;
        }
        Some(c)
    }

    fn store(&self, room: &str, m: &Value, live: bool) -> Option<String> {
        // Its text or first file, then each other file, sticker and GIF (dc_parts.rs).
        let mut parts = self.parts(room, m);
        if parts.is_empty() {
            return None;
        }
        let mut content = parts.remove(0).1;
        if let Some(reply) = m.pointer("/message_reference/message_id").and_then(Value::as_str)
            && let Some(ev) = self.inbox.event_of(room, reply) {
                content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
            }
        let author = m["author"]["id"].as_str().unwrap_or_default();
        let mine = Some(author.to_string()) == self.me();
        if !mine {
            let uid = self.profile(&m["author"]);
            let n = dc_guild::display(&m["author"], m.get("member"));
            self.inbox.set_member(room, &uid, &n, "");
        }
        let ts = m["timestamp"].as_str().and_then(parse_time).unwrap_or_else(now_ms);
        let event = self.inbox.add_message(NET, NewMessage {
            room,
            remote_id: m["id"].as_str().unwrap_or_default(),
            remote_sender: if mine { "" } else { author },
            mine,
            ts,
            content,
            status: "sent",
            // A group's system line (someone added, a pin) is shown, not notified.
            live: live && matches!(m["type"].as_i64().unwrap_or(0), 0 | 19 | 20 | 23),
        });
        self.store_parts(room, m["id"].as_str().unwrap_or_default(), &parts, author, mine, ts);
        // Everyone's reactions, as counts (Discord doesn't say who, past the user).
        if let Some(reactions) = m["reactions"].as_array() {
            let counts: Vec<(String, i64, bool)> = reactions.iter().map(|r| (emoji_key(&r["emoji"]), r["count"].as_i64().unwrap_or(1), r["me"].as_bool() == Some(true))).collect();
            self.inbox.reaction_counts(NET, room, m["id"].as_str().unwrap_or_default(), &counts, ts);
        }
        event
    }

    /// Renames the server chats (one server's, or all) after a change of name or picture.
    fn refresh_server_rooms(&self, guild: Option<&str>) {
        let chans: Vec<String> = {
            let g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            g.chans.iter().filter(|(_, c)| guild.is_none_or(|x| c.guild == x)).map(|(id, _)| id.clone()).collect()
        };
        for c in chans {
            if self.room_of_channel(&c).is_some() {
                self.server_room(&c);
            }
        }
    }

    /// A passive server (no live messages for it) says which channels moved on: the chats
    /// here fetch what they miss.
    fn passive_update(&self, t: &str, d: &Value) {
        static LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            let keys = |v: &Value| v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
            log::info!(
                "discord {t}: keys {:?}, channels {}, updated channels {}, first entry {:?}",
                keys(d),
                d["channels"].as_array().map(Vec::len).unwrap_or(0),
                d["updated_channels"].as_array().map(Vec::len).unwrap_or(0),
                d["updated_channels"].get(0).or(d["channels"].get(0)).map(keys).unwrap_or_default(),
            );
        }
        let lists = [&d["channels"], &d["updated_channels"]];
        let moved: Vec<String> = {
            let mut g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            let mut moved = vec![];
            for c in lists.iter().filter_map(|l| l.as_array()).flatten() {
                let Some(id) = c["id"].as_str() else { continue };
                let last = snowflake(&c["last_message_id"]);
                if let Some(ch) = g.chans.get_mut(id).filter(|ch| last > ch.last) {
                    ch.last = last;
                    moved.push(id.to_string());
                }
            }
            moved
        };
        for c in moved {
            let Some(room) = self.room_of_channel(&c) else { continue };
            let last = self.guilds.lock().unwrap_or_else(|e| e.into_inner()).chans.get(&c).map(|x| x.last).unwrap_or(0);
            // Only chats with messages here follow at once: every visible channel is a chat
            // now, and fetching each one that moves would flood Discord (rate limits). The
            // others show as unread (`has_new`) and load when opened.
            let newest = self.newest_here(&room);
            if newest != 0 && last > newest {
                self.want_catch_up(room, c);
            }
        }
    }

    /// The chat was scrolled up past its oldest message here: the pages before it are fetched.
    pub(crate) fn want_older(&self, room: &str) {
        static GATE: std::sync::LazyLock<crate::older::Gate> = std::sync::LazyLock::new(|| crate::older::Gate::new(Duration::from_secs(3)));
        if self.inbox.setting(&format!("dc.older.{room}")).is_some_and(|c| c.is_empty()) {
            return;
        }
        let (me, room2) = (self.clone(), room.to_string());
        GATE.run(room, async move {
            // A page of messages not shown (calls in some forms, threads) adds nothing: the next one.
            for i in 0..5 {
                if i > 0 {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                match me.load_older(&room2).await {
                    Ok(0) if me.inbox.setting(&format!("dc.older.{room2}")).is_some_and(|c| !c.is_empty()) => continue,
                    Ok(_) => break,
                    Err(e) => {
                        log::warn!("discord older messages: {e}");
                        break;
                    }
                }
            }
        });
    }

    /// The page of messages before the oldest one here; returns how many were new.
    async fn load_older(&self, room: &str) -> R<usize> {
        let here = crate::older::oldest_here(&self.inbox, room).and_then(|(id, _, _)| parts::message_id(&id).parse::<i64>().ok());
        let Some(before) = crate::older::anchor_id(self.inbox.setting(&format!("dc.older.{room}")).as_deref(), here) else { return Ok(0) };
        let (_, _, channel) = self.inbox.portal(room).ok_or_else(|| err("unknown chat"))?;
        let path = if before > 0 { format!("/channels/{channel}/messages?before={before}&limit=50") } else { format!("/channels/{channel}/messages?limit=50") };
        let page = self.call(wreq::Method::GET, &path, None).await?;
        let page = page.as_array().ok_or_else(|| err("Discord sent no messages"))?;
        Ok(self.add_older(room, page))
    }

    /// A page of older messages (newest first, as Discord sends them); saves where the next
    /// one starts. Returns how many were new.
    fn add_older(&self, room: &str, page: &[Value]) -> usize {
        let before = crate::older::count(&self.inbox, room);
        for m in page.iter().rev() {
            self.store(room, m, false);
        }
        let oldest = page.iter().filter_map(|m| m["id"].as_str()?.parse::<i64>().ok()).min();
        self.inbox.set_setting(&format!("dc.older.{room}"), &oldest.map(|id| id.to_string()).unwrap_or_default());
        (crate::older::count(&self.inbox, room) - before).max(0) as usize
    }

    // ---- Sending ----

    fn nonce() -> String {
        (((now_ms() - EPOCH_MS) as u64) << 22).to_string()
    }

    fn text_payload(channel: &str, text: &str, reply: Option<&str>, flags: u32) -> Value {
        // The composer's markers (*bold* …) in Discord's markdown.
        let text = crate::richtext::markers_to_discord(text);
        let mut body = json!({ "content": text, "nonce": Self::nonce(), "tts": false, "flags": flags, "mobile_network_type": "unknown" });
        if let Some(r) = reply {
            body["message_reference"] = json!({ "type": 0, "channel_id": channel, "message_id": parts::message_id(r), "fail_if_not_exists": true });
        }
        body
    }

    pub async fn send_text(&self, channel: &str, text: &str, reply: Option<&str>) -> R<String> {
        // Link previews off (privacy): Discord is asked not to embed the links (SUPPRESS_EMBEDS).
        let flags = if crate::inbox::link_previews_on(&self.inbox) { 0 } else { 1 << 2 };
        let body = Self::text_payload(channel, text, reply, flags);
        let v = self.call(wreq::Method::POST, &format!("/channels/{channel}/messages"), Some(body)).await?;
        Ok(v["id"].as_str().unwrap_or_default().to_string())
    }

    /// Sends a file: uploaded to Discord's storage first, then posted with the caption.
    pub async fn send_file(&self, channel: &str, data: Vec<u8>, name: &str, caption: &str, voice: Option<(f64, String)>) -> R<String> {
        let up = self
            .call(wreq::Method::POST, &format!("/channels/{channel}/attachments"), Some(json!({ "files": [{ "filename": name, "file_size": data.len(), "id": "0", "is_clip": false }] })))
            .await?;
        let a = up["attachments"].get(0).ok_or_else(|| err("Discord gave no upload address"))?;
        let upload_url = a["upload_url"].as_str().ok_or_else(|| err("Discord gave no upload address"))?;
        let uploaded = a["upload_filename"].as_str().unwrap_or_default().to_string();
        // The web client's upload: a cross-site request without cookies to the storage service.
        let rb = self.http.put(upload_url).headers(self.browser().headers());
        let resp = crate::chrome_net::fetch_without_cookies(rb, &wreq::Method::PUT, upload_url, PAGE).body(data).timeout(Duration::from_secs(300)).send().await.map_err(err)?;
        if !resp.status().is_success() {
            return Err(err(format!("upload failed: HTTP {}", resp.status())));
        }
        let mut att = json!({ "id": "0", "filename": name, "uploaded_filename": uploaded });
        let mut body = json!({ "content": crate::richtext::markers_to_discord(caption), "nonce": Self::nonce(), "channel_id": channel, "type": 0, "sticker_ids": [], "attachments": [] });
        if let Some((secs, waveform)) = voice {
            att["duration_secs"] = json!(secs);
            att["waveform"] = json!(waveform);
            body["flags"] = json!(8192);
        }
        body["attachments"] = json!([att]);
        let v = self.call(wreq::Method::POST, &format!("/channels/{channel}/messages"), Some(body)).await?;
        Ok(v["id"].as_str().unwrap_or_default().to_string())
    }

    // ---- Polls (polls.rs has their shape and the requests) ----

    /// Makes a poll; it shows at once (Discord's copy then changes nothing).
    pub async fn send_poll(&self, room: &str, channel: &str, p: &crate::polls::NewPoll) -> R<String> {
        let v = self.call(wreq::Method::POST, &format!("/channels/{channel}/messages"), Some(crate::polls::dc_create_body(p, &Self::nonce()))).await?;
        let id = v["id"].as_str().unwrap_or_default().to_string();
        self.store(room, &v, false);
        self.inbox.event_of(room, &id).ok_or_else(|| err("poll sent, but not shown yet"))
    }

    /// Votes (no answer: takes the votes back); shown at once, Discord's events then agree.
    pub async fn vote_poll(&self, room: &str, channel: &str, message: &str, answers: &[String]) -> R<()> {
        let (path, body) = crate::polls::dc_vote_request(channel, message, answers);
        self.call(wreq::Method::PUT, &path, Some(body)).await?;
        self.inbox.update_content(room, message, |c| {
            crate::polls::dc_set_mine(c, answers, crate::inbox::ME);
            true
        });
        Ok(())
    }

    /// Who chose an answer (page after page of 100, up to [`crate::polls::MAX_VOTERS`]): kept in
    /// the poll, their names learned.
    pub async fn poll_voters(&self, room: &str, channel: &str, message: &str, answer: &str) -> R<Vec<String>> {
        let me = self.me().unwrap_or_default();
        let mut ids: Vec<String> = vec![];
        let mut after = String::new();
        loop {
            let v = self.call(wreq::Method::GET, &crate::polls::dc_voters_path(channel, message, answer, &after), None).await?;
            let users = v["users"].as_array().cloned().unwrap_or_default();
            for u in &users {
                ids.push(if u["id"].as_str() == Some(me.as_str()) { crate::inbox::ME.to_string() } else { self.profile(u) });
            }
            let last = users.last().and_then(|u| u["id"].as_str()).unwrap_or_default().to_string();
            if users.len() < 100 || last.is_empty() || last == after || ids.len() >= crate::polls::MAX_VOTERS {
                break;
            }
            after = last;
        }
        ids.truncate(crate::polls::MAX_VOTERS);
        let kept = ids.clone();
        self.inbox.update_content(room, message, |c| {
            if c[crate::polls::DC]["voters"][answer] == json!(kept) {
                return false;
            }
            c[crate::polls::DC]["voters"][answer] = json!(kept);
            true
        });
        Ok(ids)
    }

    /// Ends a poll the user made, now.
    pub async fn end_poll(&self, room: &str, channel: &str, message: &str) -> R<()> {
        let v = self.call(wreq::Method::POST, &crate::polls::dc_expire_path(channel, message), None).await?;
        let p = if v["poll"].is_object() { v["poll"].clone() } else { Value::Null };
        self.inbox.update_content(room, message, |c| {
            if p.is_object() && crate::polls::dc_update(c, &p) {
                return true;
            }
            c[crate::polls::DC]["finalized"] = json!(true);
            true
        });
        Ok(())
    }

    /// A poll's message read again (its latest results), when it is shown.
    pub async fn refresh_poll(&self, room: &str, channel: &str, message: &str) -> R<()> {
        let v = self.call(wreq::Method::GET, &format!("/channels/{channel}/messages?around={message}&limit=1"), None).await?;
        let m = v.as_array().and_then(|a| a.iter().find(|m| m["id"].as_str() == Some(message))).cloned().unwrap_or(Value::Null);
        if m["poll"].is_object() {
            let p = m["poll"].clone();
            self.inbox.update_content(room, message, |c| crate::polls::dc_update(c, &p));
        }
        Ok(())
    }

    pub async fn edit(&self, channel: &str, id: &str, text: &str) -> R<()> {
        let id = parts::message_id(id);
        self.call(wreq::Method::PATCH, &format!("/channels/{channel}/messages/{id}"), Some(json!({ "content": crate::richtext::markers_to_discord(text) }))).await.map(|_| ())
    }

    /// Deletes the whole message, whichever of its parts was chosen (as Discord does).
    pub async fn delete(&self, channel: &str, id: &str) -> R<()> {
        let id = parts::message_id(id);
        self.call(wreq::Method::DELETE, &format!("/channels/{channel}/messages/{id}"), None).await.map(|_| ())
    }

    /// Adds or removes a single emoji reaction on Discord (Discord allows several emojis per user).
    pub async fn react(&self, channel: &str, id: &str, emoji: &str, remove: bool) -> R<()> {
        if emoji.is_empty() {
            return Ok(());
        }
        // A reaction to a later file of a message is the message's.
        let id = parts::message_id(id);
        let enc_part = |s: &str| percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string();
        let enc = |e: &str| match e.split_once(':') {
            // Custom Discord emoji "name:id": keep ':' unencoded as Discord's API expects.
            Some((name, eid)) if !eid.is_empty() && eid.bytes().all(|b| b.is_ascii_digit()) => format!("{}:{eid}", enc_part(name)),
            _ => enc_part(e),
        };
        let path_for = |e: &str| {
            if remove {
                format!("/channels/{channel}/messages/{id}/reactions/{}/@me", enc(e))
            } else {
                format!("/channels/{channel}/messages/{id}/reactions/{}/@me?location=Message&type=0", enc(e))
            }
        };
        let method = if remove { wreq::Method::DELETE } else { wreq::Method::PUT };
        let res = self.call(method.clone(), &path_for(emoji), None).await;
        if res.is_err() && emoji.contains('\u{fe0f}') {
            // Discord rejects VS16 (\u{FE0F}) on some standard emojis (e.g. ❤️ vs ❤); retry stripped.
            let stripped = emoji.replace('\u{fe0f}', "");
            return self.call(method, &path_for(&stripped), None).await.map(|_| ());
        }
        res.map(|_| ())
    }

    pub async fn mark_read(&self, channel: &str, last: &str) {
        let last = parts::message_id(last);
        // A message request stays pending: Discord's own app neither acks nor types in one
        // before "Accept", and doing it can accept the request without the user asking.
        if self.pending_request(channel) {
            return;
        }
        {
            // A server channel never opened has no read state yet: it gets one, or it would
            // still show as unread (counted from the join).
            let mut g = self.guilds.lock().unwrap_or_else(|e| e.into_inner());
            if g.chans.contains_key(channel) || g.read.contains_key(channel) {
                let r = g.read.entry(channel.to_string()).or_default();
                *r = (*r).max(last.parse().unwrap_or(0));
            }
        }
        // The channel's unread mark is worked out from the read state: shown again without it.
        if let Some(room) = self.room_of_channel(channel) {
            self.inbox.emit("room", &room, "", NET, None);
        }
        if last.is_empty() || !last.bytes().all(|b| b.is_ascii_digit()) {
            return;
        }
        // Sent a moment later, together with the others marked meanwhile.
        let start = {
            let mut a = self.acks.lock().unwrap_or_else(|e| e.into_inner());
            let e = a.0.entry(channel.to_string()).or_default();
            if e.parse::<u64>().unwrap_or(0) < last.parse::<u64>().unwrap_or(0) {
                *e = last.to_string();
            }
            !std::mem::replace(&mut a.1, true)
        };
        if start {
            let dc = self.clone();
            tokio::spawn(async move { dc.flush_acks().await });
        }
    }

    /// Sends the read marks waiting: one alone as the web client does, several at once in
    /// bulk (one by one, spaced, if Discord refuses the bulk form). A mark that couldn't be sent
    /// (connection lost) stays waiting, tried again later, and with the next mark if it still
    /// fails: never dropped.
    async fn flush_acks(&self) {
        let mut failures = 0u32;
        loop {
            let wait = if failures == 0 { 400 } else { (400u64 << failures.min(8)).min(60_000) };
            tokio::time::sleep(Duration::from_millis(wait)).await;
            let batch: Vec<(String, String)> = {
                let mut a = self.acks.lock().unwrap_or_else(|e| e.into_inner());
                if a.0.is_empty() || failures >= 8 {
                    // Given up for now: what is left goes with the next mark.
                    a.1 = false;
                    return;
                }
                a.0.drain().collect()
            };
            let one = |c: &str, m: &str| {
                let path = format!("/channels/{c}/messages/{m}/ack");
                async move { self.call(wreq::Method::POST, &path, Some(json!({ "token": null }))).await }
            };
            let mut unsent: Vec<(String, String)> = Vec::new();
            if let [(c, m)] = batch.as_slice() {
                if one(c.as_str(), m.as_str()).await.is_err() {
                    unsent.push((c.clone(), m.clone()));
                }
            } else {
                for chunk in batch.chunks(100) {
                    let states: Vec<Value> = chunk.iter().map(|(c, m)| json!({ "channel_id": c, "message_id": m, "read_state_type": 0 })).collect();
                    if self.call(wreq::Method::POST, "/read-states/ack-bulk", Some(json!({ "read_states": states }))).await.is_err() {
                        for (c, m) in chunk {
                            if one(c.as_str(), m.as_str()).await.is_err() {
                                unsent.push((c.clone(), m.clone()));
                            }
                            tokio::time::sleep(Duration::from_millis(300)).await;
                        }
                    }
                }
            }
            failures = if unsent.is_empty() { 0 } else { failures + 1 };
            let mut a = self.acks.lock().unwrap_or_else(|e| e.into_inner());
            requeue_acks(&mut a.0, unsent);
        }
    }

    /// Leaves a group conversation (DELETE /channels/{id}, as the app's "Leave group"; the
    /// others see it). Only for group DMs: a server is left from the server's own menu.
    pub async fn leave_group(&self, channel: &str) -> R<()> {
        self.call(wreq::Method::DELETE, &format!("/channels/{channel}?silent=false"), None).await.map(|_| ())
    }

    /// "Typing…" in a channel, at most once every 8 s, sent once and never retried: a typing
    /// signal that comes late is worse than none, and retries on a rate limit made bursts.
    /// Rate limited, the channel waits as long as Discord says before the next one.
    pub async fn typing(&self, channel: &str) {
        if self.pending_request(channel) {
            return;
        }
        if !typing_due(&mut self.typing_at.lock().unwrap_or_else(|e| e.into_inner()), channel, now_ms()) {
            return;
        }
        let Ok(resp) = self.request(wreq::Method::POST, &format!("/channels/{channel}/typing"), true).send().await else { return };
        if resp.status().as_u16() == 429 {
            let wait = resp.json::<Value>().await.ok().and_then(|v| v["retry_after"].as_f64()).unwrap_or(10.0);
            let until = now_ms() + ((wait * 1000.0) as i64).max(TYPING_EVERY_MS);
            self.typing_at.lock().unwrap_or_else(|e| e.into_inner()).insert(channel.to_string(), until);
            log::info!("discord: typing rate limited, quiet for {wait:.1} s");
        }
    }

    /// A received file. Discord's links expire after a while: an expired one is renewed.
    pub async fn download(&self, source: &Value) -> R<Vec<u8>> {
        let url = source["url"].as_str().unwrap_or_default().to_string();
        if !is_cdn(&url) {
            return Err(err("media not allowed"));
        }
        // As discord.com's <img>, <video> or <audio> loads it (Chrome's Accept, fetch metadata, order).
        let get = |u: String| async move {
            let kind = crate::chrome_net::Media::of(&u);
            crate::chrome_net::subresource(self.http.get(&u).headers(self.browser().headers()), &u, PAGE, kind).timeout(Duration::from_secs(300)).send().await
        };
        let resp = get(url.clone()).await.map_err(err)?;
        if resp.status().is_success() {
            return crate::chrome_net::body_capped(resp, crate::chrome_net::MAX_MEDIA).await.map_err(err);
        }
        if !url.contains("/attachments/") {
            // A picture (avatar, icon) is never renewed: it changed or was removed.
            return Err(err(format!("download failed: HTTP {}", resp.status())));
        }
        let fresh = self.call(wreq::Method::POST, "/attachments/refresh-urls", Some(json!({ "attachment_urls": [url] }))).await?;
        let new = fresh.pointer("/refreshed_urls/0/refreshed").and_then(Value::as_str).ok_or_else(|| err("this file has expired"))?;
        let resp = get(new.to_string()).await.map_err(err)?;
        if !resp.status().is_success() {
            return Err(err(format!("download failed: HTTP {}", resp.status())));
        }
        crate::chrome_net::body_capped(resp, crate::chrome_net::MAX_MEDIA).await.map_err(err)
    }

    // ---- People ----

    /// Friends, for a new chat (Discord only lets you message people you share something with).
    pub async fn friends(&self) -> R<Vec<Value>> {
        let v = self.call(wreq::Method::GET, "/users/@me/relationships", None).await?;
        Ok(v.as_array().cloned().unwrap_or_default().into_iter().filter(|r| r["type"] == 1).map(|r| r["user"].clone()).collect())
    }

    /// A new group chat with friends (Discord: up to 9 others), named if a name is given.
    pub async fn create_group(&self, name: &str, ids: &[String]) -> R<String> {
        if ids.is_empty() {
            return Err(err("choose at least one person"));
        }
        let mut c = self.call(wreq::Method::POST, "/users/@me/channels", Some(json!({ "recipients": ids }))).await?;
        let id = c["id"].as_str().unwrap_or_default().to_string();
        if !name.trim().is_empty() && !id.is_empty()
            && let Ok(named) = self.call(wreq::Method::PATCH, &format!("/channels/{id}"), Some(json!({ "name": name.trim() }))).await {
                c = named;
            }
        self.channel_room(&c, &[]).ok_or_else(|| err("couldn't open the chat"))
    }

    /// Opens (or finds) the direct chat with a user ID or a friend's username.
    pub async fn open_dm(&self, who: &str) -> R<String> {
        let who = who.trim().trim_start_matches('@');
        let id = if who.chars().all(|c| c.is_ascii_digit()) {
            who.to_string()
        } else {
            let friends = self.friends().await?;
            friends
                .iter()
                .find(|u| u["username"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(who)))
                .and_then(|u| u["id"].as_str().map(String::from))
                .ok_or_else(|| err("only friends can be messaged by username on Discord"))?
        };
        let c = self.call(wreq::Method::POST, "/users/@me/channels", Some(json!({ "recipients": [id] }))).await?;
        self.channel_room(&c, &[]).ok_or_else(|| err("couldn't open the chat"))
    }

    /// Accepts a pending Discord message request (`consent_status = 2`), moving it into normal DMs.
    pub async fn accept_request(&self, channel: &str) -> R<()> {
        self.call(wreq::Method::PUT, &format!("/channels/{channel}/recipients/@me"), Some(json!({ "consent_status": 2 }))).await?;
        Ok(())
    }

    /// Declines a pending Discord message request (as its "Ignore"), else closes the chat.
    pub async fn decline_request(&self, channel: &str) -> R<()> {
        if self.call(wreq::Method::DELETE, &format!("/channels/{channel}/recipients/@me"), None).await.is_err() {
            self.call(wreq::Method::DELETE, &format!("/channels/{channel}"), None).await?;
        }
        Ok(())
    }
}

/// A person's picture: their own, else the default one Discord shows (picked from the old
/// discriminator, or from the ID for accounts on the new usernames).
pub(crate) fn avatar_of(u: &Value) -> String {
    let id = u["id"].as_str().unwrap_or_default();
    if let Some(a) = u["avatar"].as_str().filter(|a| !a.is_empty()) {
        return format!("https://cdn.discordapp.com/avatars/{id}/{a}.png?size=256");
    }
    let n = match u["discriminator"].as_str().and_then(|d| d.parse::<u64>().ok()).filter(|d| *d != 0) {
        Some(d) => d % 5,
        None => (id.parse::<u64>().unwrap_or(0) >> 22) % 6,
    };
    format!("https://cdn.discordapp.com/embed/avatars/{n}.png")
}

/// Whether a link is one of Discord's own files (pictures, attachments).
pub(crate) fn is_cdn(url: &str) -> bool {
    let host = crate::cdn::https_host(url).unwrap_or_default();
    // images-ext-N: Discord's proxy for the pictures of embeds.
    host == "cdn.discordapp.com" || host == "media.discordapp.net" || (host.starts_with("images-ext-") && host.ends_with(".discordapp.net"))
}

/// A WebSocket to Discord, with the headers a browser sends. The handshake is written here:
/// Discord refuses it unless "Origin" is spelt with its capital, and the library writes header
/// names in lower case.
/// Within 30 s in all (TCP, TLS, upgrade): a server that says nothing must not hold the loop.
async fn ws_connect(url: &str, ua: &str) -> R<crate::chrome_net::Ws> {
    tokio::time::timeout(Duration::from_secs(30), ws_open(url, ua)).await.map_err(|_| err("Discord's gateway did not answer in time"))?
}

async fn ws_open(url: &str, ua: &str) -> R<crate::chrome_net::Ws> {
    let b = crate::chrome_net::browser_for(ua);
    crate::chrome_net::websocket(b, url, "https://discord.com", None).await.map_err(|e| err(format!("the gateway refused the connection ({e})")))
}

/// A reaction's key as the app keeps it: the emoji itself, or Discord's custom emoji name.
fn emoji_key(e: &Value) -> String {
    match e["id"].as_str() {
        Some(id) => format!("{}:{id}", e["name"].as_str().unwrap_or("emoji")),
        None => e["name"].as_str().unwrap_or_default().to_string(),
    }
}

/// Read marks that couldn't be sent, waiting again, unless a later mark of the same channel
/// came meanwhile (it covers them).
fn requeue_acks(waiting: &mut std::collections::HashMap<String, String>, unsent: Vec<(String, String)>) {
    for (c, m) in unsent {
        let e = waiting.entry(c).or_default();
        if e.parse::<u64>().unwrap_or(0) < m.parse::<u64>().unwrap_or(0) {
            *e = m;
        }
    }
}

/// <@123> mentions turned into @names.
#[cfg(test)]
fn mentions_plain(text: &str, m: &Value) -> String {
    dc_guild::render(text, m, |_, _| None).0
}

/// ISO 8601 ("2026-11-21T09:30:12.345000+00:00") to milliseconds.
pub(crate) fn parse_time(s: &str) -> Option<i64> {
    let (date, rest) = s.split_once('T')?;
    let mut d = date.split('-').map(|x| x.parse::<i64>().ok());
    let (y, mo, day) = (d.next()??, d.next()??, d.next()??);
    let time: String = rest.chars().take_while(|c| *c != '+' && *c != 'Z' && *c != '-').collect();
    let mut t = time.split(':');
    let (h, mi) = (t.next()?.parse::<i64>().ok()?, t.next()?.parse::<i64>().ok()?);
    let sec: f64 = t.next()?.parse().ok()?;
    // Days from civil (Howard Hinnant's algorithm).
    let (y2, m2) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(((days * 86400 + h * 3600 + mi * 60) as f64 * 1000.0 + sec * 1000.0) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A read mark not sent (offline) waits again; a later one of the same channel covers it.
    #[test]
    fn unsent_read_marks_wait_again() {
        let mut w = std::collections::HashMap::new();
        w.insert("2".to_string(), "900".to_string());
        requeue_acks(&mut w, vec![("1".into(), "500".into()), ("2".into(), "800".into())]);
        assert_eq!(w.get("1").map(String::as_str), Some("500"));
        assert_eq!(w.get("2").map(String::as_str), Some("900"));
    }

    #[test]
    fn replies_keep_the_channel_and_message_even_with_previews_off() {
        let body = Dc::text_payload("12", "hi", Some("34"), 4);
        assert_eq!(body["message_reference"], json!({
            "type": 0, "channel_id": "12", "message_id": "34", "fail_if_not_exists": true
        }));
        assert_eq!(body["flags"], 4);
        assert!(Dc::text_payload("12", "hi", None, 0).get("message_reference").is_none());
    }

    #[test]
    fn build_number_from_the_page() {
        let page = r#"<script>window.GLOBAL_ENV = {"NODE_ENV":"production","BUILD_NUMBER":"684317","PROJECT_ENV":"production"}</script>"#;
        assert_eq!(parse_build_number(page), Some(684317));
        assert_eq!(parse_build_number(r#""BUILD_NUMBER":"""#), None);
        assert_eq!(parse_build_number("<html></html>"), None);
    }

    /// The super properties, the User-Agent and the client hints name the same browser, the
    /// one kept with the account.
    #[test]
    fn super_properties_name_the_accounts_browser() {
        let dir = std::env::temp_dir().join(format!("omni-dc-props-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Sink(Mutex::new(vec![])))).unwrap());
        inbox.set_setting("dc#3.browser", "windows/150");
        let dc = Dc::new(inbox.clone(), 3);
        let b = dc.browser();
        assert_eq!(b, crate::client_id::Browser::current(crate::client_id::Platform::Windows));
        let p = dc.base_properties();
        let h = b.headers();
        assert_eq!(p["browser_user_agent"].as_str(), h.get("user-agent").and_then(|v| v.to_str().ok()));
        assert_eq!(p["browser_version"].as_str(), Some(crate::client_id::CHROME_VERSION));
        assert_eq!((p["os"].as_str(), p["os_version"].as_str()), (Some("Windows"), Some("10")));
        assert!(h.get("sec-ch-ua").unwrap().to_str().unwrap().contains(&format!("v=\"{}\"", b.major)));
        assert_eq!(h.get("sec-ch-ua-platform").unwrap(), "\"Windows\"");
        assert_eq!(p["client_build_number"].as_i64(), Some(BUILD_NUMBER));
        // Read again after a restart: the same.
        assert_eq!(Dc::new(inbox, 3).browser(), b);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn typing_goes_out_once_every_eight_seconds_per_channel() {
        let mut at = std::collections::HashMap::new();
        assert!(typing_due(&mut at, "1", 1_000));
        // A burst of keys (or of calls) in the next seconds sends nothing more.
        for t in [1_001, 2_000, 5_000, 8_999] {
            assert!(!typing_due(&mut at, "1", t));
        }
        // Another channel is apart.
        assert!(typing_due(&mut at, "2", 2_000));
        assert!(typing_due(&mut at, "1", 9_000));
        // After a rate limit the channel stays quiet as long as Discord says.
        at.insert("1".into(), 60_000);
        assert!(!typing_due(&mut at, "1", 30_000));
        assert!(typing_due(&mut at, "1", 60_000));
    }

    #[test]
    fn pictures_fall_back_to_discords_default() {
        let own = json!({ "id": "80351110224678912", "avatar": "abc" });
        assert_eq!(super::avatar_of(&own), "https://cdn.discordapp.com/avatars/80351110224678912/abc.png?size=256");
        let old_name = json!({ "id": "80351110224678912", "avatar": null, "discriminator": "1337" });
        assert_eq!(super::avatar_of(&old_name), "https://cdn.discordapp.com/embed/avatars/2.png");
        let new_name = json!({ "id": "80351110224678912", "avatar": null, "discriminator": "0" });
        assert_eq!(super::avatar_of(&new_name), format!("https://cdn.discordapp.com/embed/avatars/{}.png", (80351110224678912u64 >> 22) % 6));
        assert!(super::is_cdn("https://cdn.discordapp.com/embed/avatars/1.png"));
        assert!(!super::is_cdn("https://cdn.discordapp.com.evil.net/x.png"));
    }

    #[test]
    fn times_and_mentions() {
        assert_eq!(parse_time("1970-01-01T00:00:01.500000+00:00"), Some(1500));
        assert_eq!(parse_time("2026-11-21T09:30:00+00:00"), Some(1_795_253_400_000));
        let m = json!({ "mentions": [{ "id": "42", "username": "kim", "global_name": "Kim" }] });
        assert_eq!(mentions_plain("hi <@42>!", &m), "hi @Kim!");
        assert_eq!(emoji_key(&json!({ "id": null, "name": "👍" })), "👍");
    }

    struct Sink(Mutex<Vec<String>>);
    impl crate::inbox::ChangeListener for Sink {
        fn on_change(&self, change_json: String) {
            self.0.lock().unwrap().push(change_json);
        }
    }

    /// A server channel's chat: named after the channel and the server; an ordinary message
    /// shows in it without moving it up; one for the user moves it up, counts and notifies.
    #[test]
    fn server_chats_move_up_only_for_the_user() {
        let dir = std::env::temp_dir().join(format!("omni-dc-guild-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let inbox = Arc::new(Inbox::open(&dir, sink.clone()).unwrap());
        inbox.set_setting("dc.me", "900");
        let dc = Dc::new(inbox.clone(), 0);
        dc.guilds.lock().unwrap().add_guild(
            &json!({ "id": "1", "properties": { "name": "Café", "icon": "ic" }, "roles": [], "channels": [{ "id": "10", "type": 0, "name": "général" }] }),
            None,
        );
        assert!(dc.server_room("99").is_none(), "unknown channel");
        let room = dc.server_room("10").unwrap();
        let (name, avatar, muted, dm, server, parent): (String, String, i64, bool, String, String) = inbox
            .db()
            .query_row("SELECT name, avatar, muted_until, is_dm, server, parent FROM room WHERE room_id=?", [&room], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .unwrap();
        assert_eq!(
            (name.as_str(), avatar.as_str(), muted, dm, server.as_str(), parent.as_str()),
            ("#général · Café", "https://cdn.discordapp.com/icons/1/ic.png?size=256", 0, false, "Café", "1")
        );
        let state = || -> (i64, i64, i64, bool) {
            inbox
                .db()
                .query_row("SELECT last_ts, unread, mentions, last_event<>'' FROM room WHERE room_id=?", [&room], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
        };
        let author = json!({ "id": "5", "username": "kim", "global_name": "Kim" });
        let msg = |id: &str, text: &str, mentions: Value| json!({ "id": id, "channel_id": "10", "guild_id": "1", "type": 0, "content": text,
            "author": author, "member": { "nick": "Kimi" }, "mentions": mentions, "timestamp": "2026-11-22T10:00:00+00:00", "attachments": [], "embeds": [] });
        sink.0.lock().unwrap().clear();
        dc.store_server(&room, &msg("100", "salut tout le monde", json!([])), true);
        assert!(!sink.0.lock().unwrap().iter().any(|c| c.contains("\"notify\"")), "an ordinary message doesn't notify");
        assert_eq!(state(), (0, 0, 0, true), "shown as the last message, not moved up nor counted");
        dc.store_server(&room, &msg("101", "<@900> tu viens ?", json!([{ "id": "900", "username": "moi" }])), true);
        assert!(sink.0.lock().unwrap().iter().any(|c| c.contains("\"notify\"")), "a mention notifies");
        assert_eq!(state(), (1_795_341_600_000, 1, 1, true));
        // Even in a chat muted here.
        inbox.db().execute("UPDATE room SET muted_until=-1 WHERE room_id=?", [&room]).unwrap();
        sink.0.lock().unwrap().clear();
        dc.store_server(&room, &msg("102", "@everyone réunion", json!([])).as_object().cloned().map(|mut o| { o.insert("mention_everyone".into(), json!(true)); Value::Object(o) }).unwrap(), true);
        assert!(sink.0.lock().unwrap().iter().any(|c| c.contains("\"notify\"")), "@everyone notifies");
        assert_eq!(state().2, 2);
        // Read: its mentions go with the unread count.
        inbox.read_here(&room);
        assert_eq!(state().2, 0);
        let body: String = inbox
            .db()
            .query_row("SELECT json_extract(content, '$.body') FROM event e JOIN rs_message m ON m.event_id=e.event_id WHERE m.remote_id='101'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(body, "@moi tu viens ?");
        let extra: String = inbox
            .db()
            .query_row("SELECT json_extract(content, '$.\"com.omnichat.discord\"') FROM event e JOIN rs_message m ON m.event_id=e.event_id WHERE m.remote_id='101'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&extra).unwrap(), json!({ "pills": [{ "t": "@moi", "k": "user" }], "for_me": true }));
        let meta = dc.channel_meta("10").unwrap();
        assert_eq!((meta["channel"].as_str(), meta["category"].as_str(), meta["has_new"].as_bool()), (Some("général"), Some(""), Some(false)));
        let nick: String = inbox.db().query_row("SELECT displayname FROM member WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(nick, "Kimi");
        assert_eq!(dc.newest_here(&room), 102);
        // Reactions: counts per emoji, the user's own kept as theirs; fetched again, they follow.
        let rows = || -> Vec<(String, i64, i64)> {
            let db = inbox.db();
            let mut st = db
                .prepare("SELECT key, COUNT(*), SUM(sender=?) FROM reaction r JOIN rs_message m ON m.event_id=r.target WHERE m.remote_id='100' GROUP BY key ORDER BY key")
                .unwrap();
            st.query_map([crate::inbox::ME], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect()
        };
        let mut with = msg("100", "salut tout le monde", json!([]));
        with["reactions"] = json!([{ "emoji": { "id": null, "name": "👍" }, "count": 3, "me": true }, { "emoji": { "id": null, "name": "🔥" }, "count": 1, "me": false }]);
        dc.store(&room, &with, false);
        assert_eq!(rows(), vec![("👍".to_string(), 3, 1), ("🔥".to_string(), 1, 0)]);
        dc.store(&room, &with, false);
        assert_eq!(rows(), vec![("👍".to_string(), 3, 1), ("🔥".to_string(), 1, 0)], "the same again: unchanged");
        with["reactions"] = json!([{ "emoji": { "id": null, "name": "👍" }, "count": 2, "me": false }]);
        dc.store(&room, &with, false);
        assert_eq!(rows(), vec![("👍".to_string(), 2, 0)]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A forwarded message (empty itself, the forwarded one in `message_snapshots`) and a poll
    /// (empty text, the question in `poll`) are shown, not dropped.
    #[test]
    fn forwarded_messages_and_polls_are_shown() {
        let dir = std::env::temp_dir().join(format!("omni-dc-fwd-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let inbox = Arc::new(Inbox::open(&dir, sink.clone()).unwrap());
        inbox.set_setting("dc.me", "100000000000000001");
        let dc = Dc::new(inbox.clone(), 0);
        let (room, _) = inbox.room_for(NET, "100000000000000001", "200000000000000001", true, "Pseudo");
        let author = json!({ "id": "100000000000000002", "username": "pseudo", "global_name": "Pseudo", "avatar": null });
        let fwd = json!({ "id": "300000000000000010", "type": 0, "content": "", "author": author, "attachments": [], "embeds": [],
            "message_reference": { "type": 1, "channel_id": "200000000000000009", "message_id": "300000000000000009" },
            "message_snapshots": [{ "message": { "type": 0, "content": "regarde ça", "attachments": [], "embeds": [], "timestamp": "2026-11-20T10:00:00.000000+00:00" } }] });
        let c = dc.content(&room, &fwd).expect("forwarded message shown");
        assert_eq!(c["body"], "regarde ça");
        assert_eq!(c["com.omnichat.forwarded"], true);
        let poll = json!({ "id": "300000000000000011", "type": 0, "content": "", "author": author, "attachments": [], "embeds": [],
            "poll": { "question": { "text": "Ce soir ?" }, "answers": [
                { "answer_id": 1, "poll_media": { "text": "Oui", "emoji": { "name": "👍" } } },
                { "answer_id": 2, "poll_media": { "text": "Non" } } ] } });
        let c = dc.content(&room, &poll).expect("poll shown");
        assert_eq!(c["body"], "📊 Ce soir ?\n• 👍 Oui\n• Non");
        // A real poll for the app, not words only.
        assert_eq!(c[crate::polls::START]["answers"][1]["id"], "2");
        assert!(c.get(crate::polls::DC).is_some());
        // Stored, then a vote and a newer copy of the message: the poll changes in place.
        let mut m = poll.clone();
        m["channel_id"] = json!("2000");
        m["timestamp"] = json!("2026-11-20T10:00:00.000000+00:00");
        dc.store(&room, &m, false).expect("stored");
        let ev = dc.inbox.event_of(&room, "300000000000000011").unwrap();
        dc.inbox.update_content(&room, "300000000000000011", |c| crate::polls::dc_vote(c, "1", "@discord_9:omni.local", false, true));
        let mut next = m["poll"].clone();
        next["results"] = json!({ "is_finalized": true, "answer_counts": [{ "id": 1, "count": 1, "me_voted": false }, { "id": 2, "count": 4, "me_voted": true }] });
        dc.inbox.update_content(&room, "300000000000000011", |c| crate::polls::dc_update(c, &next));
        let c: Value = serde_json::from_str(&dc.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&ev], |r| r.get::<_, String>(0)).unwrap()).unwrap();
        let v = crate::polls::view(&c, &[], crate::inbox::ME).unwrap();
        assert_eq!(v["answers"][1]["count"], 4);
        assert_eq!(v["answers"][1]["mine"], true);
        assert_eq!(v["closed"], true);
    }

    /// A page of `GET /channels/{id}/messages?before=…` (newest first), as Discord sends it.
    #[test]
    fn older_page_is_stored_quietly_with_its_cursor() {
        let dir = std::env::temp_dir().join(format!("omni-dc-older-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let sink = Arc::new(Sink(Mutex::new(vec![])));
        let inbox = Arc::new(Inbox::open(&dir, sink.clone()).unwrap());
        inbox.set_setting("dc.me", "100000000000000001");
        let dc = Dc::new(inbox.clone(), 0);
        let (room, _) = inbox.room_for(NET, "100000000000000001", "200000000000000001", true, "Pseudo");
        let author = json!({ "id": "100000000000000002", "username": "pseudo", "global_name": "Pseudo", "avatar": null });
        let me = json!({ "id": "100000000000000001", "username": "moi", "global_name": null, "avatar": null });
        let page = json!([
            { "id": "300000000000000003", "type": 19, "content": "réponse", "author": me, "timestamp": "2026-11-20T10:02:00.000000+00:00",
              "message_reference": { "channel_id": "200000000000000001", "message_id": "300000000000000002" }, "attachments": [], "embeds": [] },
            { "id": "300000000000000002", "type": 0, "content": "salut", "author": author, "timestamp": "2026-11-20T10:01:00.000000+00:00", "attachments": [], "embeds": [] },
            { "id": "300000000000000001", "type": 7, "content": "", "author": author, "timestamp": "2026-11-20T10:00:00.000000+00:00", "attachments": [], "embeds": [] }
        ]);
        sink.0.lock().unwrap().clear();
        assert_eq!(dc.add_older(&room, page.as_array().unwrap()), 2);
        // The next page starts before the oldest one fetched, even one not shown.
        assert_eq!(inbox.setting(&format!("dc.older.{room}")).as_deref(), Some("300000000000000001"));
        assert!(!sink.0.lock().unwrap().iter().any(|c| c.contains("\"notify\"")), "no notification for old messages");
        let reply: String = inbox
            .db()
            .query_row("SELECT json_extract(content, '$.\"m.relates_to\".\"m.in_reply_to\".event_id') FROM event e JOIN rs_message m ON m.event_id=e.event_id WHERE m.remote_id='300000000000000003'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(Some(reply), inbox.event_of(&room, "300000000000000002"));
        let (oldest, mine, _) = crate::older::oldest_here(&inbox, &room).unwrap();
        assert_eq!((oldest.as_str(), mine), ("300000000000000002", false));
        // Same page again: nothing new. An empty page: the start of the chat.
        assert_eq!(dc.add_older(&room, page.as_array().unwrap()), 0);
        assert_eq!(dc.add_older(&room, &[]), 0);
        assert_eq!(inbox.setting(&format!("dc.older.{room}")).as_deref(), Some(""));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Why Discord refused a request, in words the user can act on for the common cases
/// (Discord's JSON error codes), else Discord's own message.
fn refusal(status: u16, v: &Value) -> String {
    let code = v["code"].as_i64().unwrap_or(0);
    let content_too_long = v.pointer("/errors/content/_errors").and_then(Value::as_array).is_some_and(|e| e.iter().any(|x| x["code"] == "BASE_TYPE_MAX_LENGTH"));
    let text = match code {
        40002 => "Discord asks you to verify your account. Open Discord to do it.",
        40005 => "This file is too big for Discord.",
        10014 => "Discord doesn't know this emoji.",
        50001 | 50013 => "You don't have permission to do that on Discord.",
        50007 => "Discord doesn't let you message this person.",
        50008 => "Messages can't be sent in this channel.",
        50035 if content_too_long => "This message is too long for Discord.",
        _ if status == 413 => "This file is too big for Discord.",
        _ if v.get("captcha_key").is_some() => "Discord asks for a captcha. Send this one from the Discord app.",
        _ => return format!("Discord: {}", v["message"].as_str().map(String::from).unwrap_or_else(|| format!("HTTP {status}"))),
    };
    text.to_string()
}

/// Discord's reason for refusing a login step: "Invalid Form Body" hides it in `errors`.
fn error_text(v: &Value, default: &str) -> String {
    fn first(v: &Value) -> Option<String> {
        if let Some(m) = v.pointer("/_errors/0/message").and_then(Value::as_str) {
            return Some(m.to_string());
        }
        v.as_object()?.values().find_map(first)
    }
    if v["code"].as_i64() == Some(60008) {
        return "Wrong code: check the time on your phone, then type the current code.".into();
    }
    v.get("errors").and_then(first).or_else(|| v["message"].as_str().map(String::from)).unwrap_or_else(|| default.into())
}

#[cfg(test)]
mod login_tests {
    use super::*;

    #[test]
    fn discord_errors_say_why() {
        let v = json!({"message": "Invalid Form Body", "code": 50035, "errors": {"ticket": {"_errors": [{"code": "MFA_INVALID_TICKET", "message": "Invalid two-factor auth ticket"}]}}});
        assert_eq!(error_text(&v, "x"), "Invalid two-factor auth ticket");
        let v = json!({"message": "Invalid two-factor code", "code": 60008});
        assert!(error_text(&v, "x").starts_with("Wrong code"));
        assert_eq!(error_text(&json!({}), "x"), "x");
    }

    #[test]
    fn refused_messages_say_why() {
        assert_eq!(refusal(403, &json!({ "message": "Cannot send messages to this user", "code": 50007 })), "Discord doesn't let you message this person.");
        assert_eq!(refusal(403, &json!({ "message": "Missing Permissions", "code": 50013 })), "You don't have permission to do that on Discord.");
        let long = json!({ "message": "Invalid Form Body", "code": 50035, "errors": { "content": { "_errors": [{ "code": "BASE_TYPE_MAX_LENGTH", "message": "Must be 2000 or fewer in length." }] } } });
        assert_eq!(refusal(400, &long), "This message is too long for Discord.");
        assert_eq!(refusal(413, &Value::Null), "This file is too big for Discord.");
        assert_eq!(refusal(400, &json!({ "captcha_key": ["captcha-required"] })), "Discord asks for a captcha. Send this one from the Discord app.");
        assert_eq!(refusal(400, &json!({ "message": "Unknown Message", "code": 10008 })), "Discord: Unknown Message");
        assert_eq!(refusal(502, &Value::Null), "Discord: HTTP 502");
    }
}

impl crate::accounts::Account for Dc {
    fn slot(&self) -> u32 {
        self.slot
    }
    fn login_id(&self) -> Option<String> {
        self.me()
    }
    fn is_paired(&self) -> bool {
        self.paired()
    }
}

