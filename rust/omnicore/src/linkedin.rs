//! LinkedIn messages, as linkedin.com's messaging page ("voyager-web") reads and sends them,
//! with the session of a login made in the app's web view (`li_at` and `JSESSIONID`).
//!
//! Our own client, written from a protocol description (lab/specs/linkedin-protocol.md):
//! - the inbox: GraphQL pages (`messengerConversations…`), then changes by sync token;
//! - live changes: one Server-Sent Events stream (`/realtime/connect`), kept alive by a
//!   heartbeat POST every minute, reconnected with growing waits;
//! - sending, edits, deletes, reactions, read marks and typing: Rest.li POSTs;
//! - photos and files: an upload slot, then the bytes, then a message naming the asset.
//!
//! Query IDs and the front-end version are in linkedin/config.rs (they change with LinkedIn's
//! releases and can be replaced by a setting).

pub mod api;
pub mod config;
pub mod content;
pub mod realtime;
pub mod rich;
pub mod types;
pub mod urn;

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use wreq::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};

use crate::engine::EngineError;
use crate::inbox::{Inbox, NewMessage, now_ms};
use api::{Jar, LiError};
use config::Config;
use types::{Collection, Conversation, Message, Participant};

pub const NET: &str = "linkedin";
/// The portal of a chat made here and not on LinkedIn yet ("new:<profile ID>,<profile ID>…"):
/// LinkedIn's web client too creates a chat with its first message.
pub const DRAFT: &str = "new:";
/// The login page; the session is ready once linkedin.com leaves it for the feed.
pub const LOGIN_URL: &str = "https://www.linkedin.com/login";
const BASE: &str = "https://www.linkedin.com";
const GRAPHQL: &str = "/voyager/api/voyagerMessagingGraphQL/graphql";
const CONVS: &str = "/voyager/api/voyagerMessagingDashMessengerConversations";
const MSGS: &str = "/voyager/api/voyagerMessagingDashMessengerMessages";
const PLAIN: &str = "text/plain;charset=UTF-8";
const JSON: &str = "application/json";
const NORMALIZED: &str = "application/vnd.linkedin.normalized+json+2.1";
/// The largest file sent (LinkedIn's own limit may be higher).
const MAX_UPLOAD: usize = 20 << 20;
/// Pages of 20 chats read by a full walk of the inbox.
const WALK_PAGES: usize = 25;
/// Without a byte for this long (LinkedIn's heartbeats come more often), the stream is dead.
const STREAM_SILENCE: Duration = Duration::from_secs(120);
/// Messages acknowledged, remembered so none is acknowledged twice.
const ACKED_KEEP: usize = 500;
/// Shared posts of messages older than this keep their link alone.
const PREVIEW_AGE_MS: i64 = 7 * 24 * 3600 * 1000;

type R<T> = Result<T, LiError>;

#[derive(Clone)]
struct Session {
    me: String,
    track: String,
    page: String,
}

#[derive(Default)]
struct Inner {
    jar: Jar,
    session: Option<Session>,
    cfg: Arc<Config>,
    running: bool,
    syncing: bool,
    /// The next catch-up reads the whole inbox (the realtime session had to change).
    walk_next: bool,
    error: String,
    acked: VecDeque<String>,
    /// The realtime session's ID, kept across reconnects unless LinkedIn refuses it.
    rt_session: String,
    last_hb_401: Option<Instant>,
}

/// One LinkedIn account.
#[derive(Clone)]
pub struct Li {
    inbox: Arc<Inbox>,
    /// The account's slot (several LinkedIn accounts: see accounts.rs).
    slot: u32,
    inner: Arc<Mutex<Inner>>,
    http: wreq::Client,
    /// For the realtime stream: no overall timeout.
    stream: wreq::Client,
    /// Bumped when the phone changes networks: the stream reconnects now.
    net: Arc<tokio::sync::watch::Sender<u64>>,
    /// Bumped when the account stops (disconnect, logout, session ended).
    stop: Arc<tokio::sync::watch::Sender<u64>>,
}

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    let _ = getrandom::getrandom(&mut b);
    b
}

/// A random UUID v4 (realtime session, origin tokens).
pub(crate) fn uuid4() -> String {
    let mut b = random_bytes::<16>();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// 16 random letters and digits (a send's tracking ID).
fn tracking_id() -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    random_bytes::<16>().iter().map(|b| A[*b as usize % A.len()] as char).collect()
}

/// A page instance of the messaging page with a new tracking ID.
fn new_page_instance() -> String {
    use base64::Engine as _;
    format!("urn:li:page:d_flagship3_messaging_conversation_detail;{}", base64::engine::general_purpose::STANDARD.encode(random_bytes::<16>()))
}

/// Emoji LinkedIn wants fully qualified: the ones shown as text unless U+FE0F follows.
fn qualify_emoji(e: &str) -> String {
    const TEXT_DEFAULT: &[char] = &[
        '\u{2764}', '\u{263A}', '\u{2639}', '\u{270C}', '\u{261D}', '\u{270D}', '\u{2665}', '\u{203C}', '\u{2049}', '\u{2714}', '\u{2716}',
        '\u{2600}', '\u{2601}', '\u{2602}', '\u{26A0}', '\u{2708}', '\u{260E}', '\u{2709}', '\u{2763}', '\u{2733}', '\u{2744}', '\u{2620}',
        '\u{2B06}', '\u{2B07}', '\u{27A1}', '\u{2B05}', '\u{2122}', '\u{00A9}', '\u{00AE}', '\u{2728}',
    ];
    let mut cs = e.chars();
    match (cs.next(), cs.next()) {
        (Some(c), None) if TEXT_DEFAULT.contains(&c) && c != '\u{2728}' => format!("{c}\u{FE0F}"),
        _ => e.to_string(),
    }
}

/// The mention spans of a text: each "@Name" (first free occurrence), offsets in code points,
/// as `attributes` of a message body.
fn mention_spans(text: &str, mentions: &[(String, String)]) -> Vec<Value> {
    let mut taken: Vec<(usize, usize)> = vec![];
    let mut out = vec![];
    for (name, profile) in mentions {
        if name.is_empty() || profile.is_empty() {
            continue;
        }
        let needle = format!("@{name}");
        let mut from = 0;
        while let Some(i) = text[from..].find(&needle) {
            let b = from + i;
            let start = text[..b].chars().count();
            let len = needle.chars().count();
            if taken.iter().all(|(s, l)| start + len <= *s || start >= s + l) {
                taken.push((start, len));
                out.push(json!({ "start": start, "length": len, "attributeKindUnion": { "entity": { "urn": urn::profile(profile) } } }));
                break;
            }
            from = b + needle.len();
        }
    }
    out
}

/// The portal of a chat made here with these people (in a fixed order).
pub fn draft_portal(ids: &[String]) -> String {
    let mut ids: Vec<&str> = ids.iter().map(String::as_str).filter(|i| !i.is_empty()).collect();
    ids.sort_unstable();
    ids.dedup();
    format!("{DRAFT}{}", ids.join(","))
}

/// The people of a chat made here, None for a chat on LinkedIn.
pub fn draft_ids(portal: &str) -> Option<Vec<String>> {
    let rest = portal.strip_prefix(DRAFT)?;
    Some(rest.split(',').filter(|i| !i.is_empty()).map(str::to_string).collect())
}

pub fn is_draft(portal: &str) -> bool {
    portal.starts_with(DRAFT)
}

/// The SDUI request of linkedin.com's "Block" button.
const BLOCK_REQUEST: &str = "com.linkedin.sdui.requests.trustReporting.block";

/// The body of a block: who blocks whom (numeric member IDs), the name the screen showed, and
/// a new workflow ID; the request names its arguments twice, as the web client does.
fn block_body(target: &str, own: &str, name: &str, workflow: &str) -> Value {
    let args = json!({
        "$type": "proto.sdui.actions.requests.RequestedArguments",
        "requestedStateKeys": [],
        "payload": {
            "blockeeMemberUrn": { "memberId": target },
            "blockerMemberUrn": { "memberId": own },
            "blockeeName": name,
            "buttonDisabledBinding": { "key": "blockButton", "namespace": "MemoryNamespace" },
            "loadingBinding": { "key": "reportPageLoadingSpinner", "namespace": "MemoryNamespace" },
            "blockScreenId": "com.linkedin.sdui.flagshipnav.trustreporting.BlockLanding",
            "workflowId": format!("BLOCKING_WORKFLOW_{workflow}"),
        },
        "requestMetadata": { "$type": "proto.sdui.common.RequestMetadata" },
    });
    let mut outer = args.clone();
    outer["states"] = json!([]);
    outer["screenId"] = json!("com.linkedin.sdui.flagshipnav.trustreporting.MemberBlockSubmission");
    outer["knownTemplateIds"] = json!([]);
    json!({
        "requestId": BLOCK_REQUEST,
        "states": [],
        "requestedArguments": outer,
        "serverRequest": { "requestId": BLOCK_REQUEST, "requestedArguments": args, "isApfcEnabled": false, "isStreaming": false, "rumPageKey": "" },
    })
}

/// A video as a message's part: played in the chat, not a file to download. LinkedIn makes
/// the streams and the thumbnail itself; the web client names the asset and the local copy it
/// played from (a `blob:` link), sizes left at 0.
fn video_union(asset: &str, mime: &str, size: i64) -> Value {
    json!({ "video": {
        "media": asset,
        "thumbnail": { "rootUrl": "", "artifacts": [ { "width": 0, "height": 0 } ] },
        "trackingId": asset,
        "progressiveStreams": [ {
            "bitRate": 0, "height": 0, "width": 0, "mediaType": mime, "size": size,
            "streamingLocations": [ { "url": format!("blob:https://www.linkedin.com/{}", uuid4()) } ],
        } ],
    } })
}

/// Pictures and files of LinkedIn's CDN (avatars are fetched from there).
pub fn is_cdn(url: &str) -> bool {
    crate::cdn::on(url, &["licdn.com"])
}

/// Media LinkedIn serves: its CDN, or linkedin.com itself (with the session's cookies). The
/// link is parsed as a URL, as the request will read it: text matching would let a `\\`, `?`
/// or `@` send the session's cookies to another host.
fn media_host(url: &str) -> Option<bool> {
    if crate::cdn::on(url, &["linkedin.com"]) {
        Some(true)
    } else if is_cdn(url) {
        Some(false)
    } else {
        None
    }
}

/// An inbox walk stopped by its page limit: where it was, and when it started (what is newer
/// is read from the top).
#[derive(serde::Serialize, serde::Deserialize)]
struct WalkRest {
    cursor: String,
    started: i64,
}

/// The next page of a walk: None at the inbox's end, or once a page reaches chats older than
/// `since`. An empty page with a new cursor isn't the end.
fn walk_next(convs: &[Conversation], next: Option<String>, since: i64, seen: &mut HashSet<String>) -> Option<String> {
    let oldest = convs.iter().map(|c| c.last_activity_at).filter(|t| *t > 0).min();
    if since > 0 && oldest.is_some_and(|o| o < since) {
        return None;
    }
    next.filter(|n| !n.is_empty() && seen.insert(n.clone()))
}

