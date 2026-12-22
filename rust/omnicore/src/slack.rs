//! Slack, as app.slack.com reads and sends it, with the session of a login made on Slack's own
//! page (its `d` cookie and one token per workspace). Our own client:
//! - the web API (`slack.com/api`): the chats and their unread counts when it connects, then
//!   history as chats are opened;
//! - one WebSocket per workspace for what happens meanwhile;
//! - a workspace shows as a server with its channels; its direct messages are chats like any
//!   other.
//!
//! Chats are named "<workspace>-<channel>", people "<workspace>-<user>", messages by their
//! time there ("1700000000.000100"; their second file and on, "1700000000.000100/1").

pub mod api;
mod clip;
pub mod content;
pub mod emoji;
pub mod login;
pub mod text;

mod act;
pub use act::{Answer, Outgoing};
mod store;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio_websockets::Message as WsMessage;

use crate::engine::EngineError;
use crate::inbox::{Inbox, NetChatState, now_ms};
use api::{Hosts, R, SlackError};
use login::Workspace;

pub const NET: &str = "slack";
/// Direct messages caught up when a workspace connects, and channels with unread mentions.
const CATCH_UP_DMS: usize = 40;
const CATCH_UP_CHANNELS: usize = 15;
/// People whose presence is followed at once in a workspace: those of the chats opened last.
const WATCHED: usize = 30;
/// Slack answers a ping within moments: a socket silent for this long is dead.
const SOCKET_SILENCE: Duration = Duration::from_secs(75);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Channel,
    Private,
    /// A direct message with several people.
    Group,
    Dm,
}

impl Kind {
    fn direct(self) -> bool {
        matches!(self, Kind::Dm | Kind::Group)
    }
}

#[derive(Debug, Clone, Default)]
struct Chan {
    name: String,
    kind: Kind,
    topic: String,
    /// The other person of a direct message.
    user: String,
    archived: bool,
    /// Its last message, and the last one read, as Slack's times.
    latest: String,
    read: String,
    mentions: i64,
}

#[derive(Debug, Clone, Default)]
struct Person {
    name: String,
    avatar: String,
}

/// A workspace the account is in.
#[derive(Default)]
struct Team {
    ws: Workspace,
    icon: String,
    chans: HashMap<String, Chan>,
    people: HashMap<String, Person>,
    /// People Slack was asked about and doesn't know.
    unknown: HashSet<String>,
    /// User groups: handle, whether the user is in it.
    groups: HashMap<String, (String, bool)>,
    /// The workspace's own emoji: their picture, or "alias:<name>".
    emoji: HashMap<String, String>,
    muted: HashSet<String>,
    /// Those of the list where Slack kept them before; an account made since has none.
    muted_before: HashSet<String>,
    /// Channels whose every message notifies, and those with none.
    all: HashSet<String>,
    none: HashSet<String>,
    /// Every channel notifies for each message unless told otherwise.
    all_by_default: bool,
    /// Threads the user follows: "<channel>/<ts>".
    threads: HashSet<String>,
    /// Followed threads with replies not read yet: their last reply.
    unread_threads: HashMap<String, String>,
    /// Chats with messages missing here: the newest one held before the gap ("" for none).
    gaps: HashMap<String, String>,
    /// Channels whose people were listed since the start.
    listed: HashSet<String>,
    /// People whose presence is followed, the last chat opened at the end.
    watched: Vec<String>,
    /// The public channels, for the list of those to join, and when it was read.
    directory: Option<(Instant, Vec<Value>)>,
    /// To the socket, while it is open.
    out: Option<mpsc::UnboundedSender<String>>,
    running: bool,
}

#[derive(Default)]
struct Inner {
    cookie: String,
    teams: HashMap<String, Team>,
    /// Their order (that of the login).
    order: Vec<String>,
    error: String,
    /// Files being sent, by Slack's ID.
    uploads: HashMap<String, Upload>,
    /// A login by e-mail under way.
    email: login::Email,
    /// Bumped by each connection: what an earlier one left running stops.
    run: u64,
}

/// A file being sent.
#[derive(Default)]
struct Upload {
    /// Slack has made the file: it can be shared.
    made: bool,
    /// The time Slack gave its message.
    ts: Option<String>,
}

/// What a login's page (or the login by e-mail) gave.
#[derive(Clone, Default)]
pub struct Login {
    pub cookie: String,
    /// The web client's own settings (`localConfig_v2`), when seen.
    pub config: String,
    /// The page's address at the end.
    pub page: String,
    /// A token a request carried, when seen.
    pub token: String,
}

/// One Slack account (a session, with every workspace it is signed in to).
#[derive(Clone)]
pub struct Sl {
    inbox: Arc<Inbox>,
    slot: u32,
    inner: Arc<Mutex<Inner>>,
    http: wreq::Client,
    hosts: Arc<Hosts>,
    /// Bumped when the phone changes networks: sockets reconnect now.
    net: Arc<watch::Sender<u64>>,
    /// Bumped when the account stops.
    stop: Arc<watch::Sender<u64>>,
}

/// How a workspace's connection ended.
enum End {
    Stopped,
    LoggedOut(String),
    Closed,
    Failed(SlackError),
}

/// What asking for a workspace's new token gave.
enum Renewal {
    Done,
    Refused,
    /// Slack can't say now.
    Unreachable(SlackError),
}

/// The wait after this many failures in a row.
fn backoff(failures: u32) -> Duration {
    crate::client_id::jitter(Duration::from_secs(2u64.saturating_pow(failures.min(8)).min(300)), 0.3)
}

pub fn portal(team: &str, channel: &str) -> String {
    format!("{team}-{channel}")
}

/// The workspace and channel (or person) of a "<workspace>-<ID>".
pub fn split(id: &str) -> Option<(&str, &str)> {
    id.split_once('-').filter(|(t, c)| {
        let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.');
        plain(t) && plain(c) && (t.starts_with('T') || t.starts_with('E'))
    })
}

/// A message's own time, without its file number.
pub(crate) fn base_ts(remote: &str) -> &str {
    remote.split('/').next().unwrap_or(remote)
}

fn kind_of(c: &Value) -> Kind {
    let on = |k: &str| c[k].as_bool() == Some(true);
    if on("is_im") {
        Kind::Dm
    } else if on("is_mpim") {
        Kind::Group
    } else if on("is_private") || on("is_group") {
        Kind::Private
    } else {
        Kind::Channel
    }
}

/// A person's name as Slack shows it.
fn name_of(u: &Value) -> String {
    let p = &u["profile"];
    [&p["display_name"], &p["real_name"], &u["real_name"], &u["name"]].into_iter().filter_map(Value::as_str).map(str::trim).find(|n| !n.is_empty()).unwrap_or_default().to_string()
}

fn avatar_of(p: &Value) -> String {
    ["image_192", "image_512", "image_72"].iter().filter_map(|k| p[*k].as_str()).find(|u| api::is_cdn(u)).unwrap_or_default().to_string()
}

impl Sl {
    pub fn new(inbox: Arc<Inbox>, slot: u32) -> Self {
        Self::with_hosts(inbox, slot, Hosts::default())
    }

    pub(crate) fn with_hosts(inbox: Arc<Inbox>, slot: u32, hosts: Hosts) -> Self {
        let browser = crate::client_id::peek_browser(&inbox, &crate::accounts::slot_key(NET, slot, "browser"), crate::client_id::network_platform(NET));
        let sl = Self {
            inbox,
            slot,
            inner: Arc::default(),
            http: api::client(browser),
            hosts: Arc::new(hosts),
            net: Arc::new(watch::channel(0).0),
            stop: Arc::new(watch::channel(0).0),
        };
        sl.load();
        sl
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A workspace's state, while the lock is held.
    fn team<T>(&self, id: &str, f: impl FnOnce(&mut Team) -> T) -> Option<T> {
        self.lock().teams.get_mut(id).map(f)
    }

    /// A setting of this account: "slack.cookies" for the first one, "slack#2.cookies" for slot 2.
    pub(crate) fn key(&self, name: &str) -> String {
        crate::accounts::slot_key(NET, self.slot, name)
    }

    pub(crate) fn slot(&self) -> u32 {
        self.slot
    }

    /// The browser app.slack.com is used in, kept with the account.
    pub fn browser(&self) -> crate::client_id::Browser {
        crate::client_id::account_browser(&self.inbox, &self.key("browser"), crate::client_id::network_platform(NET))
    }

    pub fn paired(&self) -> bool {
        self.inbox.setting(&self.key("cookies")).is_some_and(|c| !c.is_empty())
    }

    /// The account's ID here: "<workspace>-<user>" of its first login, kept since.
    pub fn me(&self) -> Option<String> {
        self.inbox.setting(&self.key("me")).filter(|s| !s.is_empty())
    }

    pub fn my_name(&self) -> String {
        self.inbox.setting(&self.key("name")).filter(|s| !s.is_empty()).unwrap_or_else(|| "Slack".into())
    }

    /// The people the user is, in each workspace ("<workspace>-<user>").
    pub fn selves(&self) -> Vec<String> {
        let i = self.lock();
        i.order.iter().filter_map(|t| i.teams.get(t)).map(|t| portal(&t.ws.id, &t.ws.user)).collect()
    }

    pub fn bridge_state(&self) -> &'static str {
        let i = self.lock();
        if i.teams.values().any(|t| t.out.is_some()) {
            "CONNECTED"
        } else if !i.error.is_empty() {
            drop(i);
            if self.paired() { "TRANSIENT_DISCONNECT" } else { "BAD_CREDENTIALS" }
        } else {
            drop(i);
            if self.paired() { "CONNECTING" } else { "LOGGED_OUT" }
        }
    }