impl Li {
    pub fn new(inbox: Arc<Inbox>, slot: u32) -> Self {
        // Redirects are looked at, never followed (session ended, checkpoints).
        let browser = crate::client_id::peek_browser(&inbox, &crate::accounts::slot_key("li", slot, "browser"), crate::client_id::network_platform(NET));
        let http = crate::chrome_net::client(browser).redirect(wreq::redirect::Policy::none()).timeout(Duration::from_secs(40)).build().expect("http client");
        let stream = crate::chrome_net::client(browser).redirect(wreq::redirect::Policy::none()).connect_timeout(Duration::from_secs(20)).build().expect("http client");
        Self {
            inbox,
            slot,
            inner: Arc::new(Mutex::new(Inner::default())),
            http,
            stream,
            net: Arc::new(tokio::sync::watch::channel(0).0),
            stop: Arc::new(tokio::sync::watch::channel(0).0),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A setting of this account: "li.cookies" for the first one, "li#2.cookies" for slot 2.
    pub(crate) fn key(&self, name: &str) -> String {
        crate::accounts::slot_key("li", self.slot, name)
    }

    /// The browser linkedin.com is used in, kept with the account: the login page and every
    /// request name it.
    pub fn browser(&self) -> crate::client_id::Browser {
        crate::client_id::account_browser(&self.inbox, &self.key("browser"), crate::client_id::network_platform(NET))
    }

    pub fn paired(&self) -> bool {
        self.inbox.setting(&self.key("cookies")).is_some_and(|c| c.contains("li_at="))
    }

    /// The account's profile ID.
    pub fn me(&self) -> Option<String> {
        self.inbox.setting(&self.key("me")).filter(|s| !s.is_empty())
    }

    pub fn my_name(&self) -> String {
        self.inbox.setting(&self.key("name")).filter(|s| !s.is_empty()).unwrap_or_else(|| "LinkedIn".into())
    }

    pub fn bridge_state(&self) -> &'static str {
        let i = self.lock();
        if i.session.is_some() {
            "CONNECTED"
        } else if !i.error.is_empty() {
            if self.paired() { "TRANSIENT_DISCONNECT" } else { "BAD_CREDENTIALS" }
        } else if self.paired() {
            "CONNECTING"
        } else {
            "LOGGED_OUT"
        }
    }

    pub fn network_changed(&self) {
        self.net.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn changed(&self) {
        self.inbox.emit("bridge_state", "", "", NET, None);
        self.inbox.emit("accounts", "", "", NET, None);
    }

    fn cfg(&self) -> Arc<Config> {
        self.lock().cfg.clone()
    }

    fn my_id(&self) -> R<String> {
        self.lock().session.as_ref().map(|s| s.me.clone()).ok_or(LiError::LoggedOut)
    }

    // ---- Requests ----

    /// The headers of a call from the messaging page: the browser's, the session's cookies and
    /// CSRF token, and (once connected) the page's X-LI headers.
    fn headers(&self, accept: &str) -> R<HeaderMap> {
        let (jar, s) = {
            let i = self.lock();
            (i.jar.clone(), i.session.clone())
        };
        let csrf = jar.csrf().ok_or(LiError::LoggedOut)?;
        let mut h = self.browser().headers();
        let mut put = |k: &'static str, v: &str| {
            if let Ok(v) = HeaderValue::from_str(v) {
                h.insert(HeaderName::from_static(k), v);
            }
        };
        put("cookie", &jar.header());
        put("csrf-token", &csrf);
        put("accept", accept);
        put("sec-ch-prefers-color-scheme", "light");
        put("referer", "https://www.linkedin.com/messaging/");
        put("x-restli-protocol-version", "2.0.0");
        if let Some(s) = s {
            put("x-li-page-instance", &s.page);
            put("x-li-track", &s.track);
        }
        Ok(h)
    }

    /// Takes the cookies an answer sets; true when the session was ended by them.
    fn take_cookies(&self, headers: &HeaderMap) -> bool {
        let set: Vec<String> = headers.get_all(wreq::header::SET_COOKIE).iter().filter_map(|v| v.to_str().ok().map(str::to_string)).collect();
        if set.is_empty() {
            return false;
        }
        if api::kills_session(&set) {
            return true;
        }
        let (changed, header, live) = {
            let mut i = self.lock();
            let c = i.jar.update(&set);
            (c, i.jar.header(), i.session.is_some())
        };
        if changed && live {
            self.inbox.set_setting(&self.key("cookies"), &header);
        }
        false
    }

    /// Sends a request and reads its answer: Err for anything but success. `authed`: the call
    /// carried the CSRF token (a 401 then means the session is gone).
    async fn exec(&self, rb: wreq::RequestBuilder, authed: bool) -> R<Vec<u8>> {
        let resp = rb.send().await.map_err(|e| LiError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let killed = self.take_cookies(&headers);
        let body = crate::chrome_net::body_capped(resp, crate::chrome_net::MAX_MEDIA).await.map_err(LiError::Network)?;
        let set: Vec<String> = if killed { vec!["li_at=delete me".into()] } else { vec![] };
        let location = headers.get(wreq::header::LOCATION).and_then(|v| v.to_str().ok());
        let err = api::classify(status, location, &set, &String::from_utf8_lossy(&body[..body.len().min(2000)]), crate::client_id::retry_after(&headers), authed);
        match err {
            None => Ok(body),
            Some(e) => {
                if api::is_fatal(&e) {
                    self.ended(&e);
                }
                Err(e)
            }
        }
    }

    async fn get(&self, path: &str, accept: &str) -> R<Vec<u8>> {
        let rb = self.http.get(format!("{BASE}{path}")).headers(self.headers(accept)?);
        self.exec(rb, true).await
    }

    /// A POST with a JSON body sent as the web client sends it (text/plain).
    async fn post(&self, path: &str, body: &Value, accept: &str) -> R<Value> {
        let rb = self.http.post(format!("{BASE}{path}")).headers(self.headers(accept)?).header("content-type", PLAIN).header("origin", BASE).body(body.to_string());
        let b = self.exec(rb, true).await?;
        Ok(serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    /// A GraphQL read: its root field's collection. A 200 without it is the per-minute limit:
    /// tried again at the next minute (and 429/5xx after their waits).
    async fn graphql(&self, query_id: &str, vars: &str, root: &str) -> R<Collection> {
        let path = format!("{GRAPHQL}?queryId={query_id}&variables={vars}");
        let mut attempt = 0;
        loop {
            let res = async {
                let b = self.get(&path, "application/graphql").await?;
                let v: Value = serde_json::from_slice(&b).map_err(|e| LiError::Decode(e.to_string()))?;
                graphql_root(&v, root)
            }
            .await;
            match res {
                Ok(c) => return Ok(c),
                Err(e) => match api::retry_wait(&e, attempt, now_ms()) {
                    Some(w) if self.lock().session.is_some() => {
                        log::info!("linkedin {root}: {e}, again in {}s", w.as_secs());
                        tokio::time::sleep(w).await;
                        attempt += 1;
                    }
                    _ => return Err(e),
                },
            }
        }
    }

    // ---- Session ----

    /// Connects with the cookies of a linkedin.com login ("name=value; …"), or the saved ones.
    /// `track`: the X-LI-Track header the login page sent, when it was seen.
    pub async fn connect(&self, cookies: Option<String>, track: Option<String>) -> Result<(), EngineError> {
        let header = cookies.filter(|c| c.contains("li_at=")).or_else(|| self.inbox.setting(&self.key("cookies"))).unwrap_or_default();
        let jar = Jar::parse(&header);
        if !jar.complete() {
            return Err(EngineError::msg("not logged in to LinkedIn"));
        }
        let cfg = Config::with_override(self.inbox.setting(config::OVERRIDE_KEY).as_deref());
        if let Some(t) = track.as_ref().filter(|t| !t.is_empty()) {
            self.inbox.set_setting(&self.key("track"), t);
        }
        let track = cfg.track(self.inbox.setting(&self.key("track")).as_deref());
        let page = self.inbox.setting(&self.key("page")).filter(|p| p.starts_with("urn:li:page:")).unwrap_or_else(new_page_instance);
        {
            let mut i = self.lock();
            i.jar = jar;
            i.cfg = Arc::new(cfg);
        }
        let (me, name, pic) = match self.whoami().await {
            Ok(x) => x,
            Err(e) => {
                self.lock().error = e.to_string();
                self.changed();
                return Err(e.into());
            }
        };
        // Another account in this slot (the last one's session ended): its sync state isn't
        // this one's.
        if self.me().is_some_and(|before| before != me) {
            self.forget_sync();
        }
        let header = self.lock().jar.header();
        self.inbox.set_setting(&self.key("cookies"), &header);
        self.inbox.set_setting(&self.key("me"), &me);
        self.inbox.set_setting(&self.key("name"), &name);
        self.inbox.set_setting(&self.key("pic"), pic.as_deref().unwrap_or(""));
        self.inbox.set_setting(&self.key("page"), &page);
        let start = {
            let mut i = self.lock();
            i.session = Some(Session { me, track, page });
            i.error.clear();
            let start = !i.running;
            i.running = true;
            start
        };
        self.changed();
        if start {
            let me = self.clone();
            tokio::spawn(async move {
                me.catch_up().await;
                me.realtime().await;
                me.lock().running = false;
            });
        }
        Ok(())
    }

    /// Who the session is (`/voyager/api/me`): profile ID, name, picture.
    async fn whoami(&self) -> R<(String, String, Option<String>)> {
        let b = self.get("/voyager/api/me", JSON).await?;
        let v: Value = serde_json::from_slice(&b).map_err(|e| LiError::Decode(e.to_string()))?;
        types::parse_me(&v).ok_or(LiError::LoggedOut)
    }

    pub fn disconnect(&self) {
        self.lock().session = None;
        self.stop.send_modify(|v| *v = v.wrapping_add(1));
        self.changed();
    }

    /// Ends the session on LinkedIn (best effort) and forgets this account's settings.
    pub async fn logout(&self) {
        // Not connected in this run (turned off): the saved session is the one to end.
        let complete = self.lock().jar.complete();
        if !complete && let Some(saved) = self.inbox.setting(&self.key("cookies")) {
            self.lock().jar = Jar::parse(&saved);
        }
        let csrf = self.lock().jar.csrf();
        if let Some(csrf) = csrf {
            let h = self.headers("text/html").unwrap_or_default();
            let rb = self.http.get(format!("{BASE}/uas/logout?csrfToken={}", urn::enc(&csrf))).headers(h).timeout(Duration::from_secs(10));
            if let Err(e) = rb.send().await {
                log::info!("linkedin logout: {e}");
            }
        }
        self.forget_here();
    }

    /// Takes the session of a new login of this same account: its cookies, X-LI-Track, page
    /// instance and browser. What this account has synced stays (sync token, last inbox walk),
    /// so logging in again only catches up instead of reading the whole inbox again.
    pub fn adopt_session(&self, other: &Li) {
        for name in ["cookies", "track", "page", "browser"] {
            if let Some(v) = other.inbox.setting(&other.key(name)).filter(|v| !v.is_empty()) {
                self.inbox.set_setting(&self.key(name), &v);
            }
        }
        self.lock().error.clear();
    }

    /// Forgets where the inbox was synced to: the next catch-up reads it from the top.
    fn forget_sync(&self) {
        for name in ["sync", "walked", "walk_rest"] {
            self.inbox.set_setting(&self.key(name), "");
        }
    }

    /// Stops and forgets this account's settings here, nothing sent to LinkedIn (a second
    /// login of an account already here may share its session).
    pub fn forget_here(&self) {
        {
            let mut i = self.lock();
            i.session = None;
            i.jar = Jar::default();
        }
        self.stop.send_modify(|v| *v = v.wrapping_add(1));
        crate::accounts::forget_settings(&self.inbox, "li", self.slot, &["cookies", "me", "name", "pic", "track", "page", "sync", "walked", "walk_rest", "browser"], &["off"]);
        self.changed();
    }

    /// The session ended on LinkedIn's side (or wants a check in a browser).
    fn ended(&self, e: &LiError) {
        log::warn!("linkedin: {e}");
        {
            let mut i = self.lock();
            if i.session.is_none() && !i.error.is_empty() {
                return;
            }
            i.session = None;
            i.error = e.to_string();
        }
        if *e == LiError::LoggedOut {
            self.inbox.set_setting(&self.key("cookies"), "");
        }
        self.stop.send_modify(|v| *v = v.wrapping_add(1));
        self.changed();
    }

    // ---- The inbox ----

    fn room_of(&self, conv: &str) -> Option<String> {
        let login = self.me().unwrap_or_default();
        self.inbox
            .db()
            .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, login, conv], |r| r.get(0))
            .ok()
    }

    /// The chat holding a message (by its URN).
    fn room_of_message(&self, msg: &str) -> Option<String> {
        let login = self.me().unwrap_or_default();
        self.inbox
            .db()
            .query_row(
                "SELECT m.room_id FROM rs_message m JOIN room r ON r.room_id=m.room_id WHERE m.remote_id=? AND r.network=? AND r.login_id=?",
                rusqlite::params![msg, NET, login],
                |r| r.get(0),
            )
            .ok()
    }

    /// Reads the whole inbox, newest first, down to where the last walk stopped. A walk that
    /// reaches its page limit first keeps where it was (`walk_rest`), and the next one goes on
    /// from there: "walked" only moves once everything down to it was read.
    async fn walk(&self) -> R<usize> {
        let since: i64 = self.inbox.setting(&self.key("walked")).and_then(|s| s.parse().ok()).unwrap_or(0);
        let started = now_ms();
        let mut pages = WALK_PAGES;
        let mut total = 0;
        let rest = self.inbox.setting(&self.key("walk_rest")).and_then(|s| serde_json::from_str::<WalkRest>(&s).ok()).filter(|r| !r.cursor.is_empty());
        // What came since the unfinished walk first, then the part it left.
        let mut left = self.walk_down(None, rest.as_ref().map_or(since, |r| r.started), &mut pages, &mut total).await?;
        if left.is_none() && let Some(r) = rest {
            left = match self.walk_down(Some(r.cursor), since, &mut pages, &mut total).await {
                // A cursor LinkedIn no longer takes: from the top, down to "walked".
                Err(LiError::BadRequest(_)) => self.walk_down(None, since, &mut pages, &mut total).await?,
                r => r?,
            };
        }
        let rest = left.map(|cursor| serde_json::to_string(&WalkRest { cursor, started }).unwrap_or_default());
        if rest.is_none() {
            self.inbox.set_setting(&self.key("walked"), &started.to_string());
        }
        log::info!("linkedin: {total} chats read{}", if rest.is_some() { ", more next time" } else { "" });
        self.inbox.set_setting(&self.key("walk_rest"), &rest.unwrap_or_default());
        Ok(total)
    }

    /// Pages of the inbox from `cursor` (None: the top) down to the chats last active before
    /// `since` (0: all). The cursor left when `pages` runs out first, None once done.
    async fn walk_down(&self, mut cursor: Option<String>, since: i64, pages: &mut usize, total: &mut usize) -> R<Option<String>> {
        let me = self.my_id()?;
        let cfg = self.cfg();
        let mut seen = HashSet::new();
        while *pages > 0 {
            *pages -= 1;
            let vars = urn::record(&[
                ("mailboxUrn", urn::enc(&urn::mailbox(&me))),
                ("count", "20".into()),
                ("query", "(predicateUnions:List((conversationCategoryPredicate:(category:PRIMARY_INBOX))))".into()),
                ("nextCursor", cursor.as_deref().map(urn::enc).unwrap_or_default()),
            ]);
            let c = self.graphql(&cfg.q_conversations, &vars, "messengerConversationsByCategoryQuery").await?;
            let convs: Vec<Conversation> = c.parse();
            *total += convs.len();
            for conv in &convs {
                self.apply_conversation(conv, false);
            }
            cursor = walk_next(&convs, c.meta_str("nextCursor"), since, &mut seen);
            if cursor.is_none() {
                return Ok(None);
            }
            // Paced like a person scrolling, not a burst.
            tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(1500), 0.3)).await;
        }
        Ok(cursor.or_else(|| Some(String::new())))
    }

    /// The changes since the saved sync token (the first call gives a recent part and a token).
    async fn sync(&self) -> R<usize> {
        let me = self.my_id()?;
        let cfg = self.cfg();
        let token = self.inbox.setting(&self.key("sync")).filter(|t| !t.is_empty());
        let mailbox = urn::enc(&urn::mailbox(&me));
        let (q, vars) = match &token {
            Some(t) => (&cfg.q_sync, urn::record(&[("mailboxUrn", mailbox), ("syncToken", urn::enc(t))])),
            None => (&cfg.q_sync_first, urn::record(&[("mailboxUrn", mailbox)])),
        };
        let c = self.graphql(q, &vars, "messengerConversationsBySyncToken").await?;
        let convs: Vec<Conversation> = c.parse();
        // A catch-up after a gap: what came meanwhile is new (and notifies).
        let live = token.is_some();
        for conv in &convs {
            self.apply_conversation(conv, live);
        }
        for d in c.metadata.get("deletedUrns").and_then(Value::as_array).into_iter().flatten() {
            if let Some(conv) = d.pointer("/conversation/entityUrn").and_then(Value::as_str) {
                self.conversation_deleted(conv);
            }
        }
        if let Some(t) = c.meta_str("newSyncToken") {
            self.inbox.set_setting(&self.key("sync"), &t);
        }
        Ok(convs.len())
    }

    /// Brings the inbox up to date: the whole of it the first time (or after the realtime
    /// session changed), else the changes by sync token. One at a time.
    async fn catch_up(&self) {
        {
            let mut i = self.lock();
            if i.syncing || i.session.is_none() {
                return;
            }
            i.syncing = true;
        }
        let walk = std::mem::take(&mut self.lock().walk_next)
            || self.inbox.setting(&self.key("walked")).is_none_or(|w| w.is_empty())
            || self.inbox.setting(&self.key("walk_rest")).is_some_and(|r| !r.is_empty());
        let mut res = if walk { self.walk().await.map(|_| 0) } else { Ok(0) };
        if res.is_ok() {
            res = match self.sync().await {
                // A token LinkedIn no longer takes: read the inbox again from the top.
                Err(LiError::BadRequest(_)) => {
                    self.inbox.set_setting(&self.key("sync"), "");
                    match self.walk().await {
                        Ok(_) => self.sync().await,
                        Err(e) => Err(e),
                    }
                }
                r => r,
            };
        }
        if let Err(e) = res {
            log::warn!("linkedin sync: {e}");
        }
        self.lock().syncing = false;
    }

    fn catch_up_later(&self) {
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move { me.catch_up().await });
    }

    fn conversation_deleted(&self, conv: &str) {
        if let Some(room) = self.room_of(conv) {
            self.inbox.forget_room(&room);
            self.inbox.emit("room", &room, "", NET, None);
        }
    }

    /// Writes a conversation (and the messages it carries) to the inbox; its room.
    fn apply_conversation(&self, c: &Conversation, live: bool) -> Option<String> {
        let me = self.me()?;
        if c.entity_urn.is_empty() || c.has_category("SPAM") {
            return None;
        }
        // Another account's mailbox (a conversation URN names its owner).
        if urn::owner_of(&c.entity_urn).is_some_and(|o| o != me) {
            return None;
        }
        let people = &c.conversation_participants;
        // Left or removed: not the user's any more (kept here as it was).
        if !people.is_empty() && !people.iter().any(|p| p.id() == me) {
            return None;
        }
        let others: Vec<&Participant> = people.iter().filter(|p| p.id() != me).collect();
        let dm = match c.group_chat {
            Some(group) => !group,
            // Not said: as the chat is known here.
            None => self
                .room_of(&c.entity_urn)
                .and_then(|r| self.inbox.db().query_row("SELECT is_dm FROM room WHERE room_id=?", [&r], |r| r.get::<_, bool>(0)).ok())
                .unwrap_or(others.len() < 2),
        };
        let title = c.title.clone().unwrap_or_default().trim().to_string();
        let name = if !title.is_empty() {
            title
        } else if dm {
            others.first().map(|p| p.name()).unwrap_or_default()
        } else {
            others.iter().take(3).map(|p| p.name()).filter(|n| !n.is_empty()).collect::<Vec<_>>().join(", ")
        };
        // A chat made here, now on LinkedIn: its room becomes this conversation's.
        if self.room_of(&c.entity_urn).is_none() {
            let ids: Vec<String> = others.iter().map(|p| p.id()).collect();
            let _ = self.inbox.db().execute(
                "UPDATE room SET portal_id=? WHERE network=? AND login_id=? AND portal_id=?",
                rusqlite::params![c.entity_urn, NET, me, draft_portal(&ids)],
            );
        }
        let (room, _) = self.inbox.room_for(NET, &me, &c.entity_urn, dm, &name);
        if dm && let Some(pic) = others.first().and_then(|p| p.picture()) {
            self.inbox.set_room_field(&room, "avatar", &pic);
        }
        for p in &others {
            let user = Inbox::user_id(NET, &p.id());
            let (n, pic) = (p.name(), p.picture().unwrap_or_default());
            self.inbox.set_member(&room, &user, &n, &pic);
            self.inbox.set_profile(&user, &n, &pic);
        }
        // A group's list is complete: whoever isn't in it any more left or was removed.
        if !dm && !people.is_empty() {
            self.sync_members(&room, &others);
        }
        let mut msgs = c.messages();
        msgs.sort_by_key(|m| m.delivered_at);
        // A message request: the other side wrote and the user hasn't answered.
        match c.state.as_deref() {
            Some("PENDING") => {
                let answered = msgs.iter().any(|m| m.sender_id() == me);
                // With connections only: nothing to accept.
                let connections = !others.is_empty() && others.iter().all(|p| p.connection() == Some(true));
                self.inbox.set_request(&room, !answered && !connections);
            }
            Some("ACCEPTED") => self.inbox.set_request(&room, false),
            _ => {}
        }
        // Starred (pinned here) and archived there, as the conversation's categories say, and
        // muted there or not (LinkedIn's mute has no end: muted for good). As a list: only what
        // changed there since is applied, so a mute with an end set here stays.
        self.inbox.chat_state_from_network(
            &room,
            &crate::inbox::NetChatState {
                pinned: c.categories.is_some().then(|| c.has_category("STARRED")),
                archived: c.categories.is_some().then(|| c.has_category("ARCHIVE")),
                muted_until: mute_of(c.notification_status.as_deref()),
                ..Default::default()
            },
            false,
        );
        // What LinkedIn turned off in this chat (edits, reactions…): the chat's menus follow.
        if let Some(off) = &c.disabled_features {
            let off: Vec<&str> = off.iter().map(|f| f.disabled_feature.as_str()).collect();
            let k = self.key(&format!("off.{}", c.entity_urn));
            let off = serde_json::to_string(&off).unwrap_or_default();
            if self.inbox.setting(&k).as_deref() != Some(off.as_str()) {
                self.inbox.set_setting(&k, &off);
            }
        }
        for m in &msgs {
            self.apply_message(&room, m, live);
        }
        match c.read {
            Some(true) => {
                self.inbox.read_elsewhere(&room, c.last_read_at.max(c.last_activity_at), true);
            }
            // Unread on LinkedIn: unread here too (history doesn't count by itself).
            Some(false) if !live => {
                let n = self
                    .inbox
                    .db()
                    .execute("UPDATE room SET unread=MAX(unread, 1) WHERE room_id=? AND read_upto_ts < ?", rusqlite::params![room, c.last_activity_at])
                    .unwrap_or(0);
                if n > 0 {
                    self.inbox.emit("room", &room, "", NET, None);
                }
            }
            _ => {}
        }
        self.inbox.emit("room", &room, "", NET, None);
        Some(room)
    }

    /// Brings a group's members in line with LinkedIn's full list of the others in it: gone
    /// ones leave, ones added back join again.
    fn sync_members(&self, room: &str, others: &[&Participant]) {
        let present: HashSet<String> = others.iter().map(|p| Inbox::user_id(NET, &p.id())).collect();
        let db = self.inbox.db();
        let current: Vec<(String, String)> = db
            .prepare("SELECT user_id, membership FROM member WHERE room_id=? AND user_id<>?")
            .and_then(|mut st| st.query_map(rusqlite::params![room, crate::inbox::ME], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
            .unwrap_or_default();
        for (user, membership) in current {
            let want = if present.contains(&user) { "join" } else { "leave" };
            if membership != want {
                let _ = db.execute("UPDATE member SET membership=? WHERE room_id=? AND user_id=?", rusqlite::params![want, room, user]);
            }
        }
    }

    /// Writes one message: new, edited, taken back; its reactions.
    fn apply_message(&self, room: &str, m: &Message, live: bool) {
        let Some(me) = self.me() else { return };
        let id = m.entity_urn.as_str();
        if id.is_empty() {
            return;
        }
        let sender = m.sender_id();
        let mine = !sender.is_empty() && sender == me;
        let ts = if m.delivered_at > 0 { m.delivered_at } else { now_ms() };
        if m.format() == "RECALLED" {
            self.inbox.redact(room, id);
            for n in 1..10 {
                let extra = format!("{id}/{n}");
                if self.inbox.event_of(room, &extra).is_none() {
                    break;
                }
                self.inbox.redact(room, &extra);
            }
            return;
        }
        let Some(shown) = content::shown(m) else { return };
        if self.inbox.event_of(room, id).is_some() {
            if m.format() == "EDITED" {
                if shown.media.is_empty() {
                    self.inbox.edit(room, id, content::text_content(&shown), now_ms());
                    self.preview_later(room, id, &shown, ts);
                } else {
                    self.inbox.edit_caption(room, id, &shown.text, now_ms());
                }
            }
            self.apply_summaries(room, id, m, ts);
            return;
        }
        if !mine && let Some(p) = &m.sender {
            let user = Inbox::user_id(NET, &sender);
            let (n, pic) = (p.name(), p.picture().unwrap_or_default());
            self.inbox.set_member(room, &user, &n, &pic);
        }
        // Our own, sent from here, come back before the send's answer.
        if mine && shown.media.is_empty() && self.inbox.adopt_pending(room, id, &shown.text) {
            self.apply_summaries(room, id, m, ts);
            return;
        }
        let reply = shown.reply_to.as_deref().and_then(|r| self.inbox.event_of(room, r));
        let parts = self.contents(room, m, &shown);
        for (i, (remote, mut c)) in parts.into_iter().enumerate() {
            if i == 0 && let Some(ev) = &reply {
                c["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
            }
            self.inbox.add_message(NET, NewMessage { room, remote_id: &remote, remote_sender: if mine { "" } else { &sender }, mine, ts, content: c, status: "sent", live: live && i == 0 });
        }
        self.preview_later(room, id, &shown, ts);
        self.apply_summaries(room, id, m, ts);
        if live && !mine {
            self.ack(id);
        }
    }

    /// Reads the preview of a feed post shared in a text message, then adds it to the message
    /// (its link shows meanwhile). One at a time, and only for recent messages: a first sync
    /// must not ask LinkedIn for every post ever shared.
    fn preview_later(&self, room: &str, id: &str, s: &content::Shown, ts: i64) {
        static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let Some(update) = s.shared.clone().filter(|_| s.media.is_empty() && now_ms() - ts < PREVIEW_AGE_MS) else { return };
        let Some(link) = urn::feed_link(&update) else { return };
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let (me, room, id) = (self.clone(), room.to_string(), id.to_string());
        tokio::spawn(async move {
            let _one = ONE.lock().await;
            match me.feed_preview(&update, &link).await {
                Ok(Some(p)) => me.inbox.update_content(&room, &id, |c| {
                    c["com.beeper.linkpreviews"] = json!([p]);
                    true
                }),
                Ok(None) => {}
                Err(e) => log::info!("linkedin shared post: {e}"),
            }
        });
    }

    async fn feed_preview(&self, update: &str, link: &str) -> R<Option<Value>> {
        let path = format!("/voyager/api/graphql?queryId={}&variables={}", self.cfg().q_feed_update, urn::record(&[("updateUrn", urn::enc(update))]));
        let b = self.get(&path, NORMALIZED).await?;
        let v: Value = serde_json::from_slice(&b).map_err(|e| LiError::Decode(e.to_string()))?;
        Ok(content::feed_preview(&v, update, link))
    }

    /// The contents a message shows as: the first with its text (as caption), then one more
    /// per extra attachment (`<urn>/<n>`).
    fn contents(&self, room: &str, m: &Message, s: &content::Shown) -> Vec<(String, Value)> {
        if s.media.is_empty() {
            return vec![(m.entity_urn.clone(), content::text_content(s))];
        }
        s.media
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let remote = if i == 0 { m.entity_urn.clone() } else { format!("{}/{i}", m.entity_urn) };
                (remote, self.media_content(room, m, p, if i == 0 { &s.text } else { "" }))
            })
            .collect()
    }

    fn media_content(&self, room: &str, m: &Message, p: &content::MediaPart, caption: &str) -> Value {
        let source = json!({
            "type": "li", "url": p.url, "conv": m.conv_urn(), "msg": m.entity_urn, "at": m.delivered_at, "idx": p.index,
            "mime": p.mime, "name": p.name,
        });
        let uri = self.inbox.media_later(room, &source);
        let mut info = json!({ "mimetype": p.mime });
        if p.size > 0 {
            info["size"] = json!(p.size);
        }
        if p.w > 0 && p.h > 0 {
            info["w"] = json!(p.w);
            info["h"] = json!(p.h);
        }
        if p.duration > 0 {
            info["duration"] = json!(p.duration);
        }
        let mut c = json!({ "msgtype": p.msgtype, "url": uri, "info": info });
        if !p.name.is_empty() {
            c["filename"] = json!(p.name);
        }
        if p.voice {
            c["org.matrix.msc3245.voice"] = json!({});
            c["org.matrix.msc1767.audio"] = json!({ "duration": p.duration });
        }
        crate::inbox::set_caption(&mut c, caption);
        if p.voice && caption.is_empty() {
            c["body"] = json!("Voice message");
        }
        c
    }

    /// A message's reactions as LinkedIn counts them (who reacted is a separate, costly read).
    fn apply_summaries(&self, room: &str, id: &str, m: &Message, ts: i64) {
        // Not in this answer: nothing said about them, the ones here stay.
        let Some(summaries) = &m.reaction_summaries else { return };
        if summaries.is_empty() && self.inbox.event_of(room, id).is_none() {
            return;
        }
        let counts: Vec<(String, i64, bool)> = summaries.iter().filter(|r| !r.emoji.is_empty()).map(|r| (r.emoji.clone(), r.count, r.viewer_reacted)).collect();
        self.inbox.reaction_counts(NET, room, id, &counts, ts);
    }

    /// Tells LinkedIn a message came in over the realtime channel (once per message).
    fn ack(&self, msg: &str) {
        {
            let mut i = self.lock();
            if i.acked.iter().any(|a| a == msg) {
                return;
            }
            i.acked.push_back(msg.to_string());
            while i.acked.len() > ACKED_KEEP {
                i.acked.pop_front();
            }
        }
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let (me, msg) = (self.clone(), msg.to_string());
        tokio::spawn(async move {
            let body = json!({ "messageUrns": [msg], "clientId": "voyager-web", "deliveryMechanism": "REALTIME", "clientConsumedAt": now_ms() });
            if let Err(e) = me.post("/voyager/api/voyagerMessagingDashMessengerMessageDeliveryAcknowledgements?action=sendDeliveryAcknowledgement", &body, JSON).await {
                log::info!("linkedin delivery ack: {e}");
            }
        });
    }

    /// What the chat allows, from what LinkedIn turned off in it.
    pub fn room_caps(&self, conv: &str) -> Value {
        let off: Vec<String> = self.inbox.setting(&self.key(&format!("off.{conv}"))).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let mut caps = serde_json::Map::new();
        // Adding and removing are one "members" here: adding, the main use, decides.
        for (feature, cap) in [
            ("REACTIONS", "react"), ("EDIT_MESSAGE", "edit"), ("DELETE_MESSAGE", "unsend"), ("REPLY_TO_MESSAGE", "reply"), ("SEND_VOICE_MESSAGE", "send_voice"),
            ("ADD_PARTICIPANT", "members"), ("RENAMED_CONVERSATION", "rename"),
        ] {
            if off.iter().any(|o| o == feature) {
                caps.insert(cap.to_string(), json!(false));
            }
        }
        Value::Object(caps)
    }

    // ---- History ----

    /// Scrolled up to the oldest message here: the page before it, in the background (one at
    /// a time per chat).
    pub fn want_older(&self, room: &str, conv: &str) {
        if is_draft(conv) {
            return;
        }
        static BUSY: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
        let busy = BUSY.get_or_init(Default::default);
        if self.inbox.setting(&format!("li.older.{room}")).is_some_and(|c| c.is_empty()) || !busy.lock().unwrap_or_else(|e| e.into_inner()).insert(room.to_string()) {
            return;
        }
        let (me, room, conv) = (self.clone(), room.to_string(), conv.to_string());
        tokio::spawn(async move {
            // Pages with nothing to show are gone through, a few at a time.
            for _ in 0..5 {
                match me.load_older(&room, &conv).await {
                    Ok(0) if me.inbox.setting(&format!("li.older.{room}")).is_some_and(|c| !c.is_empty()) => {}
                    Ok(_) => break,
                    Err(e) => {
                        log::warn!("linkedin older messages: {e}");
                        break;
                    }
                }
            }
            busy.lock().unwrap_or_else(|e| e.into_inner()).remove(&room);
        });
    }

    /// Messages of a chat before a time (`countBefore` of them).
    async fn messages_before(&self, conv: &str, at: i64, count: u32) -> R<Collection> {
        let cfg = self.cfg();
        let vars = urn::record(&[("deliveredAt", at.to_string()), ("conversationUrn", urn::enc(conv)), ("countBefore", count.to_string()), ("countAfter", "0".into())]);
        self.graphql(&cfg.q_messages_anchor, &vars, "messengerMessagesByAnchorTimestamp").await
    }

    /// One page (20) of the messages before the oldest one here; how many came.
    async fn load_older(&self, room: &str, conv: &str) -> R<usize> {
        let key = format!("li.older.{room}");
        let cursor = self.inbox.setting(&key).filter(|c| !c.is_empty());
        let c = match &cursor {
            Some(cur) => {
                let cfg = self.cfg();
                let vars = urn::record(&[("conversationUrn", urn::enc(conv)), ("count", "20".into()), ("prevCursor", urn::enc(cur))]);
                self.graphql(&cfg.q_messages_cursor, &vars, "messengerMessagesByConversation").await?
            }
            None => {
                let oldest: i64 = self
                    .inbox
                    .db()
                    .query_row("SELECT COALESCE(MIN(ts), 0) FROM event WHERE room_id=? AND state_key IS NULL", [room], |r| r.get(0))
                    .unwrap_or(0);
                self.messages_before(conv, if oldest > 0 { oldest } else { now_ms() }, 20).await?
            }
        };
        let mut msgs: Vec<Message> = c.parse();
        msgs.sort_by_key(|m| m.delivered_at);
        for m in &msgs {
            self.apply_message(room, m, false);
        }
        // Tombstones only can still lead further: kept going while the cursor moves.
        match c.meta_str("prevCursor") {
            Some(next) if cursor.as_deref() != Some(next.as_str()) => self.inbox.set_setting(&key, &next),
            _ => self.inbox.set_setting(&key, ""),
        }
        self.inbox.emit("room", room, "", NET, None);
        Ok(msgs.len())
    }

    // ---- Realtime ----

    /// The realtime channel, for as long as the account is connected: reconnected with growing
    /// waits, at once when the phone's network changes.
    async fn realtime(&self) {
        let mut net = self.net.subscribe();
        let mut failures = 0u32;
        loop {
            if self.lock().session.is_none() {
                break;
            }
            let started = Instant::now();
            let end = self.stream_once().await;
            if started.elapsed() >= Duration::from_secs(60) {
                failures = 0;
            }
            let wait = match end {
                StreamEnd::Stopped => break,
                StreamEnd::LoggedOut(e) => {
                    self.ended(&e);
                    break;
                }
                StreamEnd::NewSession => {
                    // A new realtime session: what it missed is read by a full walk.
                    let mut i = self.lock();
                    i.rt_session.clear();
                    i.walk_next = true;
                    Duration::from_secs(1)
                }
                StreamEnd::Closed => {
                    if failures == 0 {
                        crate::client_id::jitter(Duration::from_secs(2), 0.5)
                    } else {
                        realtime::reconnect_wait(failures)
                    }
                }
                StreamEnd::Failed(e) => {
                    log::info!("linkedin realtime: {e}");
                    failures += 1;
                    if e == LiError::Blocked { Duration::from_secs(600) } else { realtime::reconnect_wait(failures) }
                }
            };
            if crate::client_id::wait_or_network(&mut net, wait).await {
                failures = 0;
            }
        }
    }

    fn stream_headers(&self, session: &str) -> R<HeaderMap> {
        let cfg = self.cfg();
        let mut h = self.headers("text/event-stream")?;
        for (k, v) in [
            ("x-li-accept", NORMALIZED.to_string()),
            ("x-li-query-accept", "application/graphql".into()),
            ("x-li-recipe-accept", NORMALIZED.into()),
            ("x-li-query-map", cfg.query_map()),
            ("x-li-recipe-map", cfg.recipe_map()),
            ("x-li-realtime-session", session.to_string()),
            ("priority", "u=1, i".into()),
            ("sec-fetch-dest", "empty".into()),
            ("sec-fetch-mode", "cors".into()),
            ("sec-fetch-site", "same-origin".into()),
        ] {
            if let Ok(v) = HeaderValue::from_str(&v) {
                h.insert(HeaderName::from_static(k), v);
            }
        }
        Ok(h)
    }

    /// One realtime stream, from connect to its end.
    async fn stream_once(&self) -> StreamEnd {
        let mut stop = self.stop.subscribe();
        let session = {
            let mut i = self.lock();
            if i.rt_session.is_empty() {
                i.rt_session = uuid4();
            }
            i.rt_session.clone()
        };
        let h = match self.stream_headers(&session) {
            Ok(h) => h,
            Err(e) => return StreamEnd::LoggedOut(e),
        };
        let resp = tokio::select! {
            r = self.stream.get(format!("{BASE}/realtime/connect?rc=1")).headers(h).send() => r,
            _ = stop.changed() => return StreamEnd::Stopped,
        };
        let resp = match resp {
            Ok(r) => r,
            Err(e) => return StreamEnd::Failed(LiError::Network(e.to_string())),
        };
        if self.take_cookies(resp.headers()) {
            return StreamEnd::LoggedOut(LiError::LoggedOut);
        }
        let status = resp.status().as_u16();
        match status {
            200 => {}
            400 => return StreamEnd::NewSession,
            401 => return StreamEnd::LoggedOut(LiError::LoggedOut),
            300..=399 => {
                let to = resp.headers().get(wreq::header::LOCATION).and_then(|v| v.to_str().ok()).unwrap_or("");
                return StreamEnd::LoggedOut(if to.contains("/checkpoint") || to.contains("/authwall") { LiError::Checkpoint } else { LiError::LoggedOut });
            }
            999 => return StreamEnd::Failed(LiError::Blocked),
            429 => return StreamEnd::Failed(LiError::RateLimited(None)),
            s => return StreamEnd::Failed(LiError::Server(s)),
        }
        log::info!("linkedin realtime: connected");
        let mut body = std::pin::pin!(resp.bytes_stream());
        let mut lines = realtime::Lines::default();
        let mut beat = tokio::time::interval(Duration::from_secs(60));
        beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut first = true;
        loop {
            tokio::select! {
                chunk = tokio::time::timeout(STREAM_SILENCE, futures_util::StreamExt::next(&mut body)) => match chunk {
                    Err(_) => return StreamEnd::Closed,
                    Ok(Some(Err(e))) => return StreamEnd::Failed(LiError::Network(e.to_string())),
                    Ok(None) => return StreamEnd::Closed,
                    Ok(Some(Ok(b))) => {
                        for line in lines.push(&b) {
                            self.on_line(&line);
                        }
                    }
                },
                _ = beat.tick() => match self.heartbeat(&session, first).await {
                    Ok(()) => first = false,
                    // Refused: a new realtime session; a second refusal within 5 minutes
                    // means the login itself is gone.
                    Err(LiError::NotFound) => {
                        let again = self.lock().last_hb_401.is_some_and(|t| t.elapsed() < Duration::from_secs(300));
                        self.lock().last_hb_401 = Some(Instant::now());
                        return if again { StreamEnd::LoggedOut(LiError::LoggedOut) } else { StreamEnd::NewSession };
                    }
                    Err(e) if api::is_fatal(&e) => return StreamEnd::LoggedOut(e),
                    Err(e) => return StreamEnd::Failed(e),
                },
                _ = stop.changed() => return StreamEnd::Stopped,
            }
        }
    }

    /// The client heartbeat (every minute while the stream is open). A 401 comes back as
    /// NotFound (it ends the realtime session, not necessarily the login).
    async fn heartbeat(&self, session: &str, first: bool) -> R<()> {
        let (me, track) = {
            let i = self.lock();
            let s = i.session.as_ref().ok_or(LiError::LoggedOut)?;
            (s.me.clone(), s.track.clone())
        };
        let mp = config::mp_version_of(&track).unwrap_or_else(|| self.cfg().mp_version.clone());
        let body = json!({
            "isFirstHeartbeat": first, "isLastHeartbeat": false, "realtimeSessionId": session,
            "mpName": "voyager-web", "mpVersion": mp, "clientId": "voyager-web",
            "actorUrn": urn::profile(&me), "contextUrns": [urn::profile(&me)],
        });
        let rb = self
            .http
            .post(format!("{BASE}/realtime/realtimeFrontendClientConnectivityTracking?action=sendHeartbeat"))
            .headers(self.headers("*/*")?)
            .header("content-type", PLAIN)
            .header("origin", BASE)
            .header("priority", "u=1, i")
            .body(body.to_string());
        self.exec(rb, false).await.map(|_| ())
    }

    fn on_line(&self, line: &str) {
        match realtime::parse_line(line) {
            // Opened (again): what came meanwhile is read by sync token.
            Some(realtime::Frame::Connected(_)) => self.catch_up_later(),
            Some(realtime::Frame::Event(ev)) => self.on_update(realtime::route(&ev), ev.left_server_at),
            Some(realtime::Frame::Other(k)) => log::info!("linkedin realtime: {k}"),
            Some(realtime::Frame::Heartbeat) | None => {}
        }
    }

    fn on_update(&self, u: realtime::Update, at: i64) {
        use realtime::Update;
        let me = self.me().unwrap_or_default();
        match u {
            Update::Message(m) => {
                let conv = m.conv_urn();
                let room = self.room_of(&conv).or_else(|| m.conversation.as_ref().and_then(|c| self.apply_conversation(c, true)));
                match room {
                    Some(room) => {
                        self.apply_message(&room, &m, true);
                        self.inbox.emit("room", &room, "", NET, None);
                    }
                    // A chat not known yet: read by sync token (the message with it).
                    None => self.catch_up_later(),
                }
            }
            Update::Conversation(c) => {
                if self.room_of(&c.entity_urn).is_none() {
                    self.catch_up_later();
                }
                self.apply_conversation(&c, true);
            }
            Update::Refetch => self.catch_up_later(),
            Update::Deleted(conv) => self.conversation_deleted(&conv),
            Update::Typing { conv, who } => {
                if who.id() != me && let Some(room) = self.room_of(&conv) {
                    self.inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": Inbox::user_id(NET, &who.id()), "timeout_ms": 10_000, "type": "text" })));
                }
            }
            Update::Seen { message, who, at: seen } => {
                let Some(room) = self.room_of_message(&message) else { return };
                if who.id() == me {
                    self.inbox.read_elsewhere_upto(&room, seen);
                } else {
                    self.inbox.receipt(NET, &room, &who.id(), &message, seen);
                    self.inbox.note_receipt(NET, &room, &who.id(), &message, "read", seen);
                    if self.inbox.author_of(&room, &message) == Some(None) {
                        self.inbox.set_status(&room, &message, "read");
                    }
                }
            }
            Update::Reaction { message, actor, emoji, added, .. } => {
                let Some(room) = self.room_of_message(&message) else { return };
                let who = actor.id();
                self.inbox.react_emoji(NET, &room, &message, &who, who == me, &emoji, added, if at > 0 { at } else { now_ms() });
            }
            Update::Ignore => {}
        }
    }

    // ---- Sending ----

    /// The quoted part of a reply: the message answered, as stored here.
    fn reply_union(&self, room: &str, remote: &str) -> Option<Value> {
        // An extra attachment ("<urn>/<n>") answers as its message.
        let remote = match remote.rfind(")/") {
            Some(i) => &remote[..=i],
            None => remote,
        };
        let me = self.me()?;
        let (ts, content, sender, mine): (i64, String, String, bool) = self
            .inbox
            .db()
            .query_row(
                "SELECT e.ts, e.content, m.remote_sender, e.sender=? FROM rs_message m JOIN event e ON e.event_id=m.event_id WHERE m.room_id=? AND m.remote_id=?",
                rusqlite::params![crate::inbox::ME, room, remote],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok()?;
        let body = serde_json::from_str::<Value>(&content).ok().and_then(|c| c["body"].as_str().map(str::to_string)).unwrap_or_default();
        let who = if mine || sender.is_empty() { me } else { sender };
        Some(json!({ "repliedMessageContent": {
            "originalSenderUrn": urn::participant(&who), "originalSendAt": ts, "originalMessageUrn": remote,
            "messageBody": { "text": body },
        }}))
    }

    /// Sends a message (text, attachments, a reply) to a chat; its URN. Answering a message
    /// request accepts it.
    async fn create_message(&self, room: &str, conv: &str, text: &str, mentions: &[(String, String)], mut unions: Vec<Value>, reply: Option<&str>) -> R<String> {
        let me = self.my_id()?;
        if let Some(r) = reply.and_then(|r| self.reply_union(room, r)) {
            unions.insert(0, r);
        }
        let mut body = json!({
            "message": {
                "body": { "text": text, "attributes": mention_spans(text, mentions) },
                "renderContentUnions": unions,
                "conversationUrn": conv,
                "originToken": uuid4(),
            },
            "mailboxUrn": urn::mailbox(&me),
            "trackingId": tracking_id(),
            "dedupeByClientGeneratedToken": false,
        });
        // A chat made here: this first message creates it, naming its people (and a group's
        // title) instead of a conversation.
        let draft = draft_ids(conv);
        if let Some(ids) = &draft {
            body["message"].as_object_mut().map(|m| m.remove("conversationUrn"));
            body["hostRecipientUrns"] = json!(ids.iter().map(|id| urn::profile(id)).collect::<Vec<_>>());
            let (name, dm): (String, bool) = self.inbox.db().query_row("SELECT name, is_dm FROM room WHERE room_id=?", [room], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or_default();
            if !dm && !name.trim().is_empty() {
                body["conversationTitle"] = json!(name.trim());
            }
        }
        let request = self.inbox.is_request(room);
        if request {
            body["conversationState"] = json!("ACCEPTED");
        }
        let v = self.post(&format!("{MSGS}?action=createMessage"), &body, JSON).await?;
        if request {
            self.inbox.set_request(room, false);
        }
        let urn = v.pointer("/value/entityUrn").or_else(|| v.pointer("/data/value/entityUrn")).and_then(Value::as_str).unwrap_or_default();
        if urn.is_empty() {
            return Err(LiError::Decode("the sent message has no ID".into()));
        }
        if draft.is_some() {
            let made = v.pointer("/value/conversationUrn").or_else(|| v.pointer("/data/value/conversationUrn")).and_then(Value::as_str).unwrap_or_default();
            if !made.is_empty() {
                self.draft_made(room, conv, made);
            }
        }
        Ok(urn.to_string())
    }

    /// Text, with "@Name" mentions (`(name, profile ID)`) and the message answered.
    pub async fn send_text(&self, room: &str, conv: &str, text: &str, mentions: &[(String, String)], reply: Option<&str>) -> R<String> {
        self.create_message(room, conv, text, mentions, vec![], reply).await
    }

    /// A photo, file or voice note (AAC in MP4 for voice), with its caption.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_media(&self, room: &str, conv: &str, data: Vec<u8>, name: &str, mime: &str, voice: bool, duration_ms: i64, caption: &str) -> R<String> {
        if data.len() > MAX_UPLOAD {
            return Err(LiError::BadRequest("file too large (20 MB at most)".into()));
        }
        let voice = voice && mime.starts_with("audio/mp4");
        let video = !voice && mime.starts_with("video/");
        let kind = if voice {
            "VOICE_MESSAGE"
        } else if video {
            "MESSAGING_VIDEO_ATTACHMENT"
        } else if mime.starts_with("image/") {
            "MESSAGING_PHOTO_ATTACHMENT"
        } else {
            "MESSAGING_FILE_ATTACHMENT"
        };
        let size = data.len() as i64;
        let asset = self.upload(kind, data, name, mime).await?;
        let union = if voice {
            json!({ "audio": { "assetUrn": asset, "byteSize": size, "duration": duration_ms } })
        } else if video {
            video_union(&asset, mime, size)
        } else {
            json!({ "file": { "assetUrn": asset, "byteSize": size, "mediaType": mime, "name": name } })
        };
        self.create_message(room, conv, caption, &[], vec![union], None).await
    }

    /// The two-step upload: a slot, then the bytes; the asset's URN.
    async fn upload(&self, kind: &str, data: Vec<u8>, name: &str, mime: &str) -> R<String> {
        let body = json!({ "mediaUploadType": kind, "fileSize": data.len(), "filename": name });
        let rb = self
            .http
            .post(format!("{BASE}/voyager/api/voyagerVideoDashMediaUploadMetadata?action=upload"))
            .headers(self.headers(NORMALIZED)?)
            .header("content-type", "application/json; charset=UTF-8")
            .header("origin", BASE)
            .body(body.to_string());
        let b = self.exec(rb, true).await?;
        let v: Value = serde_json::from_slice(&b).map_err(|e| LiError::Decode(e.to_string()))?;
        let slot = v.pointer("/data/value").or_else(|| v.get("value")).cloned().unwrap_or(Value::Null);
        let (asset, url) = (slot["urn"].as_str().unwrap_or_default().to_string(), slot["singleUploadUrl"].as_str().unwrap_or_default().to_string());
        if asset.is_empty() || media_host(&url) != Some(true) {
            return Err(LiError::Decode("no upload slot".into()));
        }
        let mut h = self.headers("*/*")?;
        h.remove(wreq::header::ACCEPT);
        let rb = self.http.put(url).headers(h).header("content-type", mime).timeout(Duration::from_secs(300)).body(data);
        self.exec(rb, false).await?;
        Ok(asset)
    }

    pub async fn edit(&self, msg: &str, text: &str) -> R<()> {
        let body = json!({ "patch": { "$set": { "body": { "text": text, "attributes": [] } } } });
        self.post(&format!("{MSGS}/{}", urn::enc(msg)), &body, JSON).await.map(|_| ())
    }

    /// Deletes one of the user's messages for everyone.
    pub async fn recall(&self, msg: &str) -> R<()> {
        self.post(&format!("{MSGS}?action=recall"), &json!({ "messageUrn": msg }), JSON).await.map(|_| ())
    }

    /// Adds (or removes) the user's reaction.
    pub async fn react(&self, msg: &str, emoji: &str, add: bool) -> R<()> {
        let action = if add { "reactWithEmoji" } else { "unreactWithEmoji" };
        self.post(&format!("{MSGS}?action={action}"), &json!({ "messageUrn": msg, "emoji": qualify_emoji(emoji) }), JSON).await.map(|_| ())
    }

    /// Marks a chat read (or unread): LinkedIn keeps one flag per chat.
    pub async fn mark_read(&self, conv: &str, read: bool) -> R<()> {
        if is_draft(conv) {
            return Ok(());
        }
        let mut entities = serde_json::Map::new();
        entities.insert(conv.to_string(), json!({ "patch": { "$set": { "read": read } } }));
        let v = self.post(&format!("{CONVS}?ids={}", urn::list(&[conv])), &json!({ "entities": entities }), JSON).await?;
        if let Some(status) = v.pointer("/errors").and_then(|e| e.as_object()).and_then(|e| e.values().next()).and_then(|e| e["status"].as_u64()) {
            return Err(LiError::Server(status as u16));
        }
        Ok(())
    }

    /// "Typing…" (LinkedIn has no "stopped": it fades by itself).
    pub async fn typing(&self, conv: &str) -> R<()> {
        if is_draft(conv) {
            return Ok(());
        }
        self.post(&format!("{CONVS}?action=typing"), &json!({ "conversationUrn": conv }), JSON).await.map(|_| ())
    }

    /// Adds or takes away a chat's category: "STARRED" (pinned here) or "ARCHIVE" (archived), as
    /// linkedin.com's messaging does.
    pub async fn set_category(&self, conv: &str, category: &str, on: bool) -> R<()> {
        if is_draft(conv) {
            return Ok(());
        }
        let action = if on { "addCategory" } else { "removeCategory" };
        let body = json!({ "conversationUrns": [conv], "category": category });
        self.post(&format!("{CONVS}?action={action}"), &body, JSON).await.map(|_| ())
    }

    pub async fn set_muted(&self, conv: &str, muted: bool) -> R<()> {
        if is_draft(conv) {
            return Ok(());
        }
        let body = json!({ "patch": { "$set": { "notificationStatus": if muted { "MUTE" } else { "ACTIVE" } } } });
        self.post(&format!("{CONVS}/{}", urn::enc(conv)), &body, JSON).await.map(|_| ())
    }

    /// Deletes a chat for the user (how a message request is declined). Several deleted in a
    /// row get throttled (429, or 500): tried again with growing waits (api::delete_retry_wait).
    pub async fn delete_conversation(&self, conv: &str) -> R<()> {
        if is_draft(conv) {
            return Ok(());
        }
        let mut attempt = 0;
        loop {
            let rb = self.http.delete(format!("{BASE}{CONVS}/{}", urn::enc(conv))).headers(self.headers(JSON)?);
            match self.exec(rb, true).await {
                Ok(_) | Err(LiError::NotFound) => return Ok(()),
                Err(e) => match api::delete_retry_wait(&e, attempt) {
                    Some(w) if self.lock().session.is_some() => {
                        log::info!("linkedin chat delete: {e}, again in {}s", w.as_secs());
                        tokio::time::sleep(w).await;
                        attempt += 1;
                    }
                    _ => return Err(e),
                },
            }
        }
    }

    // ---- New chats, groups, people ----

    /// The people LinkedIn's messaging search finds for a text (connections first).
    pub async fn search(&self, q: &str) -> R<Vec<types::Found>> {
        let cfg = self.cfg();
        let path = format!(
            "/voyager/api/graphql?includeWebMetadata=true&variables=(keyword:{},types:List(CONNECTIONS,GROUP_THREADS,PEOPLE,COWORKERS))&queryId={}",
            urn::enc(q.trim()),
            cfg.q_typeahead
        );
        let b = self.get(&path, NORMALIZED).await?;
        let v: Value = serde_json::from_slice(&b).map_err(|e| LiError::Decode(e.to_string()))?;
        let found = types::parse_typeahead(&v);
        for f in &found {
            self.inbox.set_profile(&Inbox::user_id(NET, &f.id), &f.name, f.picture.as_deref().unwrap_or(""));
        }
        Ok(found)
    }

    /// The room of the one-to-one chat with a member: the one LinkedIn already has, else a new
    /// one here, made on LinkedIn by its first message.
    pub async fn open_dm(&self, id: &str) -> R<String> {
        let me = self.my_id()?;
        let cfg = self.cfg();
        let vars = urn::record(&[("mailboxUrn", urn::enc(&urn::mailbox(&me))), ("recipients", format!("List({})", urn::enc(&urn::profile(id))))]);
        match self.graphql(&cfg.q_by_recipients, &vars, "messengerConversationsByRecipients").await {
            Ok(c) => {
                if let Some(room) = c.parse::<Conversation>().iter().filter(|c| !c.group_chat.unwrap_or(false)).find_map(|c| self.apply_conversation(c, false)) {
                    return Ok(room);
                }
            }
            // Not found: a new chat all the same (as the bridge does).
            Err(e) => log::info!("linkedin chat lookup: {e}"),
        }
        self.draft_room(&[id.to_string()], "", true).ok_or(LiError::LoggedOut)
    }

    /// A chat made here (a group, or a first chat with someone): it shows at once, and its first
    /// message creates it on LinkedIn.
    pub fn draft_room(&self, ids: &[String], name: &str, dm: bool) -> Option<String> {
        let me = self.me()?;
        let (room, _) = self.inbox.room_for(NET, &me, &draft_portal(ids), dm, name);
        for id in ids {
            let user = Inbox::user_id(NET, id);
            let (n, pic): (String, String) = self
                .inbox
                .db()
                .query_row("SELECT displayname, avatar FROM profile WHERE user_id=?", [&user], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap_or_default();
            self.inbox.set_member(&room, &user, &n, &pic);
            if dm {
                if !n.is_empty() && name.is_empty() {
                    let _ = self.inbox.db().execute("UPDATE room SET name=? WHERE room_id=? AND name=''", rusqlite::params![n, room]);
                }
                if !pic.is_empty() {
                    self.inbox.set_room_field(&room, "avatar", &pic);
                }
            }
        }
        self.inbox.emit("room", &room, "", NET, None);
        Some(room)
    }

    /// A chat made here now exists on LinkedIn as `conv` (unless its conversation came in first).
    fn draft_made(&self, room: &str, draft: &str, conv: &str) {
        if self.room_of(conv).is_some() {
            return;
        }
        let _ = self.inbox.db().execute("UPDATE room SET portal_id=? WHERE room_id=? AND portal_id=?", rusqlite::params![conv, room, draft]);
        self.inbox.emit("room", room, "", NET, None);
    }

    /// Renames a group.
    pub async fn rename(&self, conv: &str, title: &str) -> R<()> {
        if is_draft(conv) {
            return Ok(());
        }
        let body = json!({ "patch": { "$set": { "title": title } } });
        self.post(&format!("{CONVS}/{}", urn::enc(conv)), &body, JSON).await.map(|_| ())
    }

    /// Adds people to a group (by profile ID).
    pub async fn add_people(&self, conv: &str, ids: &[String]) -> R<()> {
        let people: Vec<String> = ids.iter().map(|id| urn::profile(id)).collect();
        self.post(&format!("{CONVS}?action=addParticipants"), &json!({ "conversationUrn": conv, "participants": people }), JSON).await.map(|_| ())
    }

    /// Removes people from a group (the user too: leaving). They are named as participants here.
    pub async fn remove_people(&self, conv: &str, ids: &[String]) -> R<()> {
        let people: Vec<String> = ids.iter().map(|id| urn::participant(id)).collect();
        self.post(&format!("{CONVS}?action=removeParticipants"), &json!({ "conversationUrn": conv, "participants": people }), JSON).await.map(|_| ())
    }

    /// A read of the settings API (JSON, Rest.li 2.0).
    async fn settings_get(&self, url: &str) -> R<Value> {
        let rb = self.http.get(url).headers(self.headers(JSON)?).header("x-restli-protocol-version", "2.0.0");
        let b = self.exec(rb, true).await?;
        serde_json::from_slice(&b).map_err(|e| LiError::Decode(e.to_string()))
    }

    /// The profile IDs the user blocked.
    async fn blocked(&self) -> R<Vec<String>> {
        let v = self.settings_get(&format!("{BASE}/mysettings-api/settingsApiMemberBlocking/?q=currentMember")).await?;
        types::parse_block_list(&v).ok_or_else(|| LiError::Decode("no block list".into()))
    }

    /// A profile's numeric member ID (what blocking names people with).
    async fn member_id(&self, profile_id: &str) -> R<String> {
        let url = format!(
            "{BASE}/voyager/api/identity/dash/profiles?q=memberIdentity&memberIdentity={}&decorationId=com.linkedin.voyager.dash.deco.identity.profile.FullProfileWithEntities-35",
            urn::enc(profile_id)
        );
        let v = self.settings_get(&url).await?;
        types::member_id_of(&v, profile_id).ok_or_else(|| LiError::Decode("no member ID".into()))
    }

    /// Blocks a member, as linkedin.com's "Block" screen does; done when LinkedIn's block list
    /// then names them. LinkedIn has no unblock outside its settings page.
    pub async fn block(&self, profile_id: &str, name: &str) -> R<()> {
        let me = self.my_id()?;
        if !types::is_profile_id(profile_id) || profile_id == me {
            return Err(LiError::BadRequest("not someone to block".into()));
        }
        if self.blocked().await?.iter().any(|b| b == profile_id) {
            return Ok(());
        }
        let target = self.member_id(profile_id).await?;
        let own = self.member_id(&me).await?;
        if target == own {
            return Err(LiError::BadRequest("not someone to block".into()));
        }
        let mut h = self.headers("*/*")?;
        h.insert("x-li-rsc-stream", HeaderValue::from_static("true"));
        // Sent once: a block whose answer got lost isn't sent again (the list below tells).
        let rb = self
            .http
            .post(format!("{BASE}/flagship-web/rsc-action/actions/server-request?sduiid={BLOCK_REQUEST}"))
            .headers(h)
            .header("content-type", JSON)
            .header("origin", BASE)
            .body(block_body(&target, &own, name, &uuid4()).to_string());
        self.exec(rb, true).await?;
        if self.blocked().await?.iter().any(|b| b == profile_id) { Ok(()) } else { Err(LiError::Decode("the block wasn't confirmed".into())) }
    }

    // ---- Media ----

    /// A file of LinkedIn's (linkedin.com with the session's cookies, its CDN without).
    async fn fetch(&self, url: &str) -> R<Vec<u8>> {
        let own = media_host(url).ok_or_else(|| LiError::BadRequest("not a LinkedIn address".into()))?;
        // As linkedin.com's <img> or <video> loads it (Chrome's Accept, fetch metadata, order).
        let rb = self.http.get(url).headers(self.browser().headers());
        let mut rb = crate::chrome_net::subresource(rb, url, "https://www.linkedin.com/messaging/", crate::chrome_net::Media::of(url)).timeout(Duration::from_secs(300));
        if own {
            let cookie = self.lock().jar.header();
            rb = rb.header("cookie", cookie);
        }
        self.exec(rb, false).await
    }

    pub async fn fetch_cdn(&self, url: &str) -> Result<Vec<u8>, EngineError> {
        Ok(self.fetch(url).await?)
    }

    /// Downloads a message's media; an expired link is replaced by the message's fresh one.
    pub async fn download(&self, source: &Value) -> Result<Vec<u8>, EngineError> {
        let url = source["url"].as_str().unwrap_or_default();
        match self.fetch(url).await {
            Err(LiError::NotFound | LiError::Forbidden(_)) | Err(LiError::BadRequest(_)) if source["msg"].is_string() => {
                let fresh = self.fresh_url(source).await?;
                Ok(self.fetch(&fresh).await?)
            }
            r => Ok(r?),
        }
    }

    /// The current link of a message's media: the message read again, the same part of it.
    async fn fresh_url(&self, source: &Value) -> R<String> {
        let (conv, msg, at, idx) = (source["conv"].as_str().unwrap_or_default(), source["msg"].as_str().unwrap_or_default(), source["at"].as_i64().unwrap_or(0), source["idx"].as_u64().unwrap_or(0) as usize);
        let c = self.messages_before(conv, at + 1, 20).await?;
        let m = c.parse::<Message>().into_iter().find(|m| m.entity_urn == msg).ok_or(LiError::NotFound)?;
        content::shown(&m).and_then(|s| s.media.into_iter().find(|p| p.index == idx)).map(|p| p.url).filter(|u| !u.is_empty()).ok_or(LiError::NotFound)
    }

    /// Checks a Cookie header and reads one page of chats, nothing written to LinkedIn: (profile
    /// ID, chats on the first page). For the live check only.
    #[cfg(test)]
    pub(crate) async fn probe(&self, cookies: &str) -> R<(String, usize)> {
        {
            let mut i = self.lock();
            i.jar = Jar::parse(cookies);
            i.cfg = Arc::new(Config::default());
        }
        let (me, _, _) = self.whoami().await?;
        let cfg = self.cfg();
        let track = cfg.default_track();
        self.lock().session = Some(Session { me: me.clone(), track, page: new_page_instance() });
        let vars = urn::record(&[
            ("mailboxUrn", urn::enc(&urn::mailbox(&me))),
            ("count", "20".into()),
            ("query", "(predicateUnions:List((conversationCategoryPredicate:(category:PRIMARY_INBOX))))".into()),
        ]);
        let c = self.graphql(&cfg.q_conversations, &vars, "messengerConversationsByCategoryQuery").await?;
        Ok((me, c.parse::<Conversation>().len()))
    }
}

/// How a realtime stream ended.
enum StreamEnd {
    /// The account stopped.
    Stopped,
    /// Closed by LinkedIn or silent too long: reconnect.
    Closed,
    /// The realtime session ID was refused: a new one, then reconnect.
    NewSession,
    LoggedOut(LiError),
    Failed(LiError),
}

/// A GraphQL answer's root collection; missing data is the per-minute limit (unless LinkedIn
/// said what was wrong).
fn graphql_root(v: &Value, root: &str) -> R<Collection> {
    match v.get("data").and_then(|d| d.get(root)).filter(|r| !r.is_null()) {
        Some(r) => serde_json::from_value(r.clone()).map_err(|e| LiError::Decode(e.to_string())),
        None => {
            let errors = v.get("errors").and_then(Value::as_array).filter(|e| !e.is_empty());
            match errors {
                Some(e) => Err(LiError::Decode(e.iter().filter_map(|x| x["message"].as_str()).collect::<Vec<_>>().join("; "))),
                None => Err(LiError::SoftLimit),
            }
        }
    }
}

impl crate::accounts::Account for Li {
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

/// A conversation's `notificationStatus` as the inbox keeps a mute: "MUTE" for good,
/// "ACTIVE" not muted, None when it isn't said.
pub(crate) fn mute_of(status: Option<&str>) -> Option<i64> {
    match status? {
        "MUTE" => Some(-1),
        "ACTIVE" => Some(0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    const ME: &str = "ACoAAme";

    fn account() -> Li {
        let inbox = Arc::new(Inbox::in_memory(Arc::new(Quiet)).unwrap());
        inbox.set_setting("li.me", ME);
        Li::new(inbox, 0)
    }

    fn person(id: &str, first: &str, last: &str) -> Value {
        json!({ "entityUrn": urn::participant(id), "participantType": { "member": {
            "firstName": { "text": first }, "lastName": { "text": last }, "headline": { "text": "Engineer" },
            "profileUrl": format!("https://www.linkedin.com/in/{first}"),
            "profilePicture": { "rootUrl": "https://media.licdn.com/dms/image/v2/P/", "artifacts": [ { "width": 100, "height": 100, "fileIdentifyingUrlPathSegment": "100_100/p", "expiresAt": 1 } ] },
            "pronoun": null, "distance": "DISTANCE_1" } } })
    }

    fn conv(thread: &str, extra: Value) -> Conversation {
        let mut c = json!({
            "entityUrn": urn::conversation(ME, thread), "groupChat": false, "lastActivityAt": 1764950000000i64, "lastReadAt": 1764949000000i64,
            "read": false, "notificationStatus": "ACTIVE", "categories": ["INBOX", "PRIMARY_INBOX"], "state": "ACCEPTED",
            "disabledFeatures": [ { "disabledFeature": "REACTIONS" } ],
            "conversationParticipants": [ person(ME, "Me", "Myself"), person("ACoAAada", "Ada", "Lovelace") ],
            "messages": { "elements": [ {
                "entityUrn": urn::message(ME, "2-m1"), "deliveredAt": 1764950000000i64, "sender": person("ACoAAada", "Ada", "Lovelace"),
                "body": { "text": "Hello", "attributes": [] }, "messageBodyRenderFormat": "DEFAULT", "conversationUrn": urn::conversation(ME, thread),
                "reactionSummaries": [ { "emoji": "👍", "count": 2, "firstReactedAt": 1, "viewerReacted": true } ]
            } ] }
        });
        if let (Some(o), Some(x)) = (c.as_object_mut(), extra.as_object()) {
            o.extend(x.clone());
        }
        serde_json::from_value(c).unwrap()
    }

    fn content_of(li: &Li, room: &str, remote: &str) -> Value {
        let ev = li.inbox.event_of(room, remote).expect("stored");
        let c: String = li.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&ev], |r| r.get(0)).unwrap();
        serde_json::from_str(&c).unwrap()
    }

    #[test]
    fn logging_in_again_renews_the_session_and_keeps_the_sync_state() {
        let li = account();
        li.inbox.set_setting("li.cookies", "li_at=old; JSESSIONID=\"ajax:1\"");
        li.inbox.set_setting("li.sync", "token-1");
        li.inbox.set_setting("li.walked", "1764950000000");
        li.lock().error = "LinkedIn wants a security check".into();
        // The new login, made in another slot of the same account.
        let again = Li::new(li.inbox.clone(), 1);
        li.inbox.set_setting("li#1.me", ME);
        li.inbox.set_setting("li#1.cookies", "li_at=new; JSESSIONID=\"ajax:2\"");
        li.inbox.set_setting("li#1.track", "{\"clientVersion\":\"1.13.2\"}");
        li.inbox.set_setting("li#1.sync", "token-of-the-copy");
        li.adopt_session(&again);
        assert_eq!(li.inbox.setting("li.cookies").as_deref(), Some("li_at=new; JSESSIONID=\"ajax:2\""));
        assert_eq!(li.inbox.setting("li.track").as_deref(), Some("{\"clientVersion\":\"1.13.2\"}"));
        assert_eq!(li.inbox.setting("li.sync").as_deref(), Some("token-1"), "the sync token is the account's own");
        assert_eq!(li.inbox.setting("li.walked").as_deref(), Some("1764950000000"));
        assert!(li.lock().error.is_empty());
        li.forget_sync();
        assert_eq!(li.inbox.setting("li.sync").as_deref(), Some(""));
    }

    #[test]
    fn a_conversation_becomes_a_chat_with_its_people_and_messages() {
        let li = account();
        let room = li.apply_conversation(&conv("2-AbCd==", json!({})), false).unwrap();
        let (name, is_dm, avatar, unread): (String, bool, String, i64) =
            li.inbox.db().query_row("SELECT name, is_dm, avatar, unread FROM room WHERE room_id=?", [&room], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!((name.as_str(), is_dm), ("Ada Lovelace", true));
        assert_eq!(avatar, "https://media.licdn.com/dms/image/v2/P/100_100/p");
        assert_eq!(unread, 1, "unread on LinkedIn");
        assert_eq!(content_of(&li, &room, &urn::message(ME, "2-m1")), json!({ "msgtype": "m.text", "body": "Hello" }));
        let reactions: i64 = li.inbox.db().query_row("SELECT COUNT(*) FROM reaction WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(reactions, 2, "the user's own and one stand-in");
        assert_eq!(li.room_caps(&urn::conversation(ME, "2-AbCd==")), json!({ "react": false }));
        // The same chat again: one room, one message.
        assert_eq!(li.apply_conversation(&conv("2-AbCd==", json!({ "read": true })), false), Some(room.clone()));
        let (n, unread): (i64, i64) = li.inbox.db().query_row("SELECT (SELECT COUNT(*) FROM event WHERE room_id=?1), unread FROM room WHERE room_id=?1", [&room], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((n, unread), (1, 0));
    }

    /// An update that only says part of a chat (a read, a mute) leaves the rest as it was.
    #[test]
    fn a_partial_update_keeps_what_it_does_not_say() {
        let li = account();
        let room = li.apply_conversation(&conv("2-p", json!({ "categories": ["PRIMARY_INBOX", "STARRED"] })), false).unwrap();
        let tags = || li.inbox.db().query_row("SELECT tags FROM room WHERE room_id=?", [&room], |r| r.get::<_, String>(0)).unwrap();
        let reactions = || li.inbox.db().query_row("SELECT COUNT(*) FROM reaction WHERE room_id=?", [&room], |r| r.get::<_, i64>(0)).unwrap();
        assert!(tags().contains("m.favourite"));
        let partial: Conversation = serde_json::from_value(json!({
            "entityUrn": urn::conversation(ME, "2-p"), "notificationStatus": "MUTE", "categories": null,
            "messages": { "elements": [{ "entityUrn": urn::message(ME, "2-m1"), "deliveredAt": 1764950000000i64, "body": { "text": "Hello" } }] },
        }))
        .unwrap();
        assert_eq!(li.apply_conversation(&partial, true), Some(room.clone()));
        assert!(tags().contains("m.favourite"), "{}", tags());
        assert_eq!(li.room_caps(&urn::conversation(ME, "2-p")), json!({ "react": false }));
        assert_eq!(reactions(), 2);
        // Said empty: gone.
        li.apply_conversation(&conv("2-p", json!({ "categories": [], "disabledFeatures": [] })), true);
        assert!(!tags().contains("m.favourite"));
        assert_eq!(li.room_caps(&urn::conversation(ME, "2-p")), json!({}));
    }

    #[test]
    fn a_walk_goes_on_past_empty_pages_and_stops_at_the_last_one() {
        let at = |t: i64| vec![Conversation { last_activity_at: t, ..Default::default() }];
        let mut seen = HashSet::new();
        assert_eq!(walk_next(&at(900), Some("a".into()), 500, &mut seen).as_deref(), Some("a"));
        assert_eq!(walk_next(&[], Some("b".into()), 500, &mut seen).as_deref(), Some("b"));
        assert_eq!(walk_next(&at(800), Some("b".into()), 500, &mut seen), None, "the same page again");
        assert_eq!(walk_next(&at(400), Some("c".into()), 500, &mut seen), None);
        assert_eq!(walk_next(&at(400), Some("c".into()), 0, &mut seen).as_deref(), Some("c"));
        assert_eq!(walk_next(&at(900), None, 500, &mut seen), None);
    }

    #[test]
    fn spam_left_chats_requests_and_mutes() {
        let li = account();
        assert_eq!(li.apply_conversation(&conv("2-spam", json!({ "categories": ["SPAM"] })), false), None);
        let left = conv("2-left", json!({ "conversationParticipants": [ person("ACoAAada", "Ada", "Lovelace") ] }));
        assert_eq!(li.apply_conversation(&left, false), None);
        let mut stranger = person("ACoAAada", "Ada", "Lovelace");
        stranger["participantType"]["member"]["distance"] = json!("DISTANCE_3");
        let req = li.apply_conversation(&conv("2-req", json!({ "state": "PENDING", "notificationStatus": "MUTE", "conversationParticipants": [person(ME, "Me", "Myself"), stranger.clone()] })), false).unwrap();
        assert!(li.inbox.is_request(&req));
        // Pending, but with a connection: nothing to accept.
        let known = li.apply_conversation(&conv("2-known", json!({ "state": "PENDING" })), false).unwrap();
        assert!(!li.inbox.is_request(&known));
        // Another mailbox's conversation is not this account's.
        let other = conv("2-x", json!({ "entityUrn": "urn:li:msg_conversation:(urn:li:fsd_profile:ACoAAother,2-x)" }));
        assert_eq!(li.apply_conversation(&other, false), None);
        let muted = |room: &str| -> i64 { li.inbox.db().query_row("SELECT muted_until FROM room WHERE room_id=?", [room], |r| r.get(0)).unwrap() };
        assert_eq!(muted(&req), -1);
        // Unmuted on LinkedIn, muted again there: both follow here.
        li.apply_conversation(&conv("2-req", json!({ "state": "PENDING", "notificationStatus": "ACTIVE", "conversationParticipants": [person(ME, "Me", "Myself"), stranger.clone()] })), false);
        assert_eq!(muted(&req), 0);
        li.apply_conversation(&conv("2-req", json!({ "state": "PENDING", "notificationStatus": "MUTE", "conversationParticipants": [person(ME, "Me", "Myself"), stranger.clone()] })), false);
        assert_eq!(muted(&req), -1);
        // Muted here for a while (sent there as muted): LinkedIn's "MUTE" leaves its end as it is.
        let later = crate::inbox::now_ms() + 3_600_000;
        li.inbox.db().execute("UPDATE room SET muted_until=? WHERE room_id=?", rusqlite::params![later, req]).unwrap();
        li.inbox.note_network_state(&req, &crate::inbox::NetChatState { muted_until: Some(-1), ..Default::default() });
        li.apply_conversation(&conv("2-req", json!({ "state": "PENDING", "notificationStatus": "MUTE", "conversationParticipants": [person(ME, "Me", "Myself"), stranger.clone()] })), false);
        assert_eq!(muted(&req), later);
        assert_eq!((mute_of(Some("MUTE")), mute_of(Some("ACTIVE")), mute_of(None), mute_of(Some("?"))), (Some(-1), Some(0), None, None));
        let group = li.apply_conversation(&conv("2-grp", json!({ "groupChat": true, "title": "Project X" })), false).unwrap();
        let (name, dm): (String, bool) = li.inbox.db().query_row("SELECT name, is_dm FROM room WHERE room_id=?", [&group], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((name.as_str(), dm), ("Project X", false));
    }

    #[test]
    fn a_groups_name_and_members_follow_linkedin() {
        let li = account();
        let everyone = json!([person(ME, "Me", "Myself"), person("ACoAAada", "Ada", "Lovelace"), person("ACoAAbob", "Bob", "Smith")]);
        let room = li.apply_conversation(&conv("2-g", json!({ "groupChat": true, "title": "Team", "conversationParticipants": everyone })), false).unwrap();
        let membership = |user: &str| -> String {
            li.inbox.db().query_row("SELECT membership FROM member WHERE room_id=? AND user_id=?", [&room, &Inbox::user_id(NET, user)], |r| r.get(0)).unwrap()
        };
        assert_eq!((membership("ACoAAada").as_str(), membership("ACoAAbob").as_str()), ("join", "join"));
        // Renamed, and Bob removed.
        let fewer = json!([person(ME, "Me", "Myself"), person("ACoAAada", "Ada", "Lovelace")]);
        li.apply_conversation(&conv("2-g", json!({ "groupChat": true, "title": "Team 2", "conversationParticipants": fewer })), true);
        let name: String = li.inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(name, "Team 2");
        assert_eq!((membership("ACoAAada").as_str(), membership("ACoAAbob").as_str()), ("join", "leave"));
        // Added back.
        let again = json!([person(ME, "Me", "Myself"), person("ACoAAada", "Ada", "Lovelace"), person("ACoAAbob", "Bob", "Smith")]);
        li.apply_conversation(&conv("2-g", json!({ "groupChat": true, "title": "Team 2", "conversationParticipants": again })), true);
        assert_eq!(membership("ACoAAbob"), "join");
    }

    #[test]
    fn edits_recalls_and_live_reactions() {
        let li = account();
        let room = li.apply_conversation(&conv("2-e", json!({})), false).unwrap();
        let id = urn::message(ME, "2-m1");
        let edited: Message = serde_json::from_value(json!({ "entityUrn": id, "deliveredAt": 1764950000000i64, "sender": person("ACoAAada", "Ada", "Lovelace"),
            "body": { "text": "Hello, edited" }, "messageBodyRenderFormat": "EDITED" })).unwrap();
        li.apply_message(&room, &edited, false);
        assert_eq!(content_of(&li, &room, &id)["body"], "Hello, edited");
        li.on_update(realtime::Update::Reaction { message: id.clone(), actor: serde_json::from_value(person("ACoAAbob", "Bob", "B")).unwrap(), emoji: "🎉".into(), added: true, }, 5);
        let party: i64 = li.inbox.db().query_row("SELECT COUNT(*) FROM reaction WHERE room_id=? AND key='🎉'", [&room], |r| r.get(0)).unwrap();
        assert_eq!(party, 1);
        let recalled: Message = serde_json::from_value(json!({ "entityUrn": id, "messageBodyRenderFormat": "RECALLED", "body": { "text": "" } })).unwrap();
        li.apply_message(&room, &recalled, false);
        let redacted: bool = li.inbox.db().query_row("SELECT redacted FROM event WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert!(redacted);
    }

    #[test]
    fn our_own_message_takes_the_place_of_the_one_sending() {
        let li = account();
        let room = li.apply_conversation(&conv("2-own", json!({})), false).unwrap();
        let ev = li.inbox.add_pending(NET, &room, json!({ "msgtype": "m.text", "body": "hi there" }));
        let echo: Message = serde_json::from_value(json!({ "entityUrn": urn::message(ME, "2-mine"), "deliveredAt": now_ms(), "sender": person(ME, "Me", "Myself"), "body": { "text": "hi there" } })).unwrap();
        li.apply_message(&room, &echo, true);
        assert_eq!(li.inbox.event_of(&room, &urn::message(ME, "2-mine")).as_deref(), Some(ev.as_str()));
    }

    #[test]
    fn media_messages_keep_where_to_refresh_their_link() {
        let li = account();
        let room = li.apply_conversation(&conv("2-media", json!({})), false).unwrap();
        let m: Message = serde_json::from_value(json!({ "entityUrn": urn::message(ME, "2-pic"), "deliveredAt": 7, "sender": person("ACoAAada", "Ada", "Lovelace"),
            "conversationUrn": urn::conversation(ME, "2-media"), "body": { "text": "cap" }, "renderContent": [
                { "vectorImage": { "rootUrl": "https://media.licdn.com/a/", "artifacts": [ { "width": 9, "height": 9, "fileIdentifyingUrlPathSegment": "x" } ] } },
                { "audio": { "url": "https://www.linkedin.com/dms/v", "duration": 4000 } } ] })).unwrap();
        li.apply_message(&room, &m, false);
        let first = content_of(&li, &room, &m.entity_urn);
        assert_eq!((first["msgtype"].as_str(), first["body"].as_str()), (Some("m.image"), Some("cap")));
        let (_, src) = li.inbox.media_source(first["url"].as_str().unwrap()).unwrap();
        assert_eq!(src["url"], "https://media.licdn.com/a/x");
        assert_eq!((src["msg"].as_str(), src["idx"].as_u64(), src["at"].as_i64()), (Some(m.entity_urn.as_str()), Some(0), Some(7)));
        let voice = content_of(&li, &room, &format!("{}/1", m.entity_urn));
        assert_eq!((voice["msgtype"].as_str(), voice["body"].as_str()), (Some("m.audio"), Some("Voice message")));
        assert!(voice.get("org.matrix.msc3245.voice").is_some());
    }

    #[test]
    fn a_block_names_both_members() {
        let b = block_body("111", "222", "Ada Lovelace", "w-1");
        assert_eq!(b["requestId"], BLOCK_REQUEST);
        assert_eq!(b["serverRequest"]["requestId"], BLOCK_REQUEST);
        let inner = &b["serverRequest"]["requestedArguments"]["payload"];
        assert_eq!((inner["blockeeMemberUrn"]["memberId"].as_str(), inner["blockerMemberUrn"]["memberId"].as_str()), (Some("111"), Some("222")));
        assert_eq!(inner["blockeeName"], "Ada Lovelace");
        assert_eq!(inner["workflowId"], "BLOCKING_WORKFLOW_w-1");
        assert_eq!(b["requestedArguments"]["screenId"], "com.linkedin.sdui.flagshipnav.trustreporting.MemberBlockSubmission");
        assert_eq!(b["requestedArguments"]["payload"], *inner);
        assert!(b["serverRequest"]["requestedArguments"].get("screenId").is_none());
    }

    #[test]
    fn a_video_goes_as_a_video() {
        let v = video_union("urn:li:digitalmediaAsset:D4", "video/mp4", 1234);
        assert_eq!(v["video"]["media"], "urn:li:digitalmediaAsset:D4");
        assert_eq!(v["video"]["trackingId"], "urn:li:digitalmediaAsset:D4");
        let stream = &v["video"]["progressiveStreams"][0];
        assert_eq!((stream["mediaType"].as_str(), stream["size"].as_i64()), (Some("video/mp4"), Some(1234)));
        assert!(stream["streamingLocations"][0]["url"].as_str().unwrap().starts_with("blob:https://www.linkedin.com/"));
        assert_eq!(v["video"]["thumbnail"]["artifacts"][0]["width"], 0);
    }

    #[test]
    fn a_chat_made_here_becomes_the_conversation_its_first_message_made() {
        let li = account();
        li.inbox.set_profile(&Inbox::user_id(NET, "ACoAAada"), "Ada Lovelace", "");
        let room = li.draft_room(&["ACoAAada".into()], "", true).unwrap();
        assert_eq!(li.inbox.portal(&room).unwrap().2, "new:ACoAAada");
        let name: String = li.inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(name, "Ada Lovelace");
        assert_eq!(draft_portal(&["b".into(), "a".into(), "b".into()]), "new:a,b");
        assert_eq!(draft_ids("new:a,b"), Some(vec!["a".to_string(), "b".to_string()]));
        assert!(draft_ids("urn:li:msg_conversation:(x,y)").is_none());
        // Its conversation comes in (realtime or sync): the same room, now with LinkedIn's ID.
        let got = li.apply_conversation(&conv("2-new", json!({})), true).unwrap();
        assert_eq!(got, room);
        assert_eq!(li.inbox.portal(&room).unwrap().2, urn::conversation(ME, "2-new"));
        // A group made here, answered by the send first.
        let group = li.draft_room(&["ACoAAada".into(), "ACoAAbob".into()], "Team", false).unwrap();
        li.draft_made(&group, "new:ACoAAada,ACoAAbob", &urn::conversation(ME, "2-grp"));
        assert_eq!(li.inbox.portal(&group).unwrap().2, urn::conversation(ME, "2-grp"));
        let members: i64 = li.inbox.db().query_row("SELECT COUNT(*) FROM member WHERE room_id=?", [&group], |r| r.get(0)).unwrap();
        assert!(members >= 2);
    }

    #[test]
    fn mentions_are_spans_in_code_points() {
        let spans = mention_spans("👋 Hi @Ada Lovelace and @Bob!", &[("Ada Lovelace".into(), "ACoAAada".into()), ("Bob".into(), "ACoAAbob".into()), ("Nobody".into(), "X".into())]);
        assert_eq!(spans, vec![
            json!({ "start": 5, "length": 13, "attributeKindUnion": { "entity": { "urn": "urn:li:fsd_profile:ACoAAada" } } }),
            json!({ "start": 23, "length": 4, "attributeKindUnion": { "entity": { "urn": "urn:li:fsd_profile:ACoAAbob" } } }),
        ]);
    }

    #[test]
    fn small_helpers() {
        assert_eq!(qualify_emoji("❤"), "❤\u{FE0F}");
        assert_eq!(qualify_emoji("❤\u{FE0F}"), "❤\u{FE0F}");
        assert_eq!(qualify_emoji("👍"), "👍");
        let u = uuid4();
        assert_eq!((u.len(), &u[14..15], u.matches('-').count()), (36, "4", 4));
        assert_ne!(uuid4(), u);
        let t = tracking_id();
        assert!(t.len() == 16 && t.chars().all(|c| c.is_ascii_alphanumeric()));
        assert!(new_page_instance().starts_with("urn:li:page:d_flagship3_messaging_conversation_detail;"));
        assert!(is_cdn("https://media.licdn.com/dms/image/x") && !is_cdn("https://evil.com/licdn.com") && !is_cdn("https://media.licdn.com.evil.com/"));
        // The session's cookies go to linkedin.com only, as the URL parser reads the host.
        assert_eq!(media_host("https://www.linkedin.com/dms/x"), Some(true));
        for bad in ["https://evil.com\\.linkedin.com/x", "https://evil.com\\@www.linkedin.com/", "https://evil.com?.linkedin.com", "https://www.linkedin.com@evil.com/", "http://www.linkedin.com/x", "https://evil.com\\.licdn.com/x"] {
            assert_eq!(media_host(bad), None, "{bad}");
        }
        assert_eq!(media_host("https://www.linkedin.com/dms/x"), Some(true));
        assert_eq!(media_host("https://user@www.linkedin.com/"), None);
        assert_eq!(media_host("http://www.linkedin.com/"), None);
    }

    #[test]
    fn graphql_without_its_data_is_the_soft_limit() {
        let ok = json!({ "data": { "messengerConversationsBySyncToken": { "metadata": { "newSyncToken": "t" }, "elements": [] } } });
        assert_eq!(graphql_root(&ok, "messengerConversationsBySyncToken").unwrap().meta_str("newSyncToken").as_deref(), Some("t"));
        assert_eq!(graphql_root(&json!({ "data": { "messengerConversationsBySyncToken": null } }), "messengerConversationsBySyncToken").unwrap_err(), LiError::SoftLimit);
        assert_eq!(graphql_root(&json!({ "data": {} }), "x").unwrap_err(), LiError::SoftLimit);
        assert!(matches!(graphql_root(&json!({ "errors": [ { "message": "bad query" } ] }), "x"), Err(LiError::Decode(m)) if m == "bad query"));
    }

    #[test]
    fn whoami_reads_the_specs_answer() {
        let v = json!({ "miniProfile": { "firstName": "Ada", "lastName": "Lovelace", "occupation": "Engineer", "publicIdentifier": "ada-lovelace-123",
            "entityUrn": "urn:li:fs_miniProfile:ACoAAAbCdEf", "dashEntityUrn": "urn:li:fsd_profile:ACoAAAbCdEf",
            "picture": { "com.linkedin.common.VectorImage": { "rootUrl": "https://media.licdn.com/dms/image/", "artifacts": [ { "width": 100, "height": 100, "fileIdentifyingUrlPathSegment": "100_100/x", "expiresAt": 1767225600000i64 } ] } } } });
        assert_eq!(types::parse_me(&v), Some(("ACoAAAbCdEf".into(), "Ada Lovelace".into(), Some("https://media.licdn.com/dms/image/100_100/x".into()))));
        assert_eq!(types::parse_me(&json!({ "miniProfile": { "entityUrn": "" } })), None);
    }

    /// Against LinkedIn itself, with a Cookie header read from the file named by
    /// LINKEDIN_COOKIE_FILE (never printed). Reads who the session is and one page of chats;
    /// sends nothing. `cargo test --lib linkedin_live -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn linkedin_live_smoke() {
        let Ok(path) = std::env::var("LINKEDIN_COOKIE_FILE") else {
            eprintln!("LINKEDIN_COOKIE_FILE not set: skipped");
            return;
        };
        let raw = std::fs::read_to_string(path).expect("cookie file");
        let cookie = raw.trim().trim_start_matches("Cookie:").trim().to_string();
        let li = account();
        match li.probe(&cookie).await {
            Ok((me, n)) => println!("linkedin live: /me ok (profile ID of {} characters), {n} chats on the first page", me.len()),
            Err(e) => panic!("linkedin live: {e}"),
        }
    }

    /// Writes to LinkedIn: in the chat with LINKEDIN_PEER (a name), reacts to the last message
    /// and sends LINKEDIN_SEND_TEXT. Test accounts only.
    /// `cargo test --lib linkedin_live_exchange -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn linkedin_live_exchange() {
        let (Ok(path), Ok(peer), Ok(text)) = (std::env::var("LINKEDIN_COOKIE_FILE"), std::env::var("LINKEDIN_PEER"), std::env::var("LINKEDIN_SEND_TEXT")) else {
            eprintln!("LINKEDIN_COOKIE_FILE, LINKEDIN_PEER or LINKEDIN_SEND_TEXT not set: skipped");
            return;
        };
        let raw = std::fs::read_to_string(path).expect("cookie file");
        let cookie = raw.trim().trim_start_matches("Cookie:").trim().to_string();
        let li = account();
        let (me, _) = li.probe(&cookie).await.expect("probe");
        let cfg = li.cfg();
        let vars = urn::record(&[
            ("mailboxUrn", urn::enc(&urn::mailbox(&me))),
            ("count", "20".into()),
            ("query", "(predicateUnions:List((conversationCategoryPredicate:(category:PRIMARY_INBOX))))".into()),
        ]);
        let c = li.graphql(&cfg.q_conversations, &vars, "messengerConversationsByCategoryQuery").await.expect("chats");
        let conv = c
            .elements
            .iter()
            .filter(|e| e.to_string().contains(&peer))
            .find_map(|e| serde_json::from_value::<Conversation>(e.clone()).ok())
            .expect("no chat with that peer");
        let last = conv.messages().into_iter().max_by_key(|m| m.delivered_at).expect("no message in the chat");
        println!("linkedin live: last message received: {:?}", last.body.as_ref().map(|b| b.text.clone()));
        li.react(&last.entity_urn, "👍", true).await.expect("react");
        println!("linkedin live: reaction sent");
        let sent = li.send_text(&conv.entity_urn, &conv.entity_urn, &text, &[], None).await.expect("send");
        println!("linkedin live: message sent ({} characters of ID)", sent.len());
    }

    /// Writes to LinkedIn (test accounts only), in the chat with LINKEDIN_PEER: connects the way
    /// the app does (catch-up, then realtime), shows typing, marks unread then read, sends the
    /// photo LINKEDIN_PHOTO and downloads it back, sends then edits a message, sends then recalls
    /// one, and waits up to 120 s for an incoming message containing LINKEDIN_WAIT_TOKEN.
    /// `cargo test --lib linkedin_live_full -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn linkedin_live_full() {
        let var = |k: &str| std::env::var(k).ok();
        let (Some(path), Some(peer), Some(photo), Some(token)) = (var("LINKEDIN_COOKIE_FILE"), var("LINKEDIN_PEER"), var("LINKEDIN_PHOTO"), var("LINKEDIN_WAIT_TOKEN")) else {
            eprintln!("LINKEDIN_COOKIE_FILE, LINKEDIN_PEER, LINKEDIN_PHOTO or LINKEDIN_WAIT_TOKEN not set: skipped");
            return;
        };
        let count = |li: &Li, like: &str| -> i64 {
            li.inbox.db().query_row("SELECT count(*) FROM event WHERE content LIKE ?1 AND redacted = 0", [format!("%{like}%")], |r| r.get(0)).unwrap_or(0)
        };
        let raw = std::fs::read_to_string(path).expect("cookie file");
        let cookie = raw.trim().trim_start_matches("Cookie:").trim().to_string();
        let li = account();
        li.connect(Some(cookie), None).await.expect("connect");
        let t0 = std::time::Instant::now();
        while li.inbox.db().query_row("SELECT count(*) FROM event WHERE type = 'm.room.message'", [], |r| r.get::<_, i64>(0)).unwrap_or(0) == 0 && t0.elapsed().as_secs() < 40 {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        let stored: i64 = li.inbox.db().query_row("SELECT count(*) FROM event WHERE type = 'm.room.message'", [], |r| r.get(0)).unwrap_or(0);
        println!("linkedin live: catch-up stored {stored} messages in {:.1} s", t0.elapsed().as_secs_f32());
        assert!(stored > 0, "catch-up stored nothing");

        let me = li.my_id().expect("me");
        let cfg = li.cfg();
        let vars = urn::record(&[
            ("mailboxUrn", urn::enc(&urn::mailbox(&me))),
            ("count", "20".into()),
            ("query", "(predicateUnions:List((conversationCategoryPredicate:(category:PRIMARY_INBOX))))".into()),
        ]);
        let c = li.graphql(&cfg.q_conversations, &vars, "messengerConversationsByCategoryQuery").await.expect("chats");
        let conv = c.elements.iter().filter(|e| e.to_string().contains(&peer)).find_map(|e| serde_json::from_value::<Conversation>(e.clone()).ok()).expect("no chat with that peer");
        let room = conv.entity_urn.clone();

        li.typing(&room).await.expect("typing");
        println!("linkedin live: typing ok");
        li.mark_read(&room, false).await.expect("mark unread");
        li.mark_read(&room, true).await.expect("mark read");
        println!("linkedin live: unread then read ok");

        let data = std::fs::read(&photo).expect("photo");
        let len = data.len();
        let urn_photo = li.send_media(&room, &room, data, "paysage.jpg", "image/jpeg", false, 0, "La vue d'hier soir").await.expect("send photo");
        println!("linkedin live: photo sent ({len} bytes)");
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let now = chrono_now_ms();
        let msgs = li.messages_before(&room, now + 60_000, 10).await.expect("messages");
        let m = msgs.parse::<Message>().into_iter().find(|m| m.entity_urn == urn_photo).expect("photo message not found");
        let shown = content::shown(&m).expect("shown");
        if shown.media.is_empty() {
            let raw = msgs.elements.iter().find(|e| e["entityUrn"] == urn_photo.as_str()).cloned().unwrap_or_default();
            println!("linkedin live: renderContent of the photo: {}", raw["renderContent"]);
        }
        let part = shown.media.first().expect("no media part");
        println!("linkedin live: photo read back: {} {}x{}, caption {:?}", part.mime, part.w, part.h, shown.text);
        let source = json!({ "url": part.url, "conv": room, "msg": urn_photo, "at": m.delivered_at, "idx": part.index });
        let got = li.download(&source).await.expect("download");
        assert!(got.len() > 1000, "download too small");
        println!("linkedin live: photo downloaded ({} bytes, JPEG: {})", got.len(), got.starts_with(&[0xFF, 0xD8]));

        let edited = li.send_text(&room, &room, "Je regarde le dossier ce soir", &[], None).await.expect("send to edit");
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        li.edit(&edited, "Je regarde le dossier demain matin plutôt").await.expect("edit");
        println!("linkedin live: edit ok");
        let gone = li.send_text(&room, &room, "oups, mauvaise discussion", &[], None).await.expect("send to recall");
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        li.recall(&gone).await.expect("recall");
        println!("linkedin live: recall ok");

        println!("linkedin live: WAITING for an incoming message with the token");
        let t1 = std::time::Instant::now();
        while count(&li, &token) == 0 && t1.elapsed().as_secs() < 120 {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
        let got_rt = count(&li, &token) > 0;
        println!("linkedin live: realtime message received: {got_rt} (after {:.1} s)", t1.elapsed().as_secs_f32());
        assert!(got_rt, "the incoming message never arrived");

        // Older messages: the chat's room in the inbox, then one page further back.
        let (room_id, _, _) = li.inbox.rooms_of(&["linkedin"]).into_iter().find(|(r, _, _)| li.inbox.portal(r).is_some_and(|p| p.2 == room)).expect("the chat's room");
        let in_room = |li: &Li| -> i64 { li.inbox.db().query_row("SELECT count(*) FROM event WHERE room_id = ?1 AND type = 'm.room.message'", [&room_id], |r| r.get(0)).unwrap_or(0) };
        let before = in_room(&li);
        li.want_older(&room_id, &room);
        let t2 = std::time::Instant::now();
        while in_room(&li) == before && t2.elapsed().as_secs() < 20 {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
        println!("linkedin live: older messages: {before} -> {} in the room", in_room(&li));

        // Optional second step: an incoming reaction and an incoming photo (LINKEDIN_WAIT_MEDIA).
        if var("LINKEDIN_WAIT_MEDIA").is_some() {
            tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            let reactions = |li: &Li| -> i64 { li.inbox.db().query_row("SELECT count(*) FROM reaction WHERE room_id = ?1", [&room_id], |r| r.get(0)).unwrap_or(0) };
            let images = |li: &Li| -> i64 { li.inbox.db().query_row("SELECT count(*) FROM event WHERE room_id = ?1 AND content LIKE '%m.image%'", [&room_id], |r| r.get(0)).unwrap_or(0) };
            let (r0, i0) = (reactions(&li), images(&li));
            println!("linkedin live: WAITING2 for a reaction and a photo");
            let t3 = std::time::Instant::now();
            while (reactions(&li) == r0 || images(&li) == i0) && t3.elapsed().as_secs() < 150 {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
            println!("linkedin live: reaction received: {}, photo received: {}", reactions(&li) > r0, images(&li) > i0);
            let source: Option<String> = li.inbox.db().query_row("SELECT source FROM rs_media WHERE room_id = ?1 ORDER BY rowid DESC LIMIT 1", [&room_id], |r| r.get(0)).ok();
            if let Some(src) = source.and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
                match li.download(&src).await {
                    Ok(b) => println!("linkedin live: incoming photo downloaded ({} bytes, JPEG: {}, PNG: {})", b.len(), b.starts_with(&[0xFF, 0xD8]), b.starts_with(&[0x89, b'P'])),
                    Err(e) => println!("linkedin live: incoming photo download failed: {e}"),
                }
            }
            assert!(reactions(&li) > r0 && images(&li) > i0, "the reaction or the photo never arrived");
        }
        li.disconnect();
    }

    fn chrono_now_ms() -> i64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
    }
}