    pub fn network_changed(&self) {
        self.net.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn changed(&self) {
        self.inbox.emit("bridge_state", "", "", NET, None);
        self.inbox.emit("accounts", "", "", NET, None);
    }

    // ---- Requests ----

    async fn call(&self, team: &str, method: &str, args: &[(&str, String)]) -> R<Value> {
        let (cookie, token) = {
            let i = self.lock();
            let t = i.teams.get(team).ok_or_else(|| SlackError::LoggedOut("no workspace".into()))?;
            (i.cookie.clone(), t.ws.token.clone())
        };
        api::call(&self.http, &self.hosts, &cookie, &token, method, args).await
    }

    /// A read, tried again after the waits its failure calls for.
    async fn read(&self, team: &str, method: &str, args: &[(&str, String)]) -> R<Value> {
        let run = self.lock().run;
        let mut attempt = 0;
        loop {
            match self.call(team, method, args).await {
                Ok(v) => return Ok(v),
                Err(e) => match api::retry_wait(&e, attempt).filter(|_| self.lock().run == run) {
                    Some(w) => {
                        log::info!("slack {method}: {e}, again in {}s", w.as_secs());
                        tokio::time::sleep(w).await;
                        attempt += 1;
                    }
                    None => return Err(e),
                },
            }
        }
    }

    /// A write, sent again when Slack put it off for its rate; no other failure is: it may have
    /// been done.
    async fn write(&self, team: &str, method: &str, args: &[(&str, String)]) -> R<Value> {
        let run = self.lock().run;
        let mut attempt = 0;
        loop {
            let e = match self.call(team, method, args).await {
                Ok(v) => return Ok(v),
                Err(e) => e,
            };
            let Some(w) = api::write_wait(&e, attempt).filter(|_| self.still(run)) else { return Err(e) };
            log::info!("slack {method}: again in {}s", w.as_secs());
            tokio::time::sleep(w).await;
            attempt += 1;
        }
    }

    /// A call to Slack's directory of people (JSON sent as plain text, as the web client does).
    async fn edge(&self, team: &str, path: &str, mut body: Value) -> R<Value> {
        let (cookie, token) = {
            let i = self.lock();
            let t = i.teams.get(team).ok_or_else(|| SlackError::LoggedOut("no workspace".into()))?;
            (i.cookie.clone(), t.ws.token.clone())
        };
        body["token"] = json!(token);
        let url = format!("{}/cache/{team}/{path}", self.hosts.edge);
        let rb = crate::chrome_net::fetch(self.http.post(&url), &http::Method::POST, &url, "https://app.slack.com/", None)
            .header("content-type", "text/plain;charset=UTF-8")
            .header("cookie", format!("d={cookie}"))
            .body(body.to_string());
        api::json(rb).await
    }

    // ---- Session ----

    /// What the last run knew: the workspaces, and their channels already here.
    fn load(&self) {
        let cookie = self.inbox.setting(&self.key("cookies")).unwrap_or_default();
        let list: Vec<Value> = self.inbox.setting(&self.key("teams")).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let login = self.me().unwrap_or_default();
        let rooms: Vec<(String, String, String, bool)> = {
            let db = self.inbox.db();
            db.prepare("SELECT portal_id, name, server, is_dm FROM room WHERE network=? AND login_id=?")
                .and_then(|mut st| st.query_map([NET, &login], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|r| r.flatten().collect()))
                .unwrap_or_default()
        };
        let mut i = self.lock();
        i.cookie = cookie;
        i.teams.clear();
        i.order.clear();
        for t in &list {
            let s = |k: &str| t[k].as_str().unwrap_or_default().to_string();
            let ws = Workspace { id: s("id"), token: s("token"), name: s("name"), url: s("url"), user: s("user") };
            if ws.id.is_empty() {
                continue;
            }
            i.order.push(ws.id.clone());
            i.teams.insert(ws.id.clone(), Team { ws, icon: s("icon"), ..Default::default() });
        }
        for (p, name, server, dm) in rooms {
            let Some((team, chan)) = split(&p) else { continue };
            let Some(t) = i.teams.get_mut(team) else { continue };
            let kind = match (dm, server.is_empty()) {
                (true, _) => Kind::Dm,
                (false, true) => Kind::Group,
                _ => Kind::Channel,
            };
            t.chans.insert(chan.to_string(), Chan { name: name.trim_start_matches('#').to_string(), kind, ..Default::default() });
        }
    }

    fn save_teams(&self) {
        let list: Vec<Value> = {
            let i = self.lock();
            i.order
                .iter()
                .filter_map(|id| i.teams.get(id))
                .map(|t| json!({ "id": t.ws.id, "token": t.ws.token, "name": t.ws.name, "url": t.ws.url, "user": t.ws.user, "icon": t.icon }))
                .collect()
        };
        self.inbox.set_setting(&self.key("teams"), &Value::Array(list).to_string());
    }

    /// Connects with what a login gave, or with the saved session.
    pub async fn connect(&self, login: Option<Login>) -> Result<(), EngineError> {
        if let Some(l) = login {
            let cookie = api::cookie_value(&l.cookie);
            if !cookie.starts_with("xoxd-") {
                return Err(EngineError::msg("not logged in to Slack"));
            }
            let mut found = login::workspaces(&self.http, &self.hosts, &cookie, &l.config, &l.page).await;
            if found.is_err() && l.token.starts_with("xoxc-") {
                let config = json!({ "teams": { (login::team_of_url(&l.page).unwrap_or_else(|| "T".into())): { "token": l.token } } }).to_string();
                found = login::workspaces(&self.http, &self.hosts, &cookie, &config, "").await;
            }
            self.take(cookie, found?);
        }
        self.start()
    }

    /// Connects with a session copied from a paired device (its settings just written): asked of
    /// Slack first, a token at a time, so that one that ended is said rather than left trying.
    pub(crate) async fn connect_copied(&self) -> Result<(), EngineError> {
        let (cookie, config) = {
            let i = self.lock();
            let teams: serde_json::Map<String, Value> =
                i.order.iter().filter_map(|t| i.teams.get(t)).map(|t| (t.ws.id.clone(), json!({ "token": t.ws.token, "name": t.ws.name, "url": t.ws.url, "user_id": t.ws.user }))).collect();
            (i.cookie.clone(), json!({ "teams": teams }).to_string())
        };
        let r = self.connect(Some(Login { cookie, config, ..Default::default() })).await;
        if let Err(EngineError::Failed(e)) = &r
            && *e == SlackError::LoggedOut(String::new()).to_string()
        {
            self.inbox.set_setting(&self.key("cookies"), "");
        }
        r
    }

    // ---- Login by e-mail ----

    fn code_step(id: &str, instructions: &str) -> Value {
        let mut field = json!({ "type": "2fa_code", "id": id, "name": "Code" });
        if id == "code" {
            // As slack.com/signin takes it: six letters or digits, in capitals, three by three.
            field = json!({ "type": "code", "id": id, "name": "Code", "groups": [3, 3], "letters": true });
        }
        json!({ "type": "user_input", "step_id": id, "instructions": instructions, "user_input": { "fields": [field] } })
    }

    /// Asks Slack to send its code; the step that asks for it.
    pub async fn email_start(&self, email: &str) -> Result<Option<Value>, String> {
        let mut e = login::Email { address: email.to_string(), ..Default::default() };
        let captcha = login::send_code(&self.http, &self.hosts, &mut e).await?;
        self.lock().email = e;
        Ok(Some(match captcha {
            Some(key) => Self::captcha_step(&key, "Slack wants to check that you're a person."),
            None => Self::code_step("code", "Type the code Slack sent you by e-mail."),
        }))
    }

    /// Slack's CAPTCHA, shown by the app: only the user solves it.
    fn captcha_step(key: &str, instructions: &str) -> Value {
        json!({ "type": "user_input", "step_id": "captcha", "instructions": instructions,
                "user_input": { "fields": [{ "type": "token", "id": "slack.captcha", "name": "Captcha", "description": json!({ "sitekey": key }).to_string() }] } })
    }

    /// The CAPTCHA's answer: Slack then sends its code.
    pub async fn email_captcha(&self, answer: &str) -> Result<Option<Value>, String> {
        let mut e = self.lock().email.clone();
        if e.address.is_empty() {
            return Err("This login has ended: start it again.".into());
        }
        let refused = login::send_code_solved(&self.http, &self.hosts, &mut e, answer.trim()).await?;
        self.lock().email = e;
        Ok(Some(match refused {
            Some(key) => Self::captcha_step(&key, "Slack didn't accept this answer. Try again."),
            None => Self::code_step("code", "Type the code Slack sent you by e-mail."),
        }))
    }

    /// The e-mail's code: signs in, or asks for a workspace's two-factor code.
    pub async fn email_code(&self, code: &str) -> Result<Option<Value>, String> {
        let mut e = self.lock().email.clone();
        if e.address.is_empty() {
            return Err("This login has ended: start it again.".into());
        }
        // Right once: a second try after it (Slack not reached) doesn't ask for it again.
        if e.places.is_empty() {
            e.places = login::check_code(&self.http, &self.hosts, &mut e, code).await?;
            self.lock().email = e.clone();
        }
        login::enter(&self.http, &self.hosts, &mut e).await?;
        self.lock().email = e.clone();
        self.email_done(e).await
    }

    pub async fn email_two_factor(&self, code: &str) -> Result<Option<Value>, String> {
        let mut e = self.lock().email.clone();
        login::enter_two_factor(&self.http, &self.hosts, &mut e, code).await?;
        self.lock().email = e.clone();
        self.email_done(e).await
    }

    async fn email_done(&self, e: login::Email) -> Result<Option<Value>, String> {
        if e.waiting.is_some() {
            return Ok(Some(Self::code_step("two_factor", "Type the code of your authenticator app.")));
        }
        let login = Login { cookie: e.cookie.clone(), config: e.as_config(), token: e.tokens.first().cloned().unwrap_or_default(), ..Default::default() };
        self.connect(Some(login)).await.map_err(|e| e.to_string())?;
        self.lock().email = Default::default();
        Ok(None)
    }

    /// A session just checked: kept, with its workspaces.
    fn take(&self, cookie: String, found: Vec<Workspace>) {
        // The workspace the page ended on comes first when it is the only one named.
        let first = found.first().map(|w| (portal(&w.id, &w.user), w.name.clone())).unwrap_or_default();
        self.inbox.set_setting(&self.key("cookies"), &cookie);
        if self.me().is_none() {
            self.inbox.set_setting(&self.key("me"), &first.0);
        }
        let name = if found.len() > 1 { format!("{} +{}", first.1, found.len() - 1) } else { first.1 };
        self.inbox.set_setting(&self.key("name"), &name);
        {
            let mut i = self.lock();
            i.cookie = cookie;
            i.order = found.iter().map(|w| w.id.clone()).collect();
            let mut old = std::mem::take(&mut i.teams);
            for w in found {
                let mut t = old.remove(&w.id).unwrap_or_default();
                t.ws = w;
                i.teams.insert(t.ws.id.clone(), t);
            }
        }
        self.save_teams();
    }

    /// Starts every workspace's connection that isn't running.
    fn start(&self) -> Result<(), EngineError> {
        let (run, teams) = {
            let mut i = self.lock();
            if i.cookie.is_empty() || i.teams.is_empty() {
                return Err(EngineError::msg("not logged in to Slack"));
            }
            i.error.clear();
            if i.teams.values().all(|t| !t.running) {
                i.run += 1;
            }
            let run = i.run;
            let mut out = vec![];
            for id in i.order.clone() {
                if let Some(t) = i.teams.get_mut(&id).filter(|t| !t.running) {
                    t.running = true;
                    out.push(id);
                }
            }
            (run, out)
        };
        self.changed();
        for id in teams {
            let me = self.clone();
            tokio::spawn(async move { me.run(id, run).await });
        }
        Ok(())
    }

    fn still(&self, run: u64) -> bool {
        self.lock().run == run
    }

    /// Takes the session of a new login of this account: its cookie and workspaces. What is
    /// here stays.
    pub fn adopt_session(&self, other: &Sl) {
        self.disconnect();
        for name in ["cookies", "teams", "browser", "name"] {
            if let Some(v) = other.inbox.setting(&other.key(name)).filter(|v| !v.is_empty()) {
                self.inbox.set_setting(&self.key(name), &v);
            }
        }
        self.load();
    }

    pub fn disconnect(&self) {
        {
            let mut i = self.lock();
            i.run += 1;
            for t in i.teams.values_mut() {
                t.running = false;
                t.out = None;
            }
        }
        self.stop.send_modify(|v| *v = v.wrapping_add(1));
        self.changed();
    }

    /// Signs out of every workspace (best effort) and forgets this account's settings.
    pub async fn logout(&self) {
        let teams = self.lock().order.clone();
        for t in teams {
            let out = tokio::time::timeout(Duration::from_secs(10), self.call(&t, "auth.signout", &[])).await;
            if let Ok(Err(e)) = out {
                log::info!("slack logout: {e}");
            }
        }
        self.forget_here();
    }

    /// Stops and forgets this account's settings here, nothing sent to Slack.
    pub fn forget_here(&self) {
        self.disconnect();
        {
            let mut i = self.lock();
            i.cookie.clear();
            i.teams.clear();
            i.order.clear();
            i.error.clear();
        }
        crate::accounts::forget_settings(&self.inbox, NET, self.slot, &["cookies", "teams", "me", "name", "browser"], &["read"]);
        self.changed();
    }

    /// Slack ended a workspace's session. The last one takes the account's with it.
    fn team_over(&self, team: &str, code: &str) {
        log::warn!("slack: a workspace's session is over ({code})");
        let last = {
            let mut i = self.lock();
            if let Some(t) = i.teams.get_mut(team) {
                t.running = false;
                t.out = None;
                t.ws.token.clear();
            }
            let last = i.teams.values().all(|t| t.ws.token.is_empty());
            if last {
                i.error = SlackError::LoggedOut(code.into()).to_string();
            }
            last
        };
        self.save_teams();
        if last {
            self.inbox.set_setting(&self.key("cookies"), "");
        }
        self.changed();
    }

    /// A workspace's connection, for as long as the account is on.
    async fn run(&self, team: String, run: u64) {
        let mut net = self.net.subscribe();
        let mut failures = 0u32;
        let mut renewed = false;
        while self.still(run) {
            let started = Instant::now();
            let end = self.session(&team, run).await;
            if !self.still(run) {
                return;
            }
            self.team(&team, |t| t.out = None);
            self.presence_unknown(&team);
            if started.elapsed() >= Duration::from_secs(60) {
                failures = 0;
                renewed = false;
            }
            let wait = match end {
                End::Stopped => return,
                End::LoggedOut(code) => {
                    // A token can end before its session: a new one is asked for, once.
                    match if renewed { Renewal::Refused } else { self.renew(&team).await } {
                        Renewal::Done => {
                            renewed = true;
                            continue;
                        }
                        Renewal::Refused => return self.team_over(&team, &code),
                        // Asked again after a wait: the session may well be good.
                        Renewal::Unreachable(e) => {
                            log::info!("slack new token: {e}");
                            failures += 1;
                            backoff(failures)
                        }
                    }
                }
                End::Closed if failures == 0 => {
                    failures += 1;
                    crate::client_id::jitter(Duration::from_secs(2), 0.5)
                }
                other => {
                    if let End::Failed(e) = &other {
                        log::info!("slack: {e}");
                        self.lock().error = e.to_string();
                    }
                    failures += 1;
                    let asked = match other {
                        End::Failed(SlackError::RateLimited(Some(w))) => w,
                        _ => Duration::ZERO,
                    };
                    backoff(failures).max(asked)
                }
            };
            self.changed();
            if crate::client_id::wait_or_network(&mut net, wait).await {
                failures = 0;
            }
        }
    }

    /// A new token for a workspace, from the session's cookie.
    async fn renew(&self, team: &str) -> Renewal {
        let cookie = self.lock().cookie.clone();
        match login::ask_tokens(&self.http, &self.hosts, &cookie, &[team.to_string()]).await {
            Ok(mut l) => {
                // Tokens found without their workspace: Slack says whose they are.
                for w in l.iter_mut().filter(|w| w.id.is_empty()) {
                    match login::check(&self.http, &self.hosts, &cookie, w).await {
                        Ok(known) => *w = known,
                        Err(e @ (SlackError::Network(_) | SlackError::Server(_) | SlackError::RateLimited(_))) => return Renewal::Unreachable(e),
                        Err(_) => {}
                    }
                }
                let Some(w) = l.into_iter().find(|w| w.id == team) else { return Renewal::Refused };
                let new = self.team(team, |t| std::mem::replace(&mut t.ws.token, w.token.clone()) != w.token).unwrap_or(false);
                self.save_teams();
                if new { Renewal::Done } else { Renewal::Refused }
            }
            // Slack can't be reached: not the end of the session.
            Err(e @ (SlackError::Network(_) | SlackError::Server(_) | SlackError::RateLimited(_))) => Renewal::Unreachable(e),
            Err(_) => Renewal::Refused,
        }
    }

    /// One connection of a workspace: its socket, its state as it is now, then what happens.
    async fn session(&self, team: &str, run: u64) -> End {
        let mut stop = self.stop.subscribe();
        let mut net = self.net.subscribe();
        let (cookie, token) = {
            let i = self.lock();
            match i.teams.get(team) {
                Some(t) if !t.ws.token.is_empty() => (i.cookie.clone(), t.ws.token.clone()),
                _ => return End::Stopped,
            }
        };
        let url = format!(
            "{}/?token={token}&sync_desync=1&slack_client=desktop&start_args=%3Fagent%3Dclient%26org_wide_aware%3Dtrue%26no_annotations%3Dtrue&no_query_on_subscribe=1&flannel=3&lazy_channels=1&gateway_server={team}-1&batch_presence_aware=1",
            self.hosts.socket
        );
        let cookies = format!("d={cookie}");
        let ws = tokio::select! {
            r = crate::chrome_net::websocket(self.browser(), &url, "https://app.slack.com", Some(&cookies)) => r,
            _ = stop.changed() => return End::Stopped,
        };
        let mut ws = match ws {
            Ok(ws) => ws,
            Err(e) => {
                return match crate::chrome_net::refused_status(&e) {
                    Some(401 | 403) => End::LoggedOut("socket".into()),
                    Some(429) => End::Failed(SlackError::RateLimited(None)),
                    Some(s) => End::Failed(SlackError::Server(s)),
                    None => End::Failed(SlackError::Network(api::without_address(&e))),
                };
            }
        };
        let (out, mut outgoing) = mpsc::unbounded_channel::<String>();
        // What the socket says is handled in order, after the workspace's state is read.
        let (events, mut queue) = mpsc::unbounded_channel::<Value>();
        let me = self.clone();
        let id = team.to_string();
        let mut work = tokio::spawn(async move {
            me.boot(&id, run).await?;
            if !me.still(run) {
                return Ok(());
            }
            me.team(&id, |t| t.out = Some(out));
            me.ask_presence(&id, None);
            me.lock().error.clear();
            me.changed();
            while let Some(e) = queue.recv().await {
                if !me.still(run) {
                    break;
                }
                me.on_event(&id, &e).await;
            }
            Ok::<(), SlackError>(())
        });
        let mut beat = tokio::time::interval(crate::client_id::jitter(Duration::from_secs(25), 0.2));
        beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut n = 0u64;
        let mut heard = Instant::now();
        let end = loop {
            tokio::select! {
                m = ws.next() => {
                    heard = Instant::now();
                    let text = match m {
                        Some(Ok(m)) if m.is_text() => m.as_text().unwrap_or_default().to_string(),
                        Some(Ok(m)) if m.is_close() => break End::Closed,
                        Some(Ok(_)) => continue,
                        Some(Err(e)) => break End::Failed(SlackError::Network(api::without_address(&e.to_string()))),
                        None => break End::Closed,
                    };
                    let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
                    match v["type"].as_str().unwrap_or_default() {
                        "pong" | "hello" | "reconnect_url" | "" => {}
                        // The server is about to close: a new socket first.
                        "goodbye" => break End::Closed,
                        "error" => {
                            let code = v["error"]["msg"].as_str().or(v["error"].as_str()).unwrap_or("error").to_string();
                            break match api::refusal(&code) {
                                SlackError::LoggedOut(c) => End::LoggedOut(c),
                                e => End::Failed(e),
                            };
                        }
                        _ => drop(events.send(v)),
                    }
                }
                Some(text) = outgoing.recv() => {
                    if ws.send(WsMessage::text(text)).await.is_err() {
                        break End::Closed;
                    }
                }
                _ = beat.tick() => {
                    if heard.elapsed() > SOCKET_SILENCE {
                        break End::Closed;
                    }
                    n += 1;
                    if ws.send(WsMessage::text(json!({ "type": "ping", "id": n }).to_string())).await.is_err() {
                        break End::Closed;
                    }
                }
                r = &mut work => break match r {
                    Ok(Err(SlackError::LoggedOut(c))) => End::LoggedOut(c),
                    Ok(Err(e)) => End::Failed(e),
                    _ => End::Closed,
                },
                _ = net.changed() => break End::Closed,
                _ = stop.changed() => break End::Stopped,
            }
        };
        work.abort();
        let _ = tokio::time::timeout(Duration::from_secs(2), ws.close()).await;
        end
    }

    // ---- The workspace's state ----

    /// Reads a workspace as it is: its chats, what is unread, the user's settings; then what
    /// was missed is fetched beside.
    async fn boot(&self, team: &str, run: u64) -> R<()> {
        let args = [
            ("version_all_channels", "false".to_string()), ("omit_channels", "false".into()), ("include_min_version_bump_check", "0".into()),
            ("return_all_relevant_mpdms", "true".into()), ("_x_reason", "initial-data".into()),
        ];
        let boot = self.read(team, "client.userBoot", &args).await?;
        let counts = self
            .read(team, "client.counts", &[("thread_counts_by_channel", "true".into()), ("org_wide_aware", "true".into()), ("include_file_channels", "true".into())])
            .await?;
        if !self.still(run) {
            return Ok(());
        }
        let fresh = self.take_boot(team, &boot, &counts);
        // The names of the people the user writes with, then of the user groups; the emoji.
        let people: Vec<String> = {
            let i = self.lock();
            let t = i.teams.get(team);
            let mut l: Vec<(String, String)> = t.into_iter().flat_map(|t| t.chans.values()).filter(|c| c.kind == Kind::Dm && !c.user.is_empty()).map(|c| (c.latest.clone(), c.user.clone())).collect();
            l.sort_by(|a, b| b.cmp(a));
            let me = t.map(|t| t.ws.user.clone()).unwrap_or_default();
            std::iter::once(me).chain(l.into_iter().map(|x| x.1)).take(400).collect()
        };
        if let Err(e) = self.fetch_people(team, &people).await {
            log::info!("slack people: {e}");
        }
        match self.read(team, "emoji.list", &[]).await {
            Ok(v) => self.take_emoji(team, &v["emoji"]),
            Err(e) => log::info!("slack emoji: {e}"),
        }
        match self.read(team, "usergroups.list", &[("include_users", "true".into())]).await {
            Ok(v) => self.take_groups(team, &v["usergroups"]),
            Err(e) => log::info!("slack user groups: {e}"),
        }
        let targets = self.materialize(team, &fresh);
        log::info!("slack: a workspace is read ({} chats to catch up)", targets.len());
        let (me, team) = (self.clone(), team.to_string());
        tokio::spawn(async move {
            for (room, chan) in targets {
                if !me.still(run) {
                    return;
                }
                if let Err(e) = me.fill_gap(&team, &chan, &room, true).await {
                    log::info!("slack catch-up: {e}");
                }
                tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(600), 0.4)).await;
            }
        });
        Ok(())
    }

    /// The boot's answer into the workspace's state. Returns the pinned chats.
    fn take_boot(&self, team: &str, boot: &Value, counts: &Value) -> HashSet<String> {
        let open: HashSet<&str> = boot["is_open"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        let starred: HashSet<String> = boot["starred"].as_array().into_iter().flatten().filter_map(|s| s.as_str().or(s["channel"].as_str())).map(str::to_string).collect();
        let icon = [&boot["team"]["icon"], &boot["team"]["profile"]["icon"]].into_iter().flat_map(|i| ["image_132", "image_102", "image_88", "image_68"].iter().filter_map(|k| i[*k].as_str())).find(|u| api::is_cdn(u)).unwrap_or_default().to_string();
        let count: HashMap<&str, &Value> = ["channels", "mpims", "ims"].iter().flat_map(|k| counts[*k].as_array().into_iter().flatten()).filter_map(|c| c["id"].as_str().map(|id| (id, c))).collect();
        self.team(team, |t| {
            if let Some(n) = boot["team"]["name"].as_str().filter(|n| !n.is_empty()) {
                t.ws.name = n.to_string();
            }
            if !icon.is_empty() {
                t.icon = icon;
            }
            t.chans.clear();
            t.gaps.clear();
            t.listed.clear();
            t.take_prefs(&boot["prefs"]);
            let ims = boot["ims"].as_array().into_iter().flatten().map(|c| (c, true));
            for (c, im) in boot["channels"].as_array().into_iter().flatten().map(|c| (c, false)).chain(ims) {
                let Some(id) = c["id"].as_str() else { continue };
                let n = count.get(id);
                let latest = n.and_then(|n| n["latest"].as_str()).unwrap_or_default();
                let mut chan = Chan::of(c);
                if im {
                    chan.kind = Kind::Dm;
                }
                let active = api::ms(latest) > 0;
                // Conversations closed there, or never written in, aren't shown.
                if chan.kind.direct() && !open.contains(id) && !(active && n.is_some_and(|n| n["has_unreads"].as_bool() == Some(true))) && c["is_open"].as_bool() != Some(true) {
                    continue;
                }
                if !chan.kind.direct() && (chan.archived || c["is_member"].as_bool() == Some(false)) {
                    continue;
                }
                if let Some(n) = n {
                    chan.latest = latest.to_string();
                    chan.read = n["last_read"].as_str().unwrap_or_default().to_string();
                    chan.mentions = n["mention_count"].as_i64().unwrap_or(0);
                }
                t.chans.insert(id.to_string(), chan);
            }
        });
        self.save_teams();
        starred
    }

    fn take_emoji(&self, team: &str, list: &Value) {
        let all: HashMap<String, String> = list.as_object().into_iter().flatten().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect();
        self.team(team, |t| t.emoji = all);
    }

    fn take_groups(&self, team: &str, list: &Value) {
        self.team(team, |t| {
            for g in list.as_array().into_iter().flatten() {
                let Some(id) = g["id"].as_str() else { continue };
                let mine = g["users"].as_array().is_some_and(|l| l.iter().any(|u| u.as_str() == Some(&t.ws.user)));
                t.groups.insert(id.to_string(), (g["handle"].as_str().or(g["name"].as_str()).unwrap_or_default().to_string(), mine));
            }
        });
    }

    /// Every chat of a workspace here, with its state there. Returns those to catch up now:
    /// the direct messages behind, and the channels with unread mentions.
    fn materialize(&self, team: &str, starred: &HashSet<String>) -> Vec<(String, String)> {
        let mut chans: Vec<(String, Chan, bool)> = self.team(team, |t| t.chans.iter().map(|(id, c)| (id.clone(), c.clone(), t.muted.contains(id))).collect()).unwrap_or_default();
        chans.sort_by(|a, b| b.1.latest.cmp(&a.1.latest));
        let first = self.inbox.setting(&self.key(&format!("read.{team}"))).is_none();
        let (mut dms, mut channels) = (vec![], vec![]);
        for (id, c, muted) in &chans {
            let Some(room) = self.room(team, id) else { continue };
            let newest = self.newest_here(&room);
            let behind = api::ms(&c.latest) > 0 && c.latest.as_str() > newest.as_str();
            // One noted before stays until it is read, whatever came since.
            let behind = self.note_gap(team, id, &room, behind.then_some(newest));
            let st = NetChatState { pinned: Some(starred.contains(id)), muted_until: Some(if *muted { -1 } else { 0 }), ..Default::default() };
            self.inbox.chat_state_from_network(&room, &st, false);
            if !c.read.is_empty() {
                self.inbox.read_elsewhere_upto(&room, api::ms(&c.read));
            }
            if c.kind.direct() && behind && dms.len() < CATCH_UP_DMS {
                dms.push((room, id.clone()));
            } else if !c.kind.direct() {
                if c.mentions > 0 && behind && channels.len() < CATCH_UP_CHANNELS {
                    channels.push((room, id.clone()));
                } else if c.mentions == 0 {
                    self.inbox.unread_from_network(&room, 0, Some(0));
                }
            }
        }
        // The first time, the direct messages' place in the list is their last message's.
        if first {
            for (id, c, _) in chans.iter().filter(|(_, c, _)| c.kind.direct() && api::ms(&c.latest) > 0) {
                if let Some(room) = self.room_of(team, id) {
                    let _ = self.inbox.db().execute("UPDATE room SET last_ts=MAX(last_ts, ?2) WHERE room_id=?1", rusqlite::params![room, api::ms(&c.latest)]);
                }
            }
            self.inbox.set_setting(&self.key(&format!("read.{team}")), "1");
        }
        dms.extend(channels);
        dms
    }

    fn room_of(&self, team: &str, chan: &str) -> Option<String> {
        let login = self.me()?;
        self.inbox
            .db()
            .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, login, portal(team, chan)], |r| r.get(0))
            .ok()
    }

    /// The chat of a channel, made or renamed as it is now; None for one not in the map.
    fn room(&self, team: &str, chan: &str) -> Option<String> {
        let login = self.me()?;
        let (c, ws, icon, several) = {
            let i = self.lock();
            let t = i.teams.get(team)?;
            (t.chans.get(chan)?.clone(), t.ws.name.clone(), t.icon.clone(), i.teams.len() > 1)
        };
        // With several workspaces, a direct message says which one it is in.
        let place = |n: String| if several && !n.is_empty() && !ws.is_empty() { format!("{n} · {ws}") } else { n };
        match c.kind {
            Kind::Dm => {
                let own = self.team(team, |t| t.ws.user == c.user).unwrap_or(false);
                let p = self.person(team, &c.user);
                let (room, _) = self.inbox.room_for(NET, &login, &portal(team, chan), true, &place(p.name.clone()));
                if !p.avatar.is_empty() {
                    self.inbox.set_room_field(&room, "avatar", &p.avatar);
                }
                if !own && !c.user.is_empty() {
                    self.inbox.set_member(&room, &Inbox::user_id(NET, &portal(team, &c.user)), &p.name, &p.avatar);
                }
                Some(room)
            }
            Kind::Group => Some(self.inbox.room_for(NET, &login, &portal(team, chan), false, &place(c.name)).0),
            _ => {
                let (room, _) = self.inbox.room_for(NET, &login, &portal(team, chan), false, &format!("#{}", c.name));
                self.inbox.set_server(&room, if ws.is_empty() { "Slack" } else { &ws }, team);
                self.inbox.set_room_field(&room, "topic", &self.topic_shown(team, &c.topic));
                if !icon.is_empty() {
                    self.inbox.set_room_field(&room, "avatar", &icon);
                }
                Some(room)
            }
        }
    }

    // ---- People ----

    /// Someone as known here ("" for a name not known).
    fn person(&self, team: &str, user: &str) -> Person {
        if user.is_empty() {
            return Person::default();
        }
        if let Some(p) = self.team(team, |t| t.people.get(user).cloned()).flatten() {
            return p;
        }
        self.inbox
            .db()
            .query_row("SELECT displayname, avatar FROM profile WHERE user_id=?", [Inbox::user_id(NET, &portal(team, user))], |r| Ok(Person { name: r.get(0)?, avatar: r.get(1)? }))
            .unwrap_or_default()
    }

    fn set_person(&self, team: &str, user: &str, name: &str, avatar: &str) {
        if user.is_empty() || name.is_empty() {
            return;
        }
        let new = Person { name: name.into(), avatar: avatar.into() };
        let same = self.team(team, |t| {
            let before = t.people.insert(user.to_string(), new.clone());
            t.unknown.remove(user);
            before.is_some_and(|b| b.name == new.name && b.avatar == new.avatar)
        });
        if same != Some(false) {
            return;
        }
        let id = Inbox::user_id(NET, &portal(team, user));
        self.inbox.set_profile(&id, name, avatar);
        // Their direct message takes the name (and says its workspace).
        let dm = self.team(team, |t| t.chans.iter().find(|(_, c)| c.kind == Kind::Dm && c.user == user).map(|(c, _)| c.clone())).flatten();
        if let Some(c) = dm.filter(|c| self.room_of(team, c).is_some()) {
            self.room(team, &c);
        }
    }

    fn take_user(&self, team: &str, u: &Value) {
        if let Some(id) = u["id"].as_str() {
            self.set_person(team, id, &name_of(u), &avatar_of(&u["profile"]));
        }
    }

    /// Reads people's names and pictures, by groups of 50.
    async fn fetch_people(&self, team: &str, ids: &[String]) -> R<()> {
        for some in ids.chunks(50) {
            let asked: serde_json::Map<String, Value> = some.iter().filter(|i| !i.is_empty()).map(|i| (i.clone(), json!(0))).collect();
            if asked.is_empty() {
                continue;
            }
            let body = json!({ "check_interaction": true, "include_profile_only_users": true, "updated_ids": asked });
            let mut got: HashSet<String> = HashSet::new();
            match self.edge(team, "users/info", body).await {
                Ok(v) => {
                    for u in v["results"].as_array().into_iter().flatten() {
                        self.take_user(team, u);
                        got.extend(u["id"].as_str().map(str::to_string));
                    }
                }
                Err(SlackError::LoggedOut(c)) => return Err(SlackError::LoggedOut(c)),
                Err(e) => log::info!("slack directory: {e}"),
            }
            // Those it didn't give, one by one.
            for id in some.iter().filter(|i| !i.is_empty() && !got.contains(*i)).take(10) {
                match self.read(team, "users.info", &[("user", id.clone())]).await {
                    Ok(v) => self.take_user(team, &v["user"]),
                    Err(SlackError::Refused(_)) => drop(self.team(team, |t| t.unknown.insert(id.clone()))),
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(())
    }

    /// Makes sure the people of a message have a name before it is shown.
    async fn know(&self, team: &str, ids: Vec<String>) {
        let mut missing: Vec<String> = ids.into_iter().filter(|u| (u.starts_with('U') || u.starts_with('W')) && self.person(team, u).name.is_empty()).collect();
        missing.sort();
        missing.dedup();
        self.team(team, |t| missing.retain(|u| !t.unknown.contains(u)));
        if missing.is_empty() {
            return;
        }
        if let Err(e) = self.fetch_people(team, &missing).await {
            log::info!("slack people: {e}");
        }
    }

    /// People shown without a name ("<workspace>-<user>"), asked for by the app.
    pub(crate) async fn fetch_names(&self, ids: &[String]) {
        let mut by_team: HashMap<String, Vec<String>> = HashMap::new();
        for (t, u) in ids.iter().filter_map(|i| split(i)) {
            by_team.entry(t.to_string()).or_default().push(u.to_string());
        }
        for (t, users) in by_team {
            self.know(&t, users.clone()).await;
            let learned: Vec<String> = users.iter().filter(|u| !self.person(&t, u).name.is_empty()).map(|u| Inbox::user_id(NET, &portal(&t, u))).collect();
            self.inbox.names_learned(NET, &learned);
        }
    }

    /// The picture of a workspace's own emoji, or the emoji it is another name of.
    fn own_emoji(&self, team: &str, name: &str) -> Option<String> {
        let i = self.lock();
        let all = &i.teams.get(team)?.emoji;
        let mut name = name;
        for _ in 0..5 {
            match all.get(name) {
                Some(v) => match v.strip_prefix("alias:") {
                    Some(a) => name = a,
                    None => return Some(v.clone()).filter(|u| api::is_cdn(u)),
                },
                None => return emoji::emoji_of(name),
            }
        }
        None
    }

    /// The picture of a reaction (":name:") that is one of the workspace's own emoji.
    pub(crate) fn reaction_url(&self, portal: &str, key: &str) -> Option<String> {
        let name = key.strip_prefix(':')?.strip_suffix(':')?;
        self.own_emoji(split(portal)?.0, name).filter(|u| u.starts_with("https://"))
    }

    // ---- Presence ----

    /// The chat of a direct message was opened: whether its person is there is followed.
    fn watch(&self, team: &str, chan: &str) {
        let user = self.team(team, |t| {
            let user = t.chans.get(chan).filter(|c| c.kind == Kind::Dm && !c.user.is_empty() && c.user != t.ws.user).map(|c| c.user.clone())?;
            if t.watched.last() == Some(&user) {
                return None;
            }
            t.watched.retain(|u| *u != user);
            t.watched.push(user.clone());
            let extra = t.watched.len().saturating_sub(WATCHED);
            t.watched.drain(..extra);
            Some(user)
        });
        if let Some(u) = user.flatten() {
            self.ask_presence(team, Some(&u));
        }
    }

    /// Tells the socket whose presence is wanted (its whole list each time), and asks how it is
    /// now for one person, or for all of them.
    fn ask_presence(&self, team: &str, one: Option<&str>) {
        self.team(team, |t| {
            let Some(out) = t.out.as_ref().filter(|_| !t.watched.is_empty()) else { return };
            let now = one.map(|u| vec![u.to_string()]).unwrap_or_else(|| t.watched.clone());
            let _ = out.send(json!({ "type": "presence_sub", "ids": t.watched }).to_string());
            let _ = out.send(json!({ "type": "presence_query", "ids": now }).to_string());
        });
    }

    fn show_presence(&self, team: &str, users: &[&str], here: bool) {
        let chans: Vec<String> = self
            .team(team, |t| t.chans.iter().filter(|(_, c)| c.kind == Kind::Dm && users.contains(&c.user.as_str())).map(|(id, _)| id.clone()).collect())
            .unwrap_or_default();
        for room in chans.iter().filter_map(|c| self.room_of(team, c)) {
            self.inbox.set_presence(&room, here, 0);
        }
    }

    /// The socket is closed: nobody is shown as there meanwhile.
    fn presence_unknown(&self, team: &str) {
        let users = self.team(team, |t| t.watched.clone()).unwrap_or_default();
        if !users.is_empty() {
            self.show_presence(team, &users.iter().map(String::as_str).collect::<Vec<_>>(), false);
        }
    }

    // ---- What the app lists ----

    /// A channel as the app lists it under its workspace; None for a direct message.
    pub(crate) fn channel_meta(&self, portal: &str) -> Option<Value> {
        let (team, chan) = split(portal)?;
        let i = self.lock();
        let t = i.teams.get(team)?;
        let c = t.chans.get(chan).filter(|c| !c.kind.direct())?;
        // In the order of the alphabet, as Slack lists them.
        let pos = t.chans.values().filter(|o| !o.kind.direct() && o.name < c.name).count();
        Some(json!({
            "channel": c.name, "channel_type": 0, "channel_pos": pos, "category": "", "category_pos": -1,
            "server_pos": i.order.iter().position(|o| o == team).map(|p| p as i64).unwrap_or(-1),
            "has_new": !t.muted.contains(chan) && api::ms(&c.latest) > 0 && c.latest > c.read,
        }))
    }

    /// The last message read in a chat, in milliseconds.
    pub(crate) fn read_marker(&self, portal: &str) -> Option<i64> {
        let (team, chan) = split(portal)?;
        self.team(team, |t| t.chans.get(chan).map(|c| api::ms(&c.read)).filter(|m| *m > 0)).flatten()
    }

    /// What a chat allows: an archived channel is only read.
    pub(crate) fn room_caps(&self, portal: &str) -> Value {
        let Some((team, chan)) = split(portal) else { return json!({}) };
        match self.team(team, |t| t.chans.get(chan).cloned()).flatten() {
            Some(c) if c.archived => json!({ "topic": false, "rename": false, "send_text": false, "send_media": false, "send_file": false, "send_voice": false, "location": false, "react": false, "edit": false, "reply": false }),
            Some(c) if c.kind.direct() => json!({ "members": false, "rename": false, "topic": false, "reply_in_channel": false }),
            _ => json!({}),
        }
    }
}

impl Chan {
    fn of(c: &Value) -> Chan {
        let s = |k: &str| c[k].as_str().unwrap_or_default().to_string();
        let kind = kind_of(c);
        // The normalized one has lost its accents.
        let mut name = [s("name"), s("name_normalized")].into_iter().find(|n| !n.is_empty()).unwrap_or_default();
        if kind == Kind::Group {
            name = group_name(&name);
        }
        Chan { name, kind, user: s("user"), archived: c["is_archived"].as_bool() == Some(true), topic: c["topic"]["value"].as_str().unwrap_or_default().to_string(), latest: String::new(), read: s("last_read"), mentions: 0 }
    }
}

/// "mpdm-ana--bo--carl-1" as "ana, bo, carl", until its people's names are known.
fn group_name(raw: &str) -> String {
    match raw.strip_prefix("mpdm-") {
        Some(r) => r.rsplit_once('-').map(|(n, _)| n).unwrap_or(r).split("--").collect::<Vec<_>>().join(", "),
        None => raw.to_string(),
    }
}

impl Team {
    fn take_prefs(&mut self, prefs: &Value) {
        if let Some(l) = prefs["muted_channels"].as_str() {
            self.muted_before = l.split(',').filter(|c| !c.is_empty()).map(str::to_string).collect();
            self.muted = self.muted_before.clone();
        }
        let all = &prefs["all_notifications_prefs"];
        let Some(p) = all.as_str().and_then(|s| serde_json::from_str::<Value>(s).ok()).or_else(|| all.is_object().then(|| all.clone())) else { return };
        self.muted = self.muted_before.clone();
        self.all_by_default = p["global"]["global_desktop"].as_str() == Some("everything");
        self.all.clear();
        self.none.clear();
        for (id, c) in p["channels"].as_object().into_iter().flatten() {
            match c["desktop"].as_str() {
                Some("everything") => drop(self.all.insert(id.clone())),
                Some("nothing") => drop(self.none.insert(id.clone())),
                Some("mentions" | "mentions_dms") if self.all_by_default => drop(self.none.insert(format!("~{id}"))),
                _ => {}
            }
            match c["muted"].as_bool() {
                Some(true) => drop(self.muted.insert(id.clone())),
                Some(false) => drop(self.muted.remove(id)),
                None => {}
            }
        }
    }

    /// Whether every message of a channel is for the user.
    fn follows(&self, chan: &str) -> bool {
        !self.muted.contains(chan) && !self.none.contains(chan) && (self.all.contains(chan) || (self.all_by_default && !self.none.contains(&format!("~{chan}"))))
    }

    /// Whether a channel may notify.
    fn notifies(&self, chan: &str) -> bool {
        !self.muted.contains(chan) && !self.none.contains(chan)
    }
}

impl crate::accounts::Account for Sl {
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

fn thread_key(chan: &str, ts: &str) -> String {
    format!("{chan}/{ts}")
}

/// A short, stable name for a text (a bot that writes under several names).
fn hash8(s: &str) -> String {
    use sha1::{Digest, Sha1};
    Sha1::digest(s.as_bytes()).iter().take(4).map(|b| format!("{b:02x}")).collect()
}
