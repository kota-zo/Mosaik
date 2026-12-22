//! Instagram for the engine: direct messages and the rest of instagram.com the app shows
//! (stories, notes, profiles, requests), through the web app's own calls with the user's
//! instagram.com session (cookies from the app's login page).
//!
//! Our own client, written from what instagram.com does in a browser (lab/ig-map). Messages
//! come as they happen on instagram.com's sync socket (ig/sync.rs), each one bringing a read
//! of its thread; the inbox is read every few seconds while that socket is down, and once a
//! minute otherwise.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::engine::EngineError;
use crate::inbox::{Inbox, NewMessage, now_ms};
use crate::instagram::{between, jazoest, join_cookies, offline_id, parse_cookies, radix36, update_cookies, uuid4};

mod rt;
/// Typing sent, groups, blocking, deleting a conversation.
pub(crate) mod manage;
/// Direct messages as they happen (the gateway's sync socket).
mod sync;

/// Instagram's realtime parsers, for the fuzz test.
#[cfg(test)]
pub(crate) mod fuzz {
    pub fn operations(b: &[u8]) -> usize {
        super::sync::operations(b).len()
    }
    pub fn json_in(b: &[u8]) -> bool {
        super::rt::json_in(b).is_some()
    }
}
/// The user's own reading on other devices, from the thread list.
mod read_sync;
/// The web device (mid, ig_did, datr) each account logs in from, kept across its logins.
pub(crate) mod device;
/// A native Instagram Android client (i.instagram.com, IGT:2 token), next to the web one.
/// Behind its own flag while it is built, so web sessions keep working.
pub(crate) mod native;
/// An account logged in as the Android app (a login typed in Mosaik), run on the app's API instead of the web.
mod native_sync;
/// Chats read by the web client before a login as the app: their people and messages kept once.
mod web_to_app;
/// Muted, pinned and "unread", both ways.
pub(crate) mod chat_state;
/// Stories with music, mentions and close friends.
pub(crate) mod story;
/// Group polls put back together from instagram.com's poll lines.
pub(crate) mod poll_log;
/// Calls (Meta's call server, WebRTC audio).
#[path = "ig_call.rs"]
pub(crate) mod call;

pub const NET: &str = "instagram";
pub(crate) const APP_ID: &str = crate::client_id::IG_WEB_APP_ID;
pub(crate) const ASBD_ID: &str = crate::client_id::IG_ASBD_ID;
/// Pages without their tokens in a row (about a quarter of an hour of tries) before the
/// account stops and asks to log in again.
const MAX_PAGE_FAILS: u32 = 5;
/// How often the loop looks whether the inbox is due (a look costs nothing).
const POLL: Duration = Duration::from_secs(6);
/// The inbox read's pace while the sync socket is down: messages still come, at a pace a
/// page left open could have.
const DOWN_POLL_MS: i64 = 30_000;
/// The inbox read's pace while the sync socket brings messages: a safety net only, as
/// instagram.com's own page never reads its inbox again while its socket is up.
const LIVE_POLL_MS: i64 = 20 * 60_000;

// Doc IDs of the web client (lab/ig-map/FEATURES.md, Nov. 2026). A failing call names the
// friendly name, to capture again when Instagram ships a new build.
pub const DOC_INBOX: (&str, &str) = ("PolarisDirectInboxQuery", "28881837051457834");
/// The next pages of the chat list (the inbox query gives the first one).
pub const DOC_THREAD_LIST: (&str, &str) = ("IGDThreadListOffMsysPaginationQuery", "29461858216751557");
/// Changed by instagram.com by 21 Nov 2026 (lab/ig-map2); same answer as the one before.
pub const DOC_THREAD: (&str, &str) = ("IGDThreadDetailQuery", "40139187875726817");
/// Older pages of a thread, as the web client asks while scrolling up (captured 6 Dec 2026,
/// with its new variable; same answer).
pub const DOC_OLDER: (&str, &str) = ("IGDMessageListOffMsysQuery", "29761934236781003");
pub const DOC_SEND: (&str, &str) = ("IGDirectTextSendMutation", "28737274835943013");
pub const DOC_SEND_MEDIA: (&str, &str) = ("IGDirectMediaSendMutation", "28887524104237595");
pub const DOC_EDIT: (&str, &str) = ("IGDirectEditMessageMutation", "28951492551202915");
pub const DOC_REACT: (&str, &str) = ("IGDirectReactionSendMutation", "28788023287533800");
pub const DOC_READ: (&str, &str) = ("useIGDMarkThreadAsReadMutation", "27399783383056109");
pub const DOC_UNSEND: (&str, &str) = ("IGDMessageUnsendDialogOffMsysMutation", "26948700068153789");
pub const DOC_PIN: (&str, &str) = ("useIGDPinMessageOffMsysMutation", "27027218840244998");
pub const DOC_UNPIN: (&str, &str) = ("useIGDUnpinMessageOffMsysMutation", "26919110827778778");
pub const DOC_REQUESTS: (&str, &str) = ("PolarisDirectMessageRequestQuery", "30071460809109024");
pub const DOC_ACCEPT: (&str, &str) = ("useIGDirectAcceptMessageRequestMutation", "36571001125823973");
pub const DOC_DELETE_THREAD: (&str, &str) = ("IGDInboxInfoDeleteThreadDialogOffMsysMutation", "35352443081068612");
pub const DOC_TRAY: (&str, &str) = ("IGDInboxTrayQuery", "29231580869776032");
pub const DOC_NOTE_CREATE: (&str, &str) = ("usePolarisCreateInboxTrayItemSubmitMutation", "28592645767037889");
pub const DOC_NOTE_DELETE: (&str, &str) = ("usePolarisDeleteInboxTrayItemSubmitMutation", "28419182984337833");
pub const DOC_PROFILE: (&str, &str) = ("PolarisProfilePageContentQuery", "40158838120366999");
pub const DOC_POSTS: (&str, &str) = ("PolarisProfilePostsQuery", "30543471925243353");
pub const DOC_POSTS_PAGE: (&str, &str) = ("PolarisProfilePostsTabContentQuery_connection", "29597370573235791");
pub const DOC_PROFILE_REELS: (&str, &str) = ("PolarisProfileReelsTabContentQuery", "28280418711631396");
pub const DOC_PROFILE_TAGGED: (&str, &str) = ("PolarisProfileTaggedTabContentQuery", "29179217291735675");
pub const DOC_SEARCH: (&str, &str) = ("PolarisSearchBoxRefetchableQuery", "27706427925724183");
pub const DOC_HIGHLIGHTS: (&str, &str) = ("PolarisProfileStoryHighlightsTrayContentQuery", "26970053832668570");
pub const DOC_STORY_SEEN: (&str, &str) = ("PolarisStoriesV3SeenMutation", "26234228992942885");
pub const DOC_STORY_LIKE: (&str, &str) = ("usePolarisStoriesV4LikeMutationLikeMutation", "26938887309082050");
pub const DOC_STORY_UNLIKE: (&str, &str) = ("usePolarisStoriesV4LikeMutationUnlikeMutation", "26510485515280697");
// Reels, likes, comments and reposts, as instagram.com sends them (captured 29 Nov 2026).
pub const DOC_CLIPS_FEED: (&str, &str) = ("PolarisClipsTabDesktopPaginationQuery", "40197976026515010");
pub const DOC_MEDIA_LIKE: (&str, &str) = ("usePolarisLikeMediaXIGLikeMutation", "27182485238052618");
pub const DOC_MEDIA_UNLIKE: (&str, &str) = ("usePolarisLikeMediaXIGUnlikeMutation", "27345296031770102");
pub const DOC_COMMENTS: (&str, &str) = ("PolarisPostCommentsContainerQuery", "28967752479583802");
pub const DOC_COMMENTS_PAGE: (&str, &str) = ("PolarisPostCommentsPaginationQuery", "29250323357962155");
pub const DOC_CHILD_COMMENTS: (&str, &str) = ("PolarisPostChildCommentsQuery", "29474154138887404");
pub const DOC_COMMENT_SUBMIT: (&str, &str) = ("usePolarisCommentSubmitMutation", "30184188691181526");
pub const DOC_COMMENT_DELETE: (&str, &str) = ("usePolarisPostDeleteCommentMutation", "27034318419564986");
pub const DOC_COMMENT_LIKE: (&str, &str) = ("usePolarisCommentLikeMutation", "25746541371686622");
pub const DOC_COMMENT_UNLIKE: (&str, &str) = ("usePolarisCommentUnlikeMutation", "26466515576331833");
pub const DOC_REPOST: (&str, &str) = ("usePolarisCreateMediaRepostMutation", "27933176649688558");
pub const DOC_UNREPOST: (&str, &str) = ("usePolarisDeleteMediaRepostMutation", "26656683127335602");
/// Who liked a post or reel (the dialog under its likes; one page of up to about a hundred).
pub const DOC_LIKERS: (&str, &str) = ("PolarisPostLikedByListDialogQuery", "28992206833783970");
/// Voting in a group chat's poll, and making one. Their names and numbers are only seen in the
/// browser's network panel while doing it on instagram.com (filter `graphql`, then the request's
/// `fb_api_req_friendly_name` and `doc_id`): left empty until they have been read there, and the
/// app offers neither while they are.
pub const DOC_POLL_VOTE: (&str, &str) = ("IGDirectPollVoteMutation", "");
pub const DOC_POLL_CREATE: (&str, &str) = ("IGDirectPollCreateMutation", "");

/// Whether the app may vote in an Instagram poll, and make one (see [DOC_POLL_VOTE]).
pub(crate) fn poll_calls_known() -> (bool, bool) {
    (!DOC_POLL_VOTE.1.is_empty(), !DOC_POLL_CREATE.1.is_empty())
}

type R<T> = Result<T, EngineError>;

fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::msg(e.to_string())
}

#[derive(Default, Clone)]
struct Session {
    cookies: BTreeMap<String, String>,
    user_agent: String,
    fb_dtsg: String,
    lsd: String,
    /// The viewer's messaging ID (interop_messaging_user_fbid): tells our messages apart.
    me: String,
    device: String,
    /// The viewer's Instagram ID (ds_user_id), the "av" field.
    user_id: String,
    /// The viewer's FBID (PolarisViewer.data.fbid): the calls' actor ID.
    actor: String,
    revision: String,
    haste_session: String,
    hsi: String,
    spin_t: String,
    ajax: String,
    req: u32,
}

/// The wait before connecting again after [fails] failed connections in a row.
/// The count of failed tries a consent question starts at: its first look again is a quarter
/// of an hour later ([retry_wait]).
const CONSENT_FIRST_FAILS: u32 = 5;

fn retry_wait(fails: u32) -> Duration {
    let secs = 30u64.saturating_mul(1u64 << fails.saturating_sub(1).min(6)).min(1_800);
    crate::client_id::jitter(Duration::from_secs(secs), 0.2)
}

/// Whether a page's path is instagram.com's login (or logout) page.
fn is_login_url(path: &str) -> bool {
    path.starts_with("/accounts/login") || path.starts_with("/accounts/logout")
}

/// Whether a page's path is one where instagram.com wants the account checked by its owner:
/// a challenge or checkpoint, its "automated behaviour" warning, a contact point to confirm,
/// a consent, a suspension. Nothing is asked again after one (asking again is what an
/// automated client does): the user answers it on Instagram and logs in again here.
fn is_verification_url(path: &str) -> bool {
    let p = format!("/{}/", path.trim_matches('/'));
    ["/challenge/", "/checkpoint/", "/auth_platform/"].iter().any(|k| p.contains(k))
        || ["/accounts/scraping_warning/", "/accounts/suspended/", "/accounts/disabled/", "/accounts/update_risky_contactpoint/", "/consent/", "/privacy/consent/", "/terms/unblock/"]
            .iter()
            .any(|k| p.starts_with(k))
}

/// Whether a page is one of Meta's consent questions (ads and data in the EU and Switzerland:
/// "subscribe without ads or use it free with ads", new terms). The session stays good: the
/// account waits for the user's answer in Instagram, it is not checked.
fn is_consent_url(path: &str) -> bool {
    let p = format!("/{}/", path.trim_matches('/'));
    ["/consent/", "/privacy/consent/", "/terms/unblock/"].iter().any(|k| p.starts_with(k))
}

/// What the app says while Instagram waits for a consent answer.
const CONSENT_WAIT: &str = "Instagram is asking you a question about ads or its terms: answer it in Instagram, then Mosaik connects again";

/// Whether an API or GraphQL answer says the same as [is_verification_url].
fn is_verification_answer(body: &str) -> bool {
    ["challenge_required", "checkpoint_required", "scraping_warning", "\"checkpoint_url\"", "\"challenge\":{"].iter().any(|k| body.contains(k))
}

/// A redirect's target on instagram.com (None elsewhere: never followed).
fn redirect_target(location: &str) -> Option<url::Url> {
    if location.starts_with('/') && !location.starts_with("//") {
        instagram_url(&format!("https://www.instagram.com{location}"))
    } else {
        instagram_url(location)
    }
}

/// Where a page landed.
#[derive(Debug, PartialEq)]
enum Landing {
    Page,
    /// instagram.com's login page: the session is over.
    Login,
    /// A page where instagram.com wants the account checked (its path).
    Verify(String),
}

#[derive(Default)]
struct Inner {
    session: Option<Session>,
    running: bool,
    synced: bool,
    error: String,
    /// The typing socket's queue, while it is open (ig/manage.rs).
    typing_tx: Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>,
    /// The app's realtime connection's queue while it is up (an account logged in as the app,
    /// native/realtime.rs); dropped on disconnecting, which closes the connection.
    native_rt: Option<native::realtime::RtTx>,
    /// The sync sequence number of the last inbox read, and when it was read (ms).
    iris_seq: (i64, i64),
    /// The sync socket is subscribed: the inbox is read only as a fallback.
    live: bool,
    /// Inbox reads since connecting (every fourth one reads recent chats again).
    polls: u32,
    /// When the session is (or was last) checked again after a refused call (ms), so a burst
    /// of 401s checks it once every 5 min; per account, so one account's 401 doesn't hide
    /// another's.
    expired_checked: i64,
    /// A new connection is planned (after a refused call, a failed page or a page without
    /// its tokens): only one at a time.
    retry_pending: bool,
    /// Connections that failed in a row, for the wait before the next one.
    retry_fails: u32,
    /// Pages without their tokens in a row (see MAX_PAGE_FAILS).
    page_fails: u32,
    /// Disconnected on purpose (paused, logged out): nothing planned connects it again.
    stopped: bool,
    /// An inbox read asked by the sync socket is about to start: more asks join it.
    poll_queued: bool,
    /// The inbox's first page as the last inbox read gave it (when, mailbox ID, page_info):
    /// the older chats go on from it instead of asking for the same page again.
    first_page: Option<(i64, String, Value)>,
    /// The accounts whose stories this account opened last, and when (ms): a story watched
    /// in ghost mode is filed under the account that showed it.
    story_owners: std::collections::HashMap<String, i64>,
    /// When the session's cookies were last written to the settings (ms).
    cookies_saved: i64,
    /// The app's API client while an account logged in as the Android app is connected
    /// (native_sync.rs); `session` stays None then: there is no web session.
    native: Option<Arc<native::Native>>,
}

#[derive(Clone)]
pub struct Ig {
    inbox: Arc<Inbox>,
    /// The account's slot (several Instagram accounts: see accounts.rs).
    slot: u32,
    inner: Arc<Mutex<Inner>>,
    http: wreq::Client,
    /// Bumped when the phone changes networks: the sockets open again at once.
    net: Arc<tokio::sync::watch::Sender<u64>>,
}

impl Ig {
    pub fn new(inbox: Arc<Inbox>, slot: u32) -> Self {
        let _ = inbox.db().execute_batch(
            "CREATE TABLE IF NOT EXISTS ig_seen_here (owner TEXT PRIMARY KEY, upto INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS ig_share (code TEXT PRIMARY KEY, data TEXT NOT NULL, ts INTEGER NOT NULL);",
        );
        let browser = crate::client_id::peek_browser(&inbox, &crate::accounts::slot_key("ig", slot, "browser"), crate::client_id::network_platform(NET));
        // A call sent to a page where instagram.com wants the account checked, or to its login
        // page, is not followed there: its answer says so (see `redirected_to_check`).
        let policy = wreq::redirect::Policy::custom(|a| {
            let path = a.uri.path();
            if is_verification_url(path) || is_login_url(path) {
                a.stop()
            } else if a.previous.len() > 5 {
                a.error("Instagram sent too many redirects")
            } else {
                a.follow()
            }
        });
        let http = crate::chrome_net::client(browser).redirect(policy).timeout(Duration::from_secs(40)).build().expect("http client");
        let ig = Self { inbox, slot, inner: Arc::new(Mutex::new(Inner::default())), http, net: Arc::new(tokio::sync::watch::channel(0).0) };
        ig.settle_old_polls();
        ig
    }

    /// The phone changed networks: the sockets opened on the old one may be dead without
    /// knowing it, and the waits may have grown during the gap. Each socket loop opens a new
    /// socket at once and the inbox is read again.
    pub fn network_changed(&self) {
        self.net.send_modify(|v| *v = v.wrapping_add(1));
    }

    pub(crate) fn net_watch(&self) -> tokio::sync::watch::Receiver<u64> {
        self.net.subscribe()
    }

    /// Whether the account's loops run (connected once since the app started).
    pub fn is_running(&self) -> bool {
        self.lock().running
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// This account's setting key ("ig.cookies", "ig#2.cookies").
    pub(crate) fn skey(&self, name: &str) -> String {
        crate::accounts::slot_key("ig", self.slot, name)
    }

    /// The browser instagram.com is used in, kept with the account (client_id.rs): the login
    /// page, every request and the sockets name it.
    pub(crate) fn browser(&self) -> crate::client_id::Browser {
        crate::client_id::account_browser(&self.inbox, &self.skey("browser"), crate::client_id::network_platform(NET))
    }

    pub fn paired(&self) -> bool {
        if self.native_mode() {
            return self.inbox.setting(&self.skey("native.token")).is_some_and(|t| !t.is_empty());
        }
        self.inbox.setting(&self.skey("cookies")).is_some_and(|c| c.contains("sessionid="))
    }

    /// The account's Instagram ID.
    pub fn me(&self) -> Option<String> {
        self.inbox.setting(&self.skey("user_id")).filter(|s| !s.is_empty())
    }

    pub fn my_name(&self) -> String {
        self.inbox.setting(&self.skey("username")).unwrap_or_default()
    }

    pub fn bridge_state(&self) -> &'static str {
        let i = self.lock();
        if i.session.is_some() || i.native.is_some() {
            "CONNECTED"
        } else if !i.error.is_empty() {
            if self.paired() { "TRANSIENT_DISCONNECT" } else { "BAD_CREDENTIALS" }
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

    /// Connects with the cookies of an instagram.com login ("name=value; …"), or the saved ones.
    /// An account logged in as the Android app (a login typed in Mosaik) connects on the app's API instead.
    pub async fn connect(&self, cookies: Option<String>) -> R<()> {
        // A new login starts its count of failed pages again.
        if cookies.as_ref().is_some_and(|c| !c.trim().is_empty()) {
            self.lock().page_fails = 0;
            // A web login replaces an earlier one as the app.
            if self.native_mode() {
                self.set_native_mode(false);
            }
        } else if self.native_mode() {
            return self.connect_native().await;
        }
        let cookies = cookies.filter(|c| !c.trim().is_empty()).or_else(|| self.inbox.setting(&self.skey("cookies"))).unwrap_or_default();
        let jar = parse_cookies(&cookies);
        if !jar.contains_key("sessionid") {
            return Err(err("not logged in to Instagram"));
        }
        let device = self.inbox.setting(&self.skey("device")).filter(|d| !d.is_empty()).unwrap_or_else(|| {
            let d = uuid4();
            self.inbox.set_setting(&self.skey("device"), &d);
            d
        });
        self.lock().stopped = false;
        let mut s = Session { cookies: jar, user_agent: self.browser().user_agent(), device, ..Default::default() };
        let (html, landing) = match self.get_page(&mut s, "https://www.instagram.com/direct/inbox/").await {
            Ok((_, Landing::Verify(path))) => return Err(self.stop_for(&path)),
            Ok(h) => h,
            Err(e) => {
                self.lock().error = e.to_string();
                self.changed();
                self.connect_later();
                return Err(e);
            }
        };
        s.fb_dtsg = between(&html, "\"DTSGInitialData\",[],{\"token\":\"", "\"").unwrap_or_default();
        s.lsd = between(&html, "\"LSD\",[],{\"token\":\"", "\"").unwrap_or_default();
        s.revision = between(&html, "\"client_revision\":", ",").unwrap_or_default();
        s.haste_session = between(&html, "\"haste_session\":\"", "\"").unwrap_or_default();
        s.hsi = between(&html, "\"hsi\":\"", "\"").unwrap_or_default();
        s.spin_t = between(&html, "\"__spin_t\":", ",").unwrap_or_default();
        s.ajax = between(&html, "\"rollout_hash\":\"", "\"").unwrap_or_default();
        s.user_id = s.cookies.get("ds_user_id").cloned().unwrap_or_default();
        s.actor = html.find("\"PolarisViewer\"").and_then(|i| between(crate::client_id::head(&html[i..], 4000), "\"fbid\":\"", "\"")).unwrap_or_default();
        log::info!("instagram: page config: actor ID {}", if s.actor.is_empty() { "missing" } else { "found" });
        if s.fb_dtsg.is_empty() {
            if landing == Landing::Login {
                // instagram.com showed its login page: the session is over.
                self.lock().error = "Instagram asked to log in again".into();
                self.inbox.set_setting(&self.skey("cookies"), "");
                self.changed();
                return Err(err("Instagram asked to log in again"));
            }
            // A page that speaks of a check of the account, served in place: as its redirect.
            let title = between(&html, "<title", "</title>").map(|t| t.rsplit('>').next().unwrap_or("").trim().to_string()).unwrap_or_default();
            log::warn!("instagram: page without its tokens ({} bytes, title {title:?})", html.len());
            if ["/challenge/", "checkpoint_url", "scraping_warning", "/accounts/suspended/"].iter().any(|k| html.contains(k)) {
                self.verify_required("a page asking for a check");
                return Err(err("Instagram wants to check the account: open Instagram, then log in again"));
            }
            // Another page (a rate limit, a new layout): the session is kept and tried again
            // later, waiting longer each time; a few times only, then the user logs in again
            // (loading a page that never works, again and again, is what a bot does).
            let fails = {
                let mut i = self.lock();
                i.page_fails += 1;
                i.page_fails
            };
            if fails >= MAX_PAGE_FAILS {
                self.verify_required("pages without tokens");
                return Err(err("Instagram wants to check the account: open Instagram, then log in again"));
            }
            self.lock().error = "Instagram didn't answer as expected".into();
            self.changed();
            self.connect_later();
            return Err(err("Instagram didn't answer as expected"));
        }
        if let Some(name) = between(&html, "\"username\":\"", "\"")
            && self.inbox.setting(&self.skey("username")).unwrap_or_default().is_empty() {
                self.inbox.set_setting(&self.skey("username"), &name);
            }
        self.inbox.set_setting(&self.skey("cookies"), &join_cookies(&s.cookies));
        self.inbox.set_setting(&self.skey("user_id"), &s.user_id);
        // The browser's device, for this account's next login (device.rs).
        let username = self.inbox.setting(&self.skey("username")).unwrap_or_default();
        device::remember(&self.inbox, self.slot, &username, &device::of_cookies(s.cookies.iter().map(|(k, v)| (k.as_str(), v.as_str()))));
        {
            let mut i = self.lock();
            i.session = Some(s);
            i.error.clear();
            i.retry_fails = 0;
            i.page_fails = 0;
        }
        self.changed();
        let start = {
            let mut i = self.lock();
            let start = !i.running;
            i.running = true;
            start
        };
        if start {
            // Run the initial inbox sync immediately in the background so the login screen
            // closes right away once Instagram confirms the session cookies.
            let me = self.clone();
            tokio::spawn(async move {
                let mut net = me.net_watch();
                if let Err(e) = me.poll_once().await {
                    log::warn!("instagram first sync: {e}");
                }
                me.lock().synced = true;
                let older = me.clone();
                tokio::spawn(async move { older.older_threads().await });
                // Who is active and who is typing, as instagram.com hears it.
                let rt = me.clone();
                tokio::spawn(async move { rt.realtime().await });
                // Messages as they happen (the inbox below becomes the fallback).
                let live = me.clone();
                tokio::spawn(async move { live.live_sync().await });
                // Calls: the signalling socket stays open, as instagram.com's pages keep it.
                me.start_call_signaling();
                // Who is active now comes from the realtime socket (its presence stream), as on
                // instagram.com: never asked for over HTTP.
                let mut polled = now_ms();
                // Failed reads wait longer each time (up to 5 min), as the website's retries do.
                let mut backoff = crate::client_id::Backoff::new(POLL, Duration::from_secs(300));
                loop {
                    let moved = crate::client_id::wait_or_network(&mut net, crate::client_id::jitter(POLL, 0.2)).await;
                    if me.lock().session.is_none() {
                        break;
                    }
                    if moved {
                        // A new network: the inbox is read now, whatever the sockets say.
                        backoff.ok();
                        polled = 0;
                    }
                    // While the sync socket brings messages, the inbox is read only now and then
                    // (and on a new network); while it is down, every 30 s or so.
                    let pace = if me.lock().live { LIVE_POLL_MS } else { DOWN_POLL_MS };
                    if now_ms() - polled >= crate::client_id::jitter(Duration::from_millis(pace as u64), 0.2).as_millis() as i64 {
                        polled = now_ms();
                        match me.poll_once().await {
                            Ok(_) => backoff.ok(),
                            Err(e) => {
                                log::warn!("instagram poll: {e}");
                                if crate::client_id::wait_or_network(&mut net, backoff.fail_for(&e.to_string())).await {
                                    backoff.ok();
                                }
                            }
                        }
                    }
                }
                me.lock().running = false;
            });
        }
        Ok(())
    }

    /// An ID of the account's own kept from Instagram (`name`: native.fbid, fbid_v2), if it was
    /// read for the account this slot holds now. It is kept with the account it belongs to: a
    /// slot whose account changed once went on calling under the previous one's ID, and
    /// Instagram left every JOIN unanswered.
    pub(crate) fn own_id_kept(&self, name: &str) -> Option<String> {
        let me = self.me()?;
        let kept = self.inbox.setting(&self.skey(name))?;
        let (of, id) = kept.split_once(':')?;
        (of == me && !id.is_empty()).then(|| id.to_string())
    }

    pub(crate) fn keep_own_id(&self, name: &str, id: &str) {
        if let Some(me) = self.me() {
            self.inbox.set_setting(&self.skey(name), &format!("{me}:{id}"));
        }
    }

    pub fn disconnect(&self) {
        {
            let mut i = self.lock();
            i.session = None;
            i.native = None;
            i.native_rt = None;
            i.stopped = true;
        }
        self.changed();
    }

    pub fn logout(&self) {
        {
            let mut i = self.lock();
            i.session = None;
            i.native = None;
            i.native_rt = None;
            i.stopped = true;
        }
        // The native login's phone stays with the slot (a new login comes from the same phone);
        // another slot loses all its keys below, so it is put back after.
        let phone_key = self.skey("native.device");
        let phone = self.inbox.setting(&phone_key);
        // Its session and what it kept here (posts and reels seen, its browser), only its own.
        crate::accounts::forget_settings(
            &self.inbox,
            "ig",
            self.slot,
            // The native login's session and mode go too.
            &[
                "cookies", "user_id", "username", "mypic", "fbid", "device", "rt_device", "browser", "older_threads_at", "posts", "reels",
                "native.token", "native.mid", "native.rur", "native.www_claim", "native.older_inbox", "native.rt_phone", "mode", "web_ended",
                // Whom the calls and some mutations say we are: the next account has its own.
                "native.fbid", "fbid_v2",
            ],
            &["repost"],
        );
        if let Some(phone) = phone.filter(|p| !p.is_empty()) {
            self.inbox.set_setting(&phone_key, &phone);
        }
        self.changed();
    }

    /// The page's HTML and where it landed. Redirects are followed one by one, as a browser
    /// does, with the cookies each one sets (a redirect that sets a cookie and comes back
    /// would otherwise loop), and stop at the login page or at a page where instagram.com
    /// wants the account checked: those are never loaded.
    async fn get_page(&self, s: &mut Session, url: &str) -> R<(String, Landing)> {
        let mut url = url.to_string();
        for _ in 0..6 {
            let resp = crate::chrome_net::navigate(self.http.get(&url), "none")
                .redirect(wreq::redirect::Policy::none())
                .header("cookie", join_cookies(&s.cookies))
                .header("user-agent", &s.user_agent)
                .header("accept-language", self.accept_language())
                .headers(crate::client_id::site_hints_for(&s.user_agent))
                .send()
                .await
                .map_err(err)?;
            update_cookies(&mut s.cookies, &resp);
            let path = resp.uri().path().to_string();
            if is_verification_url(&path) {
                return Ok((String::new(), Landing::Verify(path)));
            }
            if is_login_url(&path) {
                return Ok((String::new(), Landing::Login));
            }
            if resp.status().is_redirection() {
                let Some(next) = resp.headers().get("location").and_then(|l| l.to_str().ok()).and_then(redirect_target) else {
                    return Err(err("Instagram sent a page that goes nowhere"));
                };
                if is_verification_url(next.path()) {
                    return Ok((String::new(), Landing::Verify(next.path().to_string())));
                }
                if is_login_url(next.path()) {
                    return Ok((String::new(), Landing::Login));
                }
                url = next.to_string();
                continue;
            }
            return Ok((resp.text().await.map_err(err)?, Landing::Page));
        }
        Err(err("Instagram sent too many redirects"))
    }

    /// Whether a call's answer is a redirect to a page where instagram.com wants the account
    /// checked (then [verify_required] has stopped everything) or to its login page (then
    /// the session is checked again).
    fn redirected_to_check(&self, resp: &wreq::Response) -> Option<EngineError> {
        if !resp.status().is_redirection() {
            return None;
        }
        let next = resp.headers().get("location").and_then(|l| l.to_str().ok()).and_then(redirect_target)?;
        let path = next.path();
        if is_verification_url(path) {
            Some(self.stop_for(path))
        } else if is_login_url(path) {
            self.expired();
            Some(err("Instagram asked to log in again"))
        } else {
            None
        }
    }

    /// A page that stops the account: a consent question (the session is kept and tried
    /// again later) or a check of the account ([verify_required]). The error to return.
    fn stop_for(&self, path: &str) -> EngineError {
        if is_consent_url(path) {
            self.consent_required(path);
            err(CONSENT_WAIT)
        } else {
            self.verify_required(path);
            err("Instagram wants to check the account: open Instagram, then log in again")
        }
    }

    /// Meta asks the account a consent question ([is_consent_url]). Only its owner answers it,
    /// in Instagram: the session is kept, nothing is sent meanwhile, and Mosaik looks again
    /// now and then (a quarter of an hour, then longer), never the question's page itself.
    fn consent_required(&self, path: &str) {
        log::warn!("instagram: instagram.com asks a consent question ({path}): waiting for the user's answer");
        {
            let mut i = self.lock();
            i.session = None;
            i.error = CONSENT_WAIT.into();
            i.retry_fails = i.retry_fails.max(CONSENT_FIRST_FAILS);
        }
        self.changed();
        self.connect_later();
    }

    /// The account leaves instagram.com's web client for the login as the Android app: its web
    /// session is no longer used. As after an expired session ([verify_required]), it stops,
    /// its chats and its ID stay, and a new login fills its slot again; until then the account
    /// list shows it as to reconnect ([web_ended]). False (nothing done) for an account
    /// logged in as the app, or without an ID.
    pub fn end_web_session(&self) -> bool {
        if self.native_mode() || self.me().is_none() {
            return false;
        }
        log::info!("instagram: web session ended, to log in again as the app");
        {
            let mut i = self.lock();
            i.session = None;
            i.stopped = true;
            i.error = "Instagram asked to log in again".into();
        }
        self.inbox.set_setting(&self.skey("cookies"), "");
        self.inbox.set_setting(&self.skey("web_ended"), "1");
        self.changed();
        true
    }

    /// Whether the account's web session was ended ([end_web_session]) and it is not logged in
    /// now. The mark stays until a logout: a login that fails halfway leaves the account
    /// listed, still to reconnect, rather than gone from the list.
    pub fn web_ended(&self) -> bool {
        !self.paired() && self.me().is_some() && self.inbox.setting(&self.skey("web_ended")).as_deref() == Some("1")
    }

    /// instagram.com wants the account checked by its owner ([is_verification_url]): every
    /// call stops and nothing is tried again on its own. The saved session goes, so the app
    /// asks to log in again, and the login page shows Instagram's check.
    fn verify_required(&self, why: &str) {
        log::warn!("instagram: instagram.com wants the account checked ({why}): stopped until logged in again");
        {
            let mut i = self.lock();
            i.session = None;
            i.stopped = true;
            i.error = "Instagram wants to check the account: open Instagram, then log in again".into();
        }
        self.inbox.set_setting(&self.skey("cookies"), "");
        self.changed();
    }

    /// The web session. Every call to instagram.com goes through here: an account logged in
    /// as the Android app has none, and is told what isn't available with it yet.
    fn session(&self) -> R<Session> {
        if let Some(s) = self.lock().session.clone() {
            return Ok(s);
        }
        self.web_only()?;
        Err(err("Instagram is not connected"))
    }

    /// Keeps the cookies instagram.com sets on its answers, and writes them to the settings:
    /// at once when the session's own ones change (sessionid, csrftoken, ds_user_id), else at
    /// most every 10 minutes. They stayed in memory only: the app started again with the
    /// cookies of the login, which Instagram no longer took once it had renewed them, and the
    /// account showed as logged out after the app was closed.
    fn keep_cookies(&self, resp: &wreq::Response) {
        let save = {
            let mut i = self.lock();
            let due = now_ms() - i.cookies_saved >= 600_000;
            let Some(s) = i.session.as_mut() else { return };
            let before = s.cookies.clone();
            update_cookies(&mut s.cookies, resp);
            cookies_to_save(&before, &s.cookies, due)
        };
        if let Some(jar) = save {
            self.lock().cookies_saved = now_ms();
            self.inbox.set_setting(&self.skey("cookies"), &jar);
        }
    }

    fn next_req(&self) -> String {
        let mut i = self.lock();
        match i.session.as_mut() {
            Some(s) => {
                s.req += 1;
                radix36(s.req)
            }
            None => "1".into(),
        }
    }

    /// The query fields instagram.com sends with its form posts.
    fn web_form(&self, s: &Session) -> Vec<(String, String)> {
        vec![
            ("av".into(), s.user_id.clone()),
            ("__d".into(), "www".into()),
            ("__user".into(), "0".into()),
            ("__a".into(), "1".into()),
            ("__req".into(), self.next_req()),
            ("__hs".into(), s.haste_session.clone()),
            ("dpr".into(), "1".into()),
            ("__ccg".into(), "EXCELLENT".into()),
            ("__rev".into(), s.revision.clone()),
            ("__hsi".into(), s.hsi.clone()),
            ("__comet_req".into(), "7".into()),
            ("fb_dtsg".into(), s.fb_dtsg.clone()),
            ("jazoest".into(), jazoest(&s.fb_dtsg)),
            ("lsd".into(), s.lsd.clone()),
            ("__spin_r".into(), s.revision.clone()),
            ("__spin_b".into(), "trunk".into()),
            ("__spin_t".into(), s.spin_t.clone()),
        ]
    }

    /// One GraphQL call of the web client; returns its "data".
    pub async fn graphql(&self, doc: (&str, &str), variables: Value) -> R<Value> {
        self.graphql_full(doc, variables).await.map(|(d, _)| d)
    }

    /// The text of the errors Instagram put next to its data (a field it refused), if any.
    fn errors_text(v: &Value) -> String {
        v.get("errors").and_then(Value::as_array).into_iter().flatten()
            .map(|e| {
                let s = |k: &str| e.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                [s("message"), s("summary"), s("description"), e.get("code").map(|c| c.to_string()).unwrap_or_default()]
                    .into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" / ")
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// A GraphQL call: its "data", and the text of any errors that came with it.
    async fn graphql_full(&self, doc: (&str, &str), variables: Value) -> R<(Value, String)> {
        self.graphql_full_at(doc, variables, "/api/graphql", "/direct/inbox/").await
    }

    /// The same at another path of instagram.com (the call page posts to /call/api/graphql/).
    async fn graphql_full_at(&self, doc: (&str, &str), variables: Value, path: &str, referer: &str) -> R<(Value, String)> {
        let s = self.session()?;
        let mut form = self.web_form(&s);
        form.push(("fb_api_caller_class".into(), "RelayModern".into()));
        form.push(("fb_api_req_friendly_name".into(), doc.0.into()));
        form.push(("server_timestamps".into(), "true".into()));
        form.push(("variables".into(), variables.to_string()));
        form.push(("doc_id".into(), doc.1.into()));
        let resp = crate::chrome_net::in_order(self.http.post(format!("https://www.instagram.com{path}")), crate::chrome_net::Order::InstagramGraphql)
            // The client hints Chrome sends with every request, as get_page and api_request
            // send them: a Chrome user agent without them stands out.
            .headers(crate::client_id::site_hints_for(&s.user_agent))
            .header("cookie", join_cookies(&s.cookies))
            .header("user-agent", &s.user_agent)
            .header("accept-language", self.accept_language())
            .header("x-csrftoken", s.cookies.get("csrftoken").cloned().unwrap_or_default())
            .header("x-fb-lsd", &s.lsd)
            .header("x-ig-app-id", APP_ID)
            .header("x-fb-friendly-name", doc.0)
            .header("x-asbd-id", ASBD_ID)
            .header("x-ig-max-touch-points", "0")
            .header("accept", "*/*")
            .header("priority", "u=1, i")
            .header("sec-fetch-site", "same-origin")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-dest", "empty")
            .header("origin", "https://www.instagram.com")
            .header("referer", format!("https://www.instagram.com{referer}"))
            .form(&form)
            .send()
            .await
            .map_err(err)?;
        self.keep_cookies(&resp);
        if let Some(e) = self.redirected_to_check(&resp) {
            return Err(e);
        }
        let status = resp.status();
        let body = resp.text().await.map_err(err)?;
        if is_verification_answer(&body) {
            self.verify_required(doc.0);
            return Err(err("Instagram wants to check the account: open Instagram, then log in again"));
        }
        let v: Value = serde_json::from_str(body.trim_start_matches("for (;;);")).map_err(|_| err(format!("{}: HTTP {status}, not JSON", doc.0)))?;
        match v.get("data") {
            Some(d) if !d.is_null() => Ok((d.clone(), Self::errors_text(&v))),
            _ => {
                let msg = v.pointer("/errors/0/message").and_then(Value::as_str).or_else(|| v.get("message").and_then(Value::as_str)).unwrap_or("no data");
                if status.as_u16() == 401 || msg.contains("login") {
                    self.expired();
                }
                Err(err(format!("Instagram ({}): {msg}", doc.0)))
            }
        }
    }

    fn expired(&self) {
        // One refused call is not always a logged-out account (Instagram answers 401 to a
        // stale token too): the session is checked again by loading instagram.com, which
        // either brings the account back or clears it for a new login. At most every 5 min.
        // A second 401 within those 5 min plans the check for when they are over, instead
        // of leaving the account stopped until the app restarts.
        let now = now_ms();
        let wait = {
            let mut i = self.lock();
            i.session = None;
            i.error = "Instagram asked to log in again".into();
            let wait = (i.expired_checked + 300_000 - now).max(3_000);
            i.expired_checked = now + wait;
            wait
        };
        self.changed();
        self.check_in(Duration::from_millis(wait as u64));
    }

    /// Plans a new connection after a failed one, waiting longer each time (30 s up to 30 min).
    fn connect_later(&self) {
        let fails = {
            let mut i = self.lock();
            i.retry_fails = i.retry_fails.saturating_add(1);
            i.retry_fails
        };
        self.check_in(retry_wait(fails));
    }

    /// Connects again with the saved session in [wait], unless one is already planned, the
    /// account was disconnected on purpose, or it is connected by then.
    fn check_in(&self, wait: Duration) {
        {
            let mut i = self.lock();
            if i.retry_pending || i.stopped {
                return;
            }
            i.retry_pending = true;
        }
        let me = self.clone();
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            self.lock().retry_pending = false;
            return;
        };
        rt.spawn(async move {
            tokio::time::sleep(wait).await;
            let go = {
                let mut i = me.lock();
                i.retry_pending = false;
                i.session.is_none() && i.native.is_none() && !i.stopped
            };
            if go && me.paired() {
                match me.connect(None).await {
                    Ok(()) => log::info!("instagram: session checked again, still valid"),
                    Err(e) => log::warn!("instagram: session checked again: {e}"),
                }
            }
        });
    }

    /// The phone's language, as a browser announces it: Instagram writes its own texts (the
    /// names it makes for groups without one, "A and B") in it, and not in the language of
    /// the country the phone is in.
    fn accept_language(&self) -> String {
        crate::client_id::accept_language()
    }

    fn api_request(&self, s: &Session, rb: wreq::RequestBuilder) -> wreq::RequestBuilder {
        let mut rb = crate::chrome_net::in_order(rb, crate::chrome_net::Order::InstagramApi)
            .headers(crate::client_id::site_hints_for(&s.user_agent))
            .header("cookie", join_cookies(&s.cookies))
            .header("user-agent", &s.user_agent)
            .header("accept", "*/*")
            .header("accept-language", self.accept_language())
            .header("x-ig-app-id", APP_ID)
            .header("x-csrftoken", s.cookies.get("csrftoken").cloned().unwrap_or_default())
            .header("x-asbd-id", ASBD_ID)
            .header("x-ig-max-touch-points", "0")
            .header("priority", "u=1, i")
            .header("x-requested-with", "XMLHttpRequest")
            .header("referer", "https://www.instagram.com/")
            .header("sec-fetch-dest", "empty")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-site", "same-origin");
        if !s.ajax.is_empty() {
            rb = rb.header("x-instagram-ajax", &s.ajax);
        }
        rb
    }

    async fn api_answer(&self, resp: wreq::Response) -> R<Value> {
        self.keep_cookies(&resp);
        if let Some(e) = self.redirected_to_check(&resp) {
            return Err(e);
        }
        let status = resp.status();
        let body = resp.text().await.map_err(err)?;
        if is_verification_answer(&body) {
            self.verify_required("an API answer");
            return Err(err("Instagram wants to check the account: open Instagram, then log in again"));
        }
        let v: Value = serde_json::from_str(body.trim_start_matches("for (;;);")).unwrap_or(Value::Null);
        if !status.is_success() {
            if status.as_u16() == 401 {
                self.expired();
            }
            return Err(match v.get("message").and_then(Value::as_str) {
                Some(m) if !m.is_empty() => err(format!("Instagram: {m}")),
                _ if status.as_u16() == 404 => err("Instagram: not found"),
                _ => err(format!("Instagram answered HTTP {status}")),
            });
        }
        if v.is_null() {
            return Err(err("unexpected answer from Instagram"));
        }
        Ok(v)
    }

    /// GET on instagram.com's /api/v1.
    pub async fn api_get(&self, path: &str, query: &[(&str, String)]) -> R<Value> {
        // Logged in as the app: the same private API, on the app's host and session.
        if let Some(n) = self.native_api() {
            return n.authed_get(path, query).await;
        }
        let s = self.session()?;
        let rb = self.api_request(&s, self.http.get(format!("https://www.instagram.com/api/v1/{path}")).query(query));
        let resp = rb.send().await.map_err(err)?;
        self.api_answer(resp).await
    }

    /// A form POST on /api/v1, as instagram.com's buttons send it.
    pub async fn api_post(&self, path: &str, form: &[(&str, String)]) -> R<Value> {
        if let Some(n) = self.native_api() {
            let mut f: Vec<(&str, String)> = form.to_vec();
            if !f.iter().any(|(k, _)| *k == "_uuid") {
                f.push(("_uuid", n.device_uuid()));
            }
            return n.authed_post_form(path, &f).await;
        }
        let s = self.session()?;
        let mut f: Vec<(String, String)> = form.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        f.push(("fb_dtsg".into(), s.fb_dtsg.clone()));
        f.push(("jazoest".into(), jazoest(&s.fb_dtsg)));
        let rb = self
            .api_request(&s, self.http.post(format!("https://www.instagram.com/api/v1/{path}")))
            .header("origin", "https://www.instagram.com")
            .form(&f);
        let resp = rb.send().await.map_err(err)?;
        self.api_answer(resp).await
    }

    /// A form POST on /api/v1 with the website's page fields (__a, __hs, lsd…), as its newer
    /// endpoints (/api/v1/web/…) want it; the answer comes in its "payload" wrapper.
    pub async fn api_post_web(&self, path: &str, form: &[(&str, String)]) -> R<Value> {
        let s = self.session()?;
        let mut f = self.web_form(&s);
        f.extend(form.iter().map(|(k, v)| (k.to_string(), v.clone())));
        let rb = self
            .api_request(&s, self.http.post(format!("https://www.instagram.com/api/v1/{path}")))
            .header("origin", "https://www.instagram.com")
            .header("x-fb-lsd", &s.lsd)
            .form(&f);
        let resp = rb.send().await.map_err(err)?;
        self.api_answer(resp).await.map(Self::unwrap_payload)
    }

    /// Raw bytes to an upload endpoint (stories), with its extra headers.
    async fn upload(&self, url: &str, body: Vec<u8>, content_type: &str, extra: &[(&str, String)]) -> R<Value> {
        let s = self.session()?;
        let mut rb = self.api_request(&s, self.http.post(url)).header("content-type", content_type).header("origin", "https://www.instagram.com");
        for (k, v) in extra {
            rb = rb.header(*k, v);
        }
        let resp = rb.body(body).timeout(Duration::from_secs(180)).send().await.map_err(err)?;
        self.api_answer(resp).await
    }

    /// Uploads a file for a direct message (the web's mercury upload); returns its attachment ID.
    async fn upload_attachment(&self, data: Vec<u8>, name: &str, mime: &str, voice: bool) -> R<String> {
        // As instagram.com uploads now (WmiStartRuploadAndGetMercuryFallback, 22 Nov 2026);
        // the older upload stays as its fallback, as on the website.
        match self.rupload(&data, name, mime, voice).await {
            Ok(id) => return Ok(id),
            Err(e) => log::warn!("instagram rupload: {e}; trying the older upload"),
        }
        self.mercury_upload(data, name, mime, voice).await
    }

    /// Uploads a file to rupload.instagram.com, as the website does for direct messages;
    /// returns its attachment ID (media_id).
    async fn rupload(&self, data: &[u8], name: &str, mime: &str, voice: bool) -> R<String> {
        let s = self.session()?;
        let (consumer, kind) = if voice {
            ("messenger_audio", "audio_type")
        } else if mime == "image/gif" {
            ("messenger_gif", "image_type")
        } else if mime.starts_with("image/") {
            ("messenger_image", "image_type")
        } else if mime.starts_with("video/") {
            ("messenger_video", "video_type")
        } else if mime.starts_with("audio/") {
            ("messenger_audio", "audio_type")
        } else {
            ("messenger_file", "file_type")
        };
        let url = format!("https://rupload.instagram.com/{consumer}/{}", uuid4());
        let resp = self
            .http
            .post(url)
            .query(&self.web_form(&s))
            .headers(crate::client_id::site_hints_for(&s.user_agent))
            .header("cookie", join_cookies(&s.cookies))
            .header("user-agent", &s.user_agent)
            .header("origin", "https://www.instagram.com")
            .header("referer", "https://www.instagram.com/")
            .header("x-ig-d", "www")
            .header("ig-u-ds-user-id", &s.user_id)
            .header(kind, if voice { "fb_voice_message" } else { "FILE_ATTACHMENT" })
            .header("offset", "0")
            .header("x-entity-length", data.len().to_string())
            .header("x-entity-name", name)
            .header("x-entity-type", mime)
            .body(data.to_vec())
            .timeout(Duration::from_secs(180))
            .send()
            .await
            .map_err(err)?;
        let status = resp.status();
        let body = resp.text().await.map_err(err)?;
        let v: Value = serde_json::from_str(body.trim_start_matches("for (;;);")).unwrap_or(Value::Null);
        let id = v.get("media_id_str").or_else(|| v.get("media_id")).map(|m| m.as_str().map(String::from).unwrap_or_else(|| m.to_string()));
        match id.filter(|i| !i.is_empty() && i != "0" && i != "null") {
            Some(id) => Ok(id),
            None => Err(err(format!("upload answered HTTP {status}: {}", v.get("debug_info").or_else(|| v.get("message")).map(|m| m.to_string()).unwrap_or_default()))),
        }
    }

    /// The upload the website used before rupload (its fallback now).
    async fn mercury_upload(&self, data: Vec<u8>, name: &str, mime: &str, voice: bool) -> R<String> {
        let s = self.session()?;
        let boundary = format!("----WebKitFormBoundary{}", &uuid4().replace('-', "")[..16]);
        let mut body = Vec::new();
        if voice {
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"voice_clip\"\r\n\r\ntrue\r\n").as_bytes());
        }
        // The file's name as one plain header value (no quote or line break of its own).
        let name: String = name.chars().map(|c| if c == '"' || c == '\\' || c.is_control() { '_' } else { c }).collect();
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"farr\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n").as_bytes());
        body.extend_from_slice(&data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let query = self.web_form(&s);
        let rb = self
            .api_request(&s, self.http.post("https://www.instagram.com/ajax/mercury/upload.php").query(&query))
            .header("content-type", format!("multipart/form-data; boundary={boundary}"))
            .header("origin", "https://www.instagram.com")
            .header("referer", "https://www.instagram.com/direct/inbox/");
        let resp = rb.body(body).timeout(Duration::from_secs(180)).send().await.map_err(err)?;
        let v = self.api_answer(resp).await?;
        let meta = v.pointer("/payload/metadata").cloned().unwrap_or(Value::Null);
        let first = meta.get(0).or_else(|| meta.get("0")).cloned().unwrap_or(Value::Null);
        for k in ["image_id", "video_id", "audio_id", "gif_id", "file_id"] {
            match &first[k] {
                Value::String(s) if !s.is_empty() && s != "0" => return Ok(s.clone()),
                Value::Number(n) if n.as_i64() != Some(0) => return Ok(n.to_string()),
                _ => {}
            }
        }
        Err(err("Instagram did not take the file"))
    }

    // ---- Inbox ----

    async fn poll_once(&self) -> R<()> {
        let deep = {
            let mut i = self.lock();
            i.polls = i.polls.wrapping_add(1);
            i.polls % 4 == 0
        };
        let device = self.session()?.device;
        let v = self
            .graphql(
                DOC_INBOX,
                json!({
                    "device_id_for_iris_subscription": device,
                    "__relay_internal__pv__IGDIsProfessionalAccountGKrelayprovider": false,
                    "__relay_internal__pv__IGDPinnedThreadsRenderEnabledGKrelayprovider": true,
                    "__relay_internal__pv__IGDMaxUnreadMessagesCountrelayprovider": 5,
                    "__relay_internal__pv__IGDThreadListActionsEnabledGKrelayprovider": true,
                }),
            )
            .await?;
        // Where the sync socket starts from (what came before is in this read).
        let seq = v
            .pointer("/get_slide_mailbox_for_iris_subscription/iris_inactive_subscription_uq_seq_id")
            .and_then(|s| s.as_str().and_then(|x| x.parse::<i64>().ok()).or_else(|| s.as_i64()))
            .unwrap_or(0);
        if seq > 0 {
            self.lock().iris_seq = (seq, now_ms());
        }
        if let Some(page) = v.pointer("/get_slide_mailbox_for_iris_subscription/threads_by_folder/page_info") {
            let mailbox = v.pointer("/get_slide_mailbox_for_iris_subscription/id").and_then(Value::as_str).unwrap_or("").to_string();
            self.lock().first_page = Some((now_ms(), mailbox, json!({ "page_info": page })));
        }
        let edges = v.pointer("/get_slide_mailbox_for_iris_subscription/threads_by_folder/edges").and_then(Value::as_array).cloned().unwrap_or_default();
        // Every chat goes in the list first (a new account's inbox shows at once), then the
        // chats to read again are read a few at a time, then the receipts over what they hold.
        let mut threads = Vec::new();
        let mut to_read = Vec::new();
        for e in &edges {
            let Some(t) = e.pointer("/node/as_ig_direct_thread") else { continue };
            if let Some(me) = t.pointer("/viewer/interop_messaging_user_fbid").and_then(Value::as_str) {
                if let Some(s) = self.lock().session.as_mut() {
                    s.me = me.to_string();
                }
                self.inbox.set_setting(&self.skey("fbid"), me);
            }
            let Some((room, key)) = self.upsert_thread(t) else { continue };
            let last = t.pointer("/slide_messages/edges/0/node/id").and_then(Value::as_str).unwrap_or("");
            // Read again on a new message, and on any other activity (a reaction, an unsent
            // or edited message), which moves the thread's activity time without a new message.
            let activity = t.get("last_activity_timestamp_ms").and_then(Value::as_str).unwrap_or("").to_string();
            let seen_key = format!("ig.act.{room}");
            let known = self.inbox.setting(&seen_key);
            if known.is_none() && !activity.is_empty() {
                // First sight: noted, not read again (a first sync would ask every thread).
                self.inbox.set_setting(&seen_key, &activity);
            }
            let moved = !activity.is_empty() && known.as_deref().is_some_and(|k| k != activity);
            // An edit doesn't move the thread's activity time: chats active in the last quarter
            // of an hour are read again every fourth poll, so edits show within a minute or so.
            let recent = activity.parse::<i64>().is_ok_and(|a| now_ms() - a < 15 * 60_000);
            if (!last.is_empty() && self.inbox.event_of(&room, last).is_none()) || moved || (deep && recent) {
                to_read.push((room.clone(), key, seen_key, activity));
            }
            threads.push((room, t));
        }
        {
            // Two at a time, each after a short random pause: a new account's first sync has
            // many chats to read, and a burst of parallel reads right at connect is what
            // Instagram limits (429, checkpoints), the more so with two accounts on one network.
            use futures_util::StreamExt;
            futures_util::stream::iter(to_read)
                .map(|(room, key, seen_key, activity)| async move {
                    tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(375), 1.0 / 3.0)).await;
                    match self.fetch_thread(&room, &key, 20).await {
                        Ok(()) => {
                            if !activity.is_empty() {
                                self.inbox.set_setting(&seen_key, &activity);
                            }
                        }
                        Err(e) => log::warn!("instagram thread: {e}"),
                    }
                })
                .buffer_unordered(2)
                .collect::<Vec<()>>()
                .await;
        }
        // Without the user's own ID (the session dropped while the chats were read), the
        // user's own read would pass for someone else's receipt: the receipts wait for the
        // next read.
        let me = self.session().map(|s| s.me).unwrap_or_default();
        for (room, t) in threads {
            // Who read up to where: the people's receipts ("Seen"), and the user's own read
            // on another device (the chat is no longer unread here).
            let marks = if me.is_empty() { Vec::new() } else { read_sync::watermarks(t) };
            for (who, ts) in marks {
                if who == me {
                    self.inbox.read_elsewhere_upto(&room, ts);
                } else {
                    self.inbox.receipt_upto(NET, &room, &who, ts);
                }
            }
            // "Mark as unread" on the phone, or its end (when it changes there).
            if let Some(m) = read_sync::marked_unread(t) {
                self.inbox.unread_mark_from_list(&room, m);
            }
            // Muted or pinned there (chat_state.rs).
            self.apply_list_state(&room, t);
        }
        Ok(())
    }

    /// The inbox's first page (mailbox ID, threads_by_folder), read on its own.
    async fn first_inbox_page(&self, device: &str) -> Option<(String, Value)> {
        let first = self
            .graphql(
                DOC_INBOX,
                json!({
                    "device_id_for_iris_subscription": device,
                    "__relay_internal__pv__IGDIsProfessionalAccountGKrelayprovider": false,
                    "__relay_internal__pv__IGDPinnedThreadsRenderEnabledGKrelayprovider": true,
                    "__relay_internal__pv__IGDMaxUnreadMessagesCountrelayprovider": 5,
                    "__relay_internal__pv__IGDThreadListActionsEnabledGKrelayprovider": true,
                }),
            )
            .await;
        let first = match first {
            Ok(v) => v,
            Err(e) => {
                log::warn!("instagram older chats: {e}");
                return None;
            }
        };
        let mailbox = first.pointer("/get_slide_mailbox_for_iris_subscription/id").and_then(Value::as_str).unwrap_or("").to_string();
        let page = first.pointer("/get_slide_mailbox_for_iris_subscription/threads_by_folder").cloned().unwrap_or(Value::Null);
        Some((mailbox, page))
    }

    /// The chats past the inbox's first page (the inbox query gives only the latest ones):
    /// the next pages are read as Instagram's web inbox does when scrolled, and each chat is
    /// added with its last message, as history (no notification). Once a day at most.
    async fn older_threads(&self) {
        let key = self.skey("older_threads_at");
        let last = self.inbox.setting(&key).and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
        if now_ms() - last < 86_400_000 {
            return;
        }
        let Ok(device) = self.session().map(|s| s.device) else { return };
        // Right after connecting, the first sync has just read the inbox's first page: it is
        // taken from there rather than asked for again.
        let kept = self.lock().first_page.take().filter(|(at, mailbox, _)| now_ms() - at < 120_000 && !mailbox.is_empty());
        let (mailbox, mut page) = match kept {
            Some((_, mailbox, page)) => (mailbox, page),
            None => match self.first_inbox_page(&device).await {
                Some(p) => p,
                None => return,
            },
        };
        let (mut pages, mut added) = (0, 0);
        loop {
            let more = page.pointer("/page_info/has_next_page").and_then(Value::as_bool).unwrap_or(false);
            let cursor = page.pointer("/page_info/end_cursor").and_then(Value::as_str).unwrap_or("").to_string();
            if !more || cursor.is_empty() || mailbox.is_empty() || pages >= 60 {
                break;
            }
            if self.lock().session.is_none() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let v = self
                .graphql(
                    DOC_THREAD_LIST,
                    json!({
                        "count": 15, "cursor": cursor, "folder": "INBOX", "id": mailbox, "newer_than_timestamp_ms": null,
                        "__relay_internal__pv__IGDPinnedThreadsRenderEnabledGKrelayprovider": true,
                        "__relay_internal__pv__IGDMaxUnreadMessagesCountrelayprovider": 5,
                        "__relay_internal__pv__IGDThreadListActionsEnabledGKrelayprovider": true,
                    }),
                )
                .await;
            page = match v {
                Ok(v) => v.pointer("/fetch__SlideMailbox/threads_by_folder").cloned().unwrap_or(Value::Null),
                Err(e) => {
                    log::warn!("instagram older chats, page {}: {e}", pages + 1);
                    return;
                }
            };
            pages += 1;
            for e in page.get("edges").and_then(Value::as_array).cloned().unwrap_or_default() {
                let Some(t) = e.pointer("/node/as_ig_direct_thread") else { continue };
                let Some((room, _)) = self.upsert_thread(t) else { continue };
                added += 1;
                self.add_nodes(&room, t, false, true);
                if let Some(activity) = t.get("last_activity_timestamp_ms").and_then(Value::as_str) {
                    self.inbox.set_setting(&format!("ig.act.{room}"), activity);
                }
            }
        }
        log::info!("instagram older chats: {pages} more pages, {added} chats");
        self.inbox.set_setting(&key, &now_ms().to_string());
    }

    /// The room of a thread (created on first sight), with its name, photo and people.
    fn upsert_thread(&self, t: &Value) -> Option<(String, String)> {
        let key = t.get("thread_key")?.as_str()?.to_string();
        let long = t.get("thread_id").and_then(Value::as_str).unwrap_or("");
        // Instagram moved threads to a new ID (thread_fbid) that sending, editing and reacting
        // now take; the thread_key stays the chat's ID here and still reads the thread.
        if let Some(fbid) = t.get("thread_fbid").and_then(Value::as_str).filter(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_digit())) {
            let k = format!("ig.fbid.{key}");
            if self.inbox.setting(&k).as_deref() != Some(fbid) {
                self.inbox.set_setting(&k, fbid);
            }
        }
        let group = t.get("is_group").and_then(Value::as_bool).unwrap_or(false);
        let users = t.get("users").and_then(Value::as_array).cloned().unwrap_or_default();
        let title = t.get("thread_title").and_then(Value::as_str).unwrap_or("");
        let first = users.first().cloned().unwrap_or(Value::Null);
        let name = if !title.is_empty() {
            title.to_string()
        } else {
            first.get("full_name").and_then(Value::as_str).filter(|s| !s.is_empty()).or_else(|| first.get("username").and_then(Value::as_str)).unwrap_or("").to_string()
        };
        let login = self.me().unwrap_or_default();
        self.adopt(&login, &key, long);
        let (room, created) = self.inbox.room_for(NET, &login, &format!("{key}|{long}"), !group, &name);
        if !name.is_empty() {
            self.inbox.set_room_field(&room, "name", &name);
        }
        // Instagram's picture links expire after a few days: the latest one each time.
        let _ = created;
        if !group
            && let Some(pic) = first.get("profile_pic_url").and_then(Value::as_str).filter(|p| !p.is_empty()) {
                let old: String = self.inbox.db().query_row("SELECT avatar FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap_or_default();
                self.inbox.set_room_field(&room, "avatar", stable_pic(&old, pic));
            }
        for u in &users {
            let fbid = u.get("interop_messaging_user_fbid").and_then(Value::as_str).unwrap_or("");
            if fbid.is_empty() {
                continue;
            }
            let uid = Inbox::user_id(NET, fbid);
            let uname = u.get("full_name").and_then(Value::as_str).filter(|s| !s.is_empty()).or_else(|| u.get("username").and_then(Value::as_str)).unwrap_or("");
            let new_pic = u.get("profile_pic_url").and_then(Value::as_str).unwrap_or("");
            let old: String = self.inbox.db().query_row("SELECT avatar FROM profile WHERE user_id=?", [&uid], |r| r.get(0)).unwrap_or_default();
            let pic = stable_pic(&old, new_pic);
            self.inbox.set_profile(&uid, uname, pic);
            self.inbox.set_member(&room, &uid, uname, pic);
            // The Instagram ID and username, for profiles and new chats.
            let igid = u.get("pk").or_else(|| u.get("id")).and_then(Value::as_str).unwrap_or("");
            let username = u.get("username").and_then(Value::as_str).unwrap_or("");
            let _ = self.inbox.db().execute(
                "UPDATE profile SET extra=json_set(extra, '$.igid', ?, '$.username', ?) WHERE user_id=?",
                rusqlite::params![igid, username, uid],
            );
        }
        Some((room, key))
    }

    /// Fills a chat from Instagram: its people and photo, and its latest messages (Instagram's
    /// first page is 20; a chat opened here asks for more, `BACKFILL`).
    pub(crate) async fn backfill(&self, room: &str, key: &str) {
        if self.native_mode() {
            if let Err(e) = self.native_backfill(room).await {
                log::warn!("instagram backfill: {e}");
            }
            return;
        }
        if let Err(e) = self.fetch_thread(room, key, BACKFILL).await {
            log::warn!("instagram backfill: {e}");
            let _ = self.fetch_thread(room, key, 20).await;
        }
        // Instagram's first page is 20 whatever is asked: a chat with few messages here gets
        // the pages before them at once (the chat screen shows them as they arrive).
        let me = self.me().unwrap_or_default();
        let room = self.inbox.db().query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id LIKE ?", rusqlite::params![NET, me, format!("{key}|%")], |r| r.get::<_, String>(0)).unwrap_or_else(|_| room.to_string());
        let here: i64 = self.inbox.db().query_row("SELECT count(*) FROM event WHERE room_id=? AND state_key IS NULL", [&room], |r| r.get(0)).unwrap_or(0);
        if here < 60 {
            self.want_older(&room);
        }
    }

    /// The theme the chat's people chose, for the chat's background and bubbles (empty: none).
    fn keep_theme(&self, room: &str, theme: &Value) {
        let variant = |t: &Value| {
            json!({
                "image": t.pointer("/thread_background_asset/url_1024").or_else(|| t.pointer("/thread_background_asset/url_480")).and_then(Value::as_str).unwrap_or_default(),
                "color": t["thread_background_color"].as_str().unwrap_or_default(),
                "bubble": t["gradient_colors"].as_array().cloned().unwrap_or_default(),
                "bubbleText": t["outbound_message_text_color"].as_str().unwrap_or_default(),
                "theirs": t["incoming_message_bubble_color"].as_str().unwrap_or_default(),
                "theirsText": t["inbound_message_text_color"].as_str().unwrap_or_default(),
            })
        };
        let kept = if theme.is_object() {
            let dark = theme["alternative_themes"].as_array().and_then(|a| a.iter().find(|x| x["app_color_mode"] == "DARK")).unwrap_or(theme);
            json!({ "light": variant(theme), "dark": variant(dark) }).to_string()
        } else {
            String::new()
        };
        let name = format!("theme.{room}");
        let before = self.inbox.setting(&name).unwrap_or_default();
        if before == kept {
            return;
        }
        self.inbox.set_setting(&name, &kept);
        // The pictures' addresses are signed again at every read: only another theme counts.
        let same = |s: &str| s.split('"').map(|x| x.split('?').next().unwrap_or_default().to_string()).collect::<Vec<_>>();
        if same(&before) != same(&kept) {
            self.inbox.emit("theme", room, "", NET, None);
        }
    }

    async fn fetch_thread(&self, room: &str, key: &str, count: i64) -> R<()> {
        let live = self.lock().synced;
        self.fetch_thread_as(room, key, count, live).await
    }

    /// `fetch_thread`, saying whether new messages are news (notified) or history.
    async fn fetch_thread_as(&self, room: &str, key: &str, count: i64, live: bool) -> R<()> {
        let v = self
            .graphql(
                DOC_THREAD,
                json!({
                    "min_uq_seq_id": null,
                    "thread_fbid": key,
                    "__relay_internal__pv__IGDEnableOffMsysChatThemesQErelayprovider": true,
                    "__relay_internal__pv__IGDInitialMessagePageCountrelayprovider": count,
                    "__relay_internal__pv__IGDHideSeenWhenReadReceiptsOffGKrelayprovider": false,
                    "__relay_internal__pv__IGDSafetyNoticesWebEnabledrelayprovider": false,
                }),
            )
            .await?;
        let t = v.pointer("/get_slide_thread_nullable/as_ig_direct_thread").cloned().unwrap_or(Value::Null);
        // Its people, name and photo too (a chat opened from a search has none yet).
        // The chat may have been merged into the one Instagram lists: messages go there.
        let merged = if t.get("thread_key").is_some() && t.get("users").is_some() { self.upsert_thread(&t).map(|(r, _)| r) } else { None };
        let room: &str = merged.as_deref().unwrap_or(room);
        if room.is_empty() {
            return Err(err("Instagram sent no chat"));
        }
        if let Some(theme) = t.get("theme_data") {
            self.keep_theme(room, theme);
        }
        // Where older messages start, for `load_older` (kept once known: later syncs only read
        // the newest page).
        if let Some(tid) = t.get("id").and_then(Value::as_str) {
            self.inbox.set_setting(&format!("ig.tid.{room}"), tid);
            if self.inbox.setting(&format!("ig.older.{room}")).is_none() {
                self.save_older_cursor(room, &t);
            }
        }
        self.add_nodes(room, &t, live, true);
        Ok(())
    }

    /// Messages of a thread page (`slide_messages`), with their reactions as they are now.
    /// [newest]: the page is the chat's latest one (not an older page).
    fn add_nodes(&self, room: &str, t: &Value, live: bool, newest: bool) -> usize {
        let before = self.inbox.db().query_row("SELECT count(*) FROM event WHERE room_id=?", [room], |r| r.get::<_, i64>(0)).unwrap_or(0);
        let me = self.session().map(|s| s.me).unwrap_or_default();
        let mut edges = t.pointer("/slide_messages/edges").and_then(Value::as_array).cloned().unwrap_or_default();
        edges.reverse(); // oldest first
        // The page's span and messages: one of ours in that span missing from it was unsent.
        let ids: Vec<String> = edges.iter().filter_map(|e| e.pointer("/node/id").or_else(|| e.pointer("/node/message_id")).and_then(Value::as_str).map(String::from)).collect();
        let times: Vec<i64> = edges.iter().filter_map(|e| e.pointer("/node/timestamp_ms").and_then(Value::as_str).and_then(|s| s.parse().ok())).collect();
        if ids.len() == edges.len() && times.len() == edges.len() && !ids.is_empty() {
            let (from, mut to) = (*times.iter().min().unwrap_or(&0), *times.iter().max().unwrap_or(&0));
            // The latest page also covers what came after its newest message: the last message
            // unsent leaves nothing after it. Not the last half minute (a message just sent
            // may not be in Instagram's page yet).
            if newest {
                to = to.max(now_ms() - 30_000);
            }
            // A poll card sits at its latest vote, not where its "created" line is: out of the
            // page's span, it isn't unsent for missing from it (ig/poll_log.rs).
            let mut ids = ids;
            ids.extend(self.polls_made_outside(room, from, to));
            let gone = self.inbox.redact_missing(room, "mid.", from, to, &ids);
            if gone > 0 {
                log::info!("instagram: {gone} unsent message(s)");
            }
        }
        let mut poll_lines = false;
        for e in edges {
            let Some(n) = e.get("node") else { continue };
            let Some(id) = n.get("id").or_else(|| n.get("message_id")).and_then(Value::as_str) else { continue };
            let sender = n.get("sender_fbid").and_then(Value::as_str).unwrap_or("");
            let mine = !me.is_empty() && sender == me;
            let new = self.inbox.event_of(room, id).is_none();
            // Shared posts and reels: their card is filled from the post, now or when stale.
            let basic = matches!(n.get("content_type").and_then(Value::as_str), Some("TEXT" | "IMAGES" | "VIDEOS" | "AUDIOS"));
            let share = if basic { None } else { content_of(n).and_then(|c| c.get(SHARE).cloned()) };
            let ts_of = || n.get("timestamp_ms").and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or_else(now_ms);
            // A poll line (made, voted, vote taken back): part of the one poll card.
            if new && n.get("content_type").and_then(Value::as_str) == Some("GROUP_POLL_XMAT") && self.poll_line(room, id, n, sender, mine, ts_of()) {
                poll_lines = true;
                continue;
            }
            // A poll card taken for unsent before (see above), read again: back.
            if !new && n.get("content_type").and_then(Value::as_str) == Some("GROUP_POLL_XMAT") && self.poll_card_again(room, id, n, ts_of()) {
                poll_lines = true;
                continue;
            }
            if new {
                let Some(mut content) = content_of(n) else { continue };
                if let Some(reply) = n.get("replied_to_message_id").and_then(Value::as_str)
                    && let Some(ev) = self.inbox.event_of(room, reply) {
                        content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
                    }
                let ts = n.get("timestamp_ms").and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or_else(now_ms);
                // Our own message, back before the send's answer: the one shown while sending
                // becomes it (no second bubble appearing, then the first one leaving).
                let adopted = mine && self.inbox.adopt_pending(room, id, content.get("body").and_then(Value::as_str).unwrap_or(""));
                if !adopted {
                    self.inbox.add_message(NET, NewMessage { room, remote_id: id, remote_sender: if mine { "" } else { sender }, mine, ts, content, status: "sent", live });
                }
            }
            // A text edited since it came: its new words (Instagram keeps the same message ID).
            if !new && n.get("content_type").and_then(Value::as_str) == Some("TEXT")
                && let Some(content) = content_of(n)
                && let Some(text) = content.get("body").and_then(Value::as_str).filter(|t| !t.is_empty())
                && let Some(ev) = self.inbox.event_of(room, id) {
                    let old: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [&ev], |r| r.get(0)).unwrap_or_default();
                    let old_body = serde_json::from_str::<Value>(&old).ok().and_then(|o| o.get("body").and_then(Value::as_str).map(String::from)).unwrap_or_default();
                    if !old_body.is_empty() && old_body != text {
                        self.inbox.edit(room, id, content.clone(), now_ms());
                    }
                }
            // A poll kept before polls were read (as plain words), or its counts changed.
            if !new
                && let Some(poll) = content_of(n).filter(|c| c.get("org.matrix.msc3381.poll.start").is_some())
            {
                self.inbox.update_content(room, id, |c| {
                    if c.get("org.matrix.msc3381.poll.start") == poll.get("org.matrix.msc3381.poll.start") && c.get("com.omnichat.ig_poll") == poll.get("com.omnichat.ig_poll") {
                        return false;
                    }
                    let rel = c.get("m.relates_to").cloned();
                    *c = poll.clone();
                    if let Some(r) = rel {
                        c["m.relates_to"] = r;
                    }
                    true
                });
                // Not moved down here: the votes' own lines do it, at their time (ig/poll_log.rs).
                // Read again (a sync, the chat opened), every poll of the chat was brought to now
                // together, however long ago its last vote was.
            }
            if let Some(share) = share {
                if new && share.get("kind").and_then(Value::as_str) == Some("story") {
                    self.keep_story_picture(&share);
                }
                self.fill_share(room, id, &share);
            }
            // Reactions as they are now (those taken back go).
            let list = n.get("reactions").and_then(Value::as_array).cloned().unwrap_or_default();
            let mut senders = vec![];
            for r in &list {
                let who = r.get("sender_fbid").and_then(Value::as_str).unwrap_or("");
                let emoji = r.get("reaction").and_then(Value::as_str).unwrap_or("");
                let ts = r.get("reaction_timestamp_ms").and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or_else(now_ms);
                let mine = !me.is_empty() && who == me;
                senders.push(if mine { crate::inbox::ME.to_string() } else { Inbox::user_id(NET, who) });
                let had: Option<String> = {
                    let sender = senders.last().cloned().unwrap_or_default();
                    self.inbox.event_of(room, id).and_then(|ev| {
                        self.inbox.db().query_row("SELECT key FROM reaction WHERE target=? AND sender=?", rusqlite::params![ev, sender], |r| r.get(0)).ok()
                    })
                };
                // Unchanged reactions are not written again (each write redraws the chat).
                if had.as_deref() != Some(emoji) {
                    self.inbox.react(NET, room, id, if mine { "" } else { who }, mine, emoji, ts);
                }
            }
            if n.get("reactions").is_some() {
                self.inbox.keep_reactions(room, id, &senders);
            }
        }
        // The page's poll lines, given to their polls once for the page (ig/poll_log.rs).
        if poll_lines {
            self.settle_polls(room);
        }
        let after = self.inbox.db().query_row("SELECT count(*) FROM event WHERE room_id=?", [room], |r| r.get::<_, i64>(0)).unwrap_or(0);
        (after - before).max(0) as usize
    }

    fn save_older_cursor(&self, room: &str, t: &Value) {
        let more = t.pointer("/slide_messages/page_info/has_next_page").and_then(Value::as_bool).unwrap_or(false);
        let cursor = t.pointer("/slide_messages/page_info/end_cursor").and_then(Value::as_str).filter(|_| more).unwrap_or("");
        self.inbox.set_setting(&format!("ig.older.{room}"), cursor);
    }

    /// The chat was scrolled up to its oldest message here: the page before it is fetched
    /// (one fetch at a time per chat). Pages already here are skipped, up to five.
    pub(crate) fn want_older(&self, room: &str) {
        static BUSY: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
        let busy = BUSY.get_or_init(Default::default);
        if self.inbox.setting(&self.older_key(room)).unwrap_or_default().is_empty() || !busy.lock().unwrap().insert(room.to_string()) {
            return;
        }
        let (me, room) = (self.clone(), room.to_string());
        tokio::spawn(async move {
            for _ in 0..5 {
                match me.load_older(&room).await {
                    Ok(0) if !me.inbox.setting(&me.older_key(&room)).unwrap_or_default().is_empty() => continue,
                    Ok(_) => break,
                    Err(e) => {
                        log::warn!("instagram older messages: {e}");
                        break;
                    }
                }
            }
            busy.lock().unwrap().remove(&room);
        });
    }

    /// The page of messages before the oldest one here (none left: 0). Called when the chat is
    /// scrolled up to the oldest message it has.
    pub(crate) async fn load_older(&self, room: &str) -> R<usize> {
        if self.native_mode() {
            return self.native_load_older(room).await;
        }
        let tid = self.inbox.setting(&format!("ig.tid.{room}")).unwrap_or_default();
        let cursor = self.inbox.setting(&format!("ig.older.{room}")).unwrap_or_default();
        if tid.is_empty() || cursor.is_empty() {
            return Ok(0);
        }
        let v = self
            .graphql(
                DOC_OLDER,
                json!({
                    "after": cursor, "before": null, "first": 20, "last": null,
                    "newer_than_message_id": null, "older_than_message_id": null, "id": tid,
                    "__relay_internal__pv__IGDInitialMessagePageCountrelayprovider": 20,
                    "__relay_internal__pv__IGDStoryReplyGroupingEnabledrelayprovider": false,
                }),
            )
            .await?;
        let t = v.pointer("/fetch__SlideThread/as_ig_direct_thread").cloned().unwrap_or(Value::Null);
        if t.get("slide_messages").is_none() {
            return Err(err("Instagram sent no older messages"));
        }
        let added = self.add_nodes(room, &t, false, false);
        self.save_older_cursor(room, &t);
        Ok(added)
    }

    // ---- Sending ----

    fn thread_key(portal: &str) -> &str {
        portal.split('|').next().unwrap_or(portal)
    }

    /// The thread's ID for sending, editing and reacting (its thread_fbid, or its key when the
    /// thread hasn't been listed since that ID was kept).
    fn thread_fbid(&self, portal: &str) -> String {
        let key = Self::thread_key(portal);
        self.inbox.setting(&format!("ig.fbid.{key}")).filter(|f| !f.is_empty()).unwrap_or_else(|| key.to_string())
    }

    fn thread_long(portal: &str) -> &str {
        portal.split('|').nth(1).unwrap_or("")
    }

    pub async fn send_text(&self, portal: &str, text: &str, reply_to: Option<String>) -> R<String> {
        if self.native_mode() {
            return self.native_send_text(portal, text, reply_to.as_deref()).await;
        }
        let (v, errors) = self
            .graphql_full(
                DOC_SEND,
                json!({
                    "ig_thread_igid": self.thread_fbid(portal),
                    "offline_threading_id": offline_id(),
                    "recipient_igids": null,
                    "replied_to_client_context": null,
                    "replied_to_item_id": null,
                    "reply_to_message_id": reply_to,
                    "sampled": null,
                    "text": { "sensitive_string_value": text },
                    "mentions": [],
                    "mentioned_user_ids": [],
                    "commands": null,
                    "forwarded_from_thread_id": null,
                    "is_forwarded_from_own_message": null,
                    "send_attribution": "igd_web_chat_tab:in_thread",
                }),
            )
            .await?;
        v.pointer("/xig_direct_text_send_with_slide_messaging_response/message_id")
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or_else(|| {
                // Instagram's reason, and which chat ID was used, to tell what it refused.
                let keys: Vec<&String> = v.as_object().map(|o| o.keys().collect()).unwrap_or_default();
                log::warn!("instagram send refused: thread {portal:?}, data keys {keys:?}, errors: {errors}");
                err(if errors.is_empty() { "Instagram did not take the message".to_string() } else { format!("Instagram did not take the message: {errors}") })
            })
    }

    pub async fn send_media(&self, portal: &str, data: Vec<u8>, name: &str, mime: &str, voice: bool) -> R<String> {
        if self.native_mode() {
            return self.native_send_media(portal, data, mime, voice).await;
        }
        let attachment = self.upload_attachment(data, name, mime, voice).await?;
        let v = self
            .graphql(
                DOC_SEND_MEDIA,
                json!({
                    "attachment_fbid": attachment,
                    "thread_id": self.thread_fbid(portal),
                    "offline_threading_id": offline_id(),
                    "reply_to_message_id": null,
                    "forwarded_from_thread_id": null,
                    "is_forwarded_from_own_message": null,
                }),
            )
            .await?;
        Ok(find_str(&v, "message_id").unwrap_or_else(|| format!("local-{}", offline_id())))
    }

    /// A mutation Instagram sometimes refuses with a passing `field_exception` (the mutation's
    /// field null, the error next to it): asked again once after a short random wait before
    /// failing. The variables are the same, so a first call that did go through isn't doubled.
    async fn mutate(&self, doc: (&str, &str), variables: Value) -> R<Value> {
        let mut answer = self.graphql_full(doc, variables.clone()).await;
        if field_exception(&answer) {
            log::info!("instagram {}: field_exception, asking again", doc.0);
            tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(1000), 0.5)).await;
            answer = self.graphql_full(doc, variables).await;
        }
        match answer {
            Ok((_, errors)) if field_exception(&answer) => Err(err(format!("Instagram ({}): {errors}", doc.0))),
            other => other.map(|(d, _)| d),
        }
    }

    pub async fn edit(&self, portal: &str, message_id: &str, text: &str) -> R<()> {
        if self.native_mode() {
            return self.native_edit(portal, message_id, text).await;
        }
        self.mutate(
            DOC_EDIT,
            json!({
                "thread_id": self.thread_fbid(portal), "target_item_id": null, "body": { "sensitive_string_value": text },
                "offline_threading_id": offline_id(), "target_message_id": message_id,
            }),
        )
        .await
        .map(|_| ())
    }

    /// Reacts with [emoji], or removes the reaction [old] when [emoji] is empty (Instagram
    /// names the emoji it removes).
    pub async fn react(&self, portal: &str, message_id: &str, emoji: &str, old: &str) -> R<()> {
        if self.native_mode() {
            return self.native_react(portal, message_id, emoji, old).await;
        }
        let on = !emoji.is_empty();
        let which = if on { emoji } else if old.is_empty() { "❤️" } else { old };
        self.mutate(
            DOC_REACT,
            json!({"input": {"emoji": which, "item_id": "", "message_id": message_id, "reaction_status": if on { "created" } else { "deleted" }, "thread_id": self.thread_fbid(portal)}}),
        )
        .await
        .map(|_| ())
    }

    /// Votes in a group chat's poll ([answers]: the app's answer IDs, the place of each answer;
    /// empty takes the vote back). The poll goes to the bottom of the chat, as a vote does there.
    pub async fn vote_poll(&self, room: &str, portal: &str, poll_event: &str, answers: &[String]) -> R<()> {
        if self.native_mode() {
            return self.native_vote_poll(room, portal, poll_event, answers).await;
        }
        if !poll_calls_known().0 {
            return Err(EngineError::NotYet("voting in Instagram polls".into()));
        }
        let content: String = self.inbox.db().query_row("SELECT content FROM event WHERE event_id=?", [poll_event], |r| r.get(0)).map_err(err)?;
        let c: Value = serde_json::from_str(&content).map_err(err)?;
        let ig = &c["com.omnichat.ig_poll"];
        let poll_id = ig["poll_id"].as_str().ok_or_else(|| err("this poll can't be voted in from here"))?;
        let ids = ig["option_ids"].as_array().cloned().unwrap_or_default();
        let options = answers
            .iter()
            .map(|a| a.parse::<usize>().ok().and_then(|i| ids.get(i)).and_then(Value::as_str).map(str::to_string).ok_or_else(|| err("unknown answer")))
            .collect::<R<Vec<_>>>()?;
        self.mutate(DOC_POLL_VOTE, json!({"poll_id": poll_id, "option_ids": options, "thread_id": self.thread_fbid(portal)})).await?;
        // Shown at once: the viewer's choice, the counts moved by one, the poll at the bottom.
        let before: Vec<String> = ig["mine"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        let remote: Option<String> = self.inbox.db().query_row("SELECT remote_id FROM rs_message WHERE event_id=?", [poll_event], |r| r.get(0)).ok();
        if let Some(remote) = remote {
            let answers = answers.to_vec();
            self.inbox.update_content(room, &remote, |c| {
                let p = &mut c["com.omnichat.ig_poll"];
                for a in &before {
                    let n = p["counts"][a].as_i64().unwrap_or(0);
                    p["counts"][a] = json!((n - 1).max(0));
                }
                for a in &answers {
                    let n = p["counts"][a].as_i64().unwrap_or(0);
                    p["counts"][a] = json!(n + 1);
                }
                p["mine"] = json!(answers);
                true
            });
        }
        self.inbox.poll_to_bottom(room, poll_event, now_ms());
        Ok(())
    }

    /// Makes a poll in a group chat; its message comes back with the chat's next read.
    pub async fn create_poll(&self, portal: &str, p: &crate::polls::NewPoll) -> R<()> {
        // Logged in as the app: the app's own call (ig/native/polls.rs).
        if self.native_mode() {
            return self.native_create_poll(portal, p).await;
        }
        if !poll_calls_known().1 {
            return Err(EngineError::NotYet("making Instagram polls".into()));
        }
        self.mutate(
            DOC_POLL_CREATE,
            json!({"thread_id": self.thread_fbid(portal), "question_text": p.question, "options": p.answers, "offline_threading_id": offline_id()}),
        )
        .await
        .map(|_| ())
    }

    pub async fn unsend(&self, portal: &str, message_id: &str) -> R<()> {
        if self.native_mode() {
            return self.native_unsend(portal, message_id).await;
        }
        self.graphql(DOC_UNSEND, json!({"message_id": message_id, "send_data": {"thread_id": Self::thread_long(portal)}})).await.map(|_| ())
    }

    pub async fn mark_read(&self, portal: &str, last_id: &str) {
        if last_id.is_empty() {
            return;
        }
        if self.native_mode() {
            return self.native_mark_read(portal, last_id).await;
        }
        let _ = self.graphql(DOC_READ, json!({"metadata": {"ig_thread_igid": Self::thread_long(portal)}, "data": {"item_id": "", "message_id": last_id}})).await;
    }

    pub async fn pin(&self, portal: &str, message_id: &str, pin: bool) -> R<()> {
        // Logged in as the app: its pin_message/unpin_message, by item ID (ig/native/threads.rs).
        if let Some(n) = self.native_api() {
            return n.pin_item(Self::thread_long(portal), message_id, pin).await;
        }
        // The thread's new ID, as instagram.com sends it (captured 22 Nov 2026).
        let thread = self.thread_fbid(portal);
        if pin {
            self.graphql(DOC_PIN, json!({"thread_fbid": thread, "message_id": message_id, "should_replace_oldest_pin": false})).await.map(|_| ())
        } else {
            self.graphql(DOC_UNPIN, json!({"thread_fbid": thread, "message_id": message_id})).await.map(|_| ())
        }
    }

    /// The IDs of a thread's pinned messages, newest pin first.
    pub async fn pinned(&self, portal: &str) -> R<Vec<String>> {
        if let Some(n) = self.native_api() {
            return n.pinned_items(Self::thread_long(portal)).await;
        }
        let v = self
            .graphql(
                DOC_THREAD,
                json!({
                    "min_uq_seq_id": null, "thread_fbid": Self::thread_key(portal),
                    "__relay_internal__pv__IGDEnableOffMsysChatThemesQErelayprovider": false,
                    "__relay_internal__pv__IGDInitialMessagePageCountrelayprovider": 1,
                    "__relay_internal__pv__IGDHideSeenWhenReadReceiptsOffGKrelayprovider": false,
                    "__relay_internal__pv__IGDSafetyNoticesWebEnabledrelayprovider": false,
                }),
            )
            .await?;
        let list = v.pointer("/get_slide_thread_nullable/as_ig_direct_thread/pinned_messages").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(list.iter().filter_map(|p| p.get("message_id").and_then(Value::as_str).map(String::from)).collect())
    }

    /// Finds an account by username: its Instagram ID and its messaging ID when known.
    pub async fn user_by_name(&self, username: &str) -> R<(String, Value)> {
        // As the app: its exact-name lookup (`users/{username}/usernameinfo/`).
        if let Some(n) = self.native_api() {
            let u = n.user_by_username(username).await?;
            let id = u.get("pk").or_else(|| u.get("pk_id")).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default();
            return Ok((id, u));
        }
        for u in self.search(username).await? {
            if u.get("username").and_then(Value::as_str).is_some_and(|n| n.eq_ignore_ascii_case(username)) {
                let id = u.get("pk").or_else(|| u.get("pk_id")).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default();
                return Ok((id, u));
            }
        }
        Err(err(format!("Instagram: @{username} not found")))
    }

    /// Accounts matching a name, as instagram.com's search box finds them.
    pub async fn search(&self, query: &str) -> R<Vec<Value>> {
        if let Some(n) = self.native_api() {
            return n.search_users(query).await;
        }
        let v = self
            .graphql(
                DOC_SEARCH,
                json!({ "data": { "context": "blended", "include_reel": "true", "query": query, "rank_token": "",
                                  "search_session_id": uuid4(), "search_surface": "web_top_search" }, "hasQuery": true }),
            )
            .await?;
        let users = v.pointer("/xdt_api__v1__fbsearch__topsearch_connection/users").and_then(Value::as_array).cloned().unwrap_or_default();
        Ok(users.into_iter().filter_map(|u| u.get("user").cloned()).collect())
    }

    /// The thread with one person (an existing one, or a new one).
    pub async fn thread_with(&self, igid: &str) -> R<(String, String, String, String)> {
        let users = json!([igid]).to_string();
        let v = match self.api_get("direct_v2/threads/get_by_participants/", &[("recipient_users", users.clone())]).await {
            Ok(v) if v.get("thread").is_some_and(|t| !t.is_null()) => v["thread"].clone(),
            _ => {
                // No chat yet: one only with an account whose profile has a "Message" button.
                if let Ok(u) = self.graphql(DOC_PROFILE, profile_vars(igid)).await.map(|d| d.get("user").cloned().unwrap_or(Value::Null))
                    && can_message(&u) == Some(false)
                {
                    return Err(err("this account doesn't take messages from you (no Message button on its profile)"));
                }
                self.api_post("direct_v2/create_group_thread/", &[("recipient_users", users)]).await?
            }
        };
        let key = v.get("thread_v2_id").or_else(|| v.get("thread_key")).and_then(Value::as_str).unwrap_or("").to_string();
        let long = v.get("thread_id").and_then(Value::as_str).unwrap_or("").to_string();
        let mut name = v.pointer("/users/0/full_name").and_then(Value::as_str).filter(|s| !s.is_empty()).or_else(|| v.pointer("/users/0/username").and_then(Value::as_str)).unwrap_or("").to_string();
        let mut pic = v.pointer("/users/0/profile_pic_url").and_then(Value::as_str).unwrap_or("").to_string();
        if key.is_empty() && long.is_empty() {
            return Err(err("couldn't open a chat with this account"));
        }
        // A thread just created says nothing of the person: their profile does.
        if (name.is_empty() || pic.is_empty())
            && let Ok(u) = self.profile_data(igid).await.map(|d| d.get("user").cloned().unwrap_or(Value::Null)) {
                let s = |k: &str| u.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
                if name.is_empty() {
                    name = s("full_name").or_else(|| s("username")).unwrap_or_default();
                }
                if pic.is_empty() {
                    pic = s("profile_pic_url").unwrap_or_default();
                }
            }
        Ok((if key.is_empty() { long.clone() } else { key }, long, name, pic))
    }

    /// Creates or finds the room of a thread found through the API.
    pub fn room_of_thread(&self, key: &str, long: &str, name: &str, pic: &str) -> String {
        let login = self.me().unwrap_or_default();
        let db_room: Option<String> = self
            .inbox
            .db()
            // A half that is empty matches nothing ("%|" would be any chat without a long ID).
            .query_row(
                "SELECT room_id FROM room WHERE network=? AND login_id=? AND (portal_id=? OR (?<>'' AND portal_id LIKE ?) OR (?<>'' AND portal_id LIKE ?))",
                rusqlite::params![NET, login, format!("{key}|{long}"), key, format!("{key}|%"), long, format!("%|{long}")],
                |r| r.get(0),
            )
            .ok();
        if let Some(r) = db_room {
            // A chat opened before without the person's photo gets it now.
            if !pic.is_empty() {
                let _ = self.inbox.db().execute("UPDATE room SET avatar=? WHERE room_id=? AND COALESCE(avatar, '')=''", rusqlite::params![pic, r]);
            }
            return r;
        }
        let room = self.inbox.room_for(NET, &login, &format!("{key}|{long}"), true, name).0;
        // The photo at once; the people and messages come with `backfill`.
        if !pic.is_empty() {
            self.inbox.set_room_field(&room, "avatar", pic);
        }
        room
    }

    /// A chat opened here before Instagram listed it (from a search) may carry other IDs for
    /// the same thread: it takes this thread's IDs, or is merged into the chat that has them,
    /// so the person never shows twice.
    fn adopt(&self, login: &str, key: &str, long: &str) {
        let canon = format!("{key}|{long}");
        let (others, canon_room): (Vec<String>, Option<String>) = {
            let db = self.inbox.db();
            let others = db
                .prepare("SELECT room_id FROM room WHERE network=?1 AND login_id=?2 AND portal_id<>?3 AND (portal_id LIKE ?4 OR (?5<>'' AND portal_id LIKE ?6)) ORDER BY created_ts")
                .and_then(|mut st| st.query_map(rusqlite::params![NET, login, canon, format!("{key}|%"), long, format!("%|{long}")], |r| r.get(0)).map(|r| r.flatten().collect()))
                .unwrap_or_default();
            let canon_room = db.query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, login, canon], |r| r.get(0)).ok();
            (others, canon_room)
        };
        let Some(first) = others.first() else { return };
        let into = match canon_room {
            Some(c) => c,
            None => {
                let _ = self.inbox.db().execute("UPDATE room SET portal_id=? WHERE room_id=?", rusqlite::params![canon, first]);
                first.clone()
            }
        };
        for o in &others {
            if *o != into {
                self.inbox.merge_rooms(o, &into);
            }
        }
    }

    // ---- Stories seen here ----

    // What was watched here is kept per account ("<login>:<owner>", "ig:<login>:<pk>"): a
    // story watched with one account is not watched by the other, and "send seen" later
    // tells only the account that watched it. The keys written before were the owner and
    // "ig:<pk>" alone; they are still read, and fade out with the stories (a day).

    fn seen_scope(&self) -> String {
        self.me().unwrap_or_default()
    }

    pub fn seen_here(&self, owner: &str, pk: &str, taken_at: i64) {
        let login = self.seen_scope();
        let _ = self.inbox.db().execute(
            "INSERT INTO ig_seen_here (owner, upto) VALUES (?, ?) ON CONFLICT(owner) DO UPDATE SET upto=MAX(upto, excluded.upto)",
            rusqlite::params![format!("{login}:{owner}"), taken_at],
        );
        let _ = self.inbox.db().execute("INSERT OR IGNORE INTO status_seen (event_id) VALUES (?)", [format!("ig:{login}:{pk}")]);
    }

    pub fn seen_here_upto(&self, owner: &str) -> i64 {
        let login = self.seen_scope();
        self.inbox
            .db()
            .query_row("SELECT MAX(upto) FROM ig_seen_here WHERE owner IN (?, ?)", [format!("{login}:{owner}"), owner.to_string()], |r| r.get::<_, Option<i64>>(0))
            .ok()
            .flatten()
            .unwrap_or(0)
    }

    pub fn seen_item_here(&self, pk: &str) -> bool {
        let login = self.seen_scope();
        self.inbox
            .db()
            .query_row("SELECT 1 FROM status_seen WHERE event_id IN (?, ?)", [format!("ig:{login}:{pk}"), format!("ig:{pk}")], |_| Ok(()))
            .is_ok()
    }

    /// Notes that this account just opened these accounts' stories.
    pub(crate) fn opened_stories(&self, owners: &[String]) {
        let now = now_ms();
        let mut i = self.lock();
        i.story_owners.retain(|_, at| now - *at < 86_400_000);
        if i.story_owners.len() > 500 {
            i.story_owners.clear();
        }
        for o in owners {
            i.story_owners.insert(o.clone(), now);
        }
    }

    /// When this account last opened an account's stories (ms; 0 never).
    pub(crate) fn opened_stories_at(&self, owner: &str) -> i64 {
        self.lock().story_owners.get(owner).copied().unwrap_or(0)
    }

    // ---- Posting a story ----

    /// Posts a photo (JPEG) as a story; returns the story's ID.
    pub async fn post_story(&self, jpeg: Vec<u8>, w: u32, h: u32) -> R<String> {
        self.post_story_with(jpeg, w, h, vec![]).await.map(|(pk, _)| pk)
    }

    /// Posts a photo as a story with more of the app's fields (mentions, a shared story or
    /// post: `reel_mentions`, `tap_models`, `reshared_media_id`…); returns its ID and media.
    pub async fn post_story_with(&self, jpeg: Vec<u8>, w: u32, h: u32, extra: Vec<(String, String)>) -> R<(String, Value)> {
        // Logged in as the app: its upload and configure (ig/native/stories.rs).
        if let Some(n) = self.native_api() {
            return n.post_story_photo(jpeg, w, h, &extra).await;
        }
        let upload_id = now_ms().to_string();
        let entity = format!("fb_uploader_{upload_id}");
        let params = json!({"media_type": 1, "upload_id": upload_id, "upload_media_height": h, "upload_media_width": w}).to_string();
        let len = jpeg.len().to_string();
        let up = self
            .upload(
                &format!("https://i.instagram.com/rupload_igphoto/{entity}"),
                jpeg,
                "image/jpeg",
                &[("offset", "0".into()), ("x-entity-length", len), ("x-entity-name", entity.clone()), ("x-entity-type", "image/jpeg".into()), ("x-instagram-rupload-params", params)],
            )
            .await?;
        if up.get("status").and_then(Value::as_str) != Some("ok") {
            return Err(err("Instagram did not take the photo"));
        }
        let mut form: Vec<(&str, String)> = vec![("caption", String::new()), ("configure_mode", "1".into()), ("share_to_facebook", String::new()), ("share_to_fb_destination_id", String::new()), ("share_to_fb_destination_type", String::new()), ("upload_id", upload_id)];
        form.extend(extra.iter().map(|(k, v)| (k.as_str(), v.clone())));
        let out = self.api_post("media/configure_to_story/", &form).await?;
        let pk = out.pointer("/media/pk").map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default();
        if out.get("status").and_then(Value::as_str) != Some("ok") || pk.is_empty() || pk == "null" {
            let why = out.get("error_title").or_else(|| out.get("message")).and_then(Value::as_str).unwrap_or("");
            return Err(err(format!("Instagram did not publish the story: {why}")));
        }
        Ok((pk, out.get("media").cloned().unwrap_or(Value::Null)))
    }

    // ---- The user's own profile (accounts/current_user, edit_profile, set_biography,
    // change_profile_picture: the calls of Instagram's apps, as instagrapi documents them; the
    // website's web/accounts/edit/ when the first is refused) ----

    /// The user's own profile as its edit form holds it (name, username, biography, website…).
    pub async fn profile_form(&self) -> R<Value> {
        let v = self.api_get("accounts/current_user/", &[("edit", "true".into())]).await?;
        v.get("user").cloned().filter(Value::is_object).ok_or_else(|| err("Instagram didn't give the profile"))
    }

    /// Changes the user's own profile: any of `name`, `username`, `biography`, `website`; the
    /// other fields are sent back as they are (Instagram clears what is left out).
    pub async fn edit_profile(&self, changes: &Value) -> R<Value> {
        let u = self.profile_form().await?;
        let cur = |k: &str| u.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let pick = |c: &str, k: &str| changes.get(c).and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| cur(k));
        let form = vec![
            ("first_name", pick("name", "full_name")),
            ("username", pick("username", "username")),
            ("biography", pick("biography", "biography")),
            ("external_url", pick("website", "external_url")),
            ("email", cur("email")),
            ("phone_number", cur("phone_number")),
        ];
        let out = match self.api_post("accounts/edit_profile/", &form).await {
            Ok(v) => v,
            Err(first) => {
                let mut web = form.clone();
                web.push(("chaining_enabled", if u.get("chaining_enabled") == Some(&Value::Bool(false)) { "" } else { "on" }.into()));
                self.api_post_web("web/accounts/edit/", &web).await.map_err(|_| first)?
            }
        };
        // The biography with its mentions and hashtags made links, as the app sets it.
        if let Some(b) = changes.get("biography").and_then(Value::as_str) {
            let me = self.me().unwrap_or_default();
            let _ = self.api_post("accounts/set_biography/", &[("logged_in_uids", json!([me]).to_string()), ("raw_text", b.to_string())]).await;
        }
        Ok(out.get("user").cloned().unwrap_or(out))
    }

    /// A new profile picture (a JPEG, square is best).
    pub async fn set_profile_picture(&self, jpeg: Vec<u8>, w: u32, h: u32) -> R<()> {
        let upload_id = now_ms().to_string();
        self.rupload_photo(&upload_id, jpeg, w, h, 1).await?;
        self.api_post("accounts/change_profile_picture/", &[("use_fbuploader", "true".into()), ("upload_id", upload_id)]).await?;
        Ok(())
    }

    // ---- Publishing posts and reels (as instagram.com does, captured 29 Nov 2026) ----

    /// A photo to rupload_igphoto under [upload_id]: a post's picture, or a video's cover
    /// (media_type 2, same upload ID as its video).
    async fn rupload_photo(&self, upload_id: &str, jpeg: Vec<u8>, w: u32, h: u32, media_type: u8) -> R<()> {
        let entity = format!("fb_uploader_{upload_id}");
        let params = json!({"media_type": media_type, "upload_id": upload_id, "upload_media_height": h, "upload_media_width": w,
                            "provenance_metadata": "{\"origin\":[\"EXTERNAL\"]}"}).to_string();
        let len = jpeg.len().to_string();
        let up = self
            .upload(
                &format!("https://i.instagram.com/rupload_igphoto/{entity}"),
                jpeg,
                "image/jpeg",
                &[("offset", "0".into()), ("x-entity-length", len), ("x-entity-name", entity.clone()), ("x-entity-type", "image/jpeg".into()), ("x-instagram-rupload-params", params)],
            )
            .await?;
        if up.get("status").and_then(Value::as_str) != Some("ok") {
            return Err(err("Instagram did not take the photo"));
        }
        Ok(())
    }

    /// An answer of /api/v1, bare or in the website's wrapper ({"payload": …}).
    fn unwrap_payload(v: Value) -> Value {
        match v.get("payload") {
            Some(p) if p.is_object() => p.clone(),
            _ => v,
        }
    }

    /// The form of a new post or reel, as the website sends it (also signed the website's way).
    fn post_form(upload_id: &str, caption: &str) -> Vec<(&'static str, String)> {
        let fields = json!({
            "archive_only": false, "caption": caption, "clips_share_preview_to_feed": "1", "disable_comments": "0",
            "disable_oa_reuse": false, "like_and_view_counts_disabled": "0", "media_share_flow": "creation_flow",
            "source_type": "library", "upload_id": upload_id, "video_subtitles_enabled": "0",
        });
        vec![
            ("archive_only", "false".into()), ("caption", caption.into()), ("clips_share_preview_to_feed", "1".into()),
            ("disable_comments", "0".into()), ("disable_oa_reuse", "false".into()), ("like_and_view_counts_disabled", "0".into()),
            ("media_share_flow", "creation_flow".into()), ("source_type", "library".into()), ("upload_id", upload_id.into()),
            ("video_subtitles_enabled", "0".into()), ("signed_body", format!("SIGNATURE.{fields}")),
        ]
    }

    fn media_pk(out: &Value) -> String {
        out.pointer("/media/pk").or_else(|| out.pointer("/media/id"))
            .map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))
            .map(|s| s.split('_').next().unwrap_or("").to_string())
            .filter(|s| !s.is_empty() && s != "null")
            .unwrap_or_default()
    }

    /// Publishes a photo (JPEG) as a post with its caption; returns the post's ID.
    pub async fn post_photo(&self, jpeg: Vec<u8>, w: u32, h: u32, caption: &str) -> R<String> {
        if let Some(n) = self.native_api() {
            return n.post_photo(jpeg, w, h, caption).await;
        }
        let upload_id = now_ms().to_string();
        self.rupload_photo(&upload_id, jpeg, w, h, 1).await?;
        let mut form = Self::post_form(&upload_id, caption);
        form.retain(|(k, _)| *k != "signed_body");
        let out = Self::unwrap_payload(self.api_post("media/configure/", &form).await?);
        let pk = Self::media_pk(&out);
        if pk.is_empty() {
            return Err(err(format!("Instagram did not publish the post: {}", out.get("message").and_then(Value::as_str).unwrap_or(""))));
        }
        Ok(pk)
    }

    /// Publishes photos (JPEG, each with its size) as one carousel post, in this order, as
    /// instagram.com does: each photo to rupload_igphoto, then `media/configure_sidecar/` with
    /// a JSON body naming them (captured 1 Dec 2026). Returns the post's ID.
    pub async fn post_carousel(&self, photos: Vec<(Vec<u8>, u32, u32)>, caption: &str) -> R<String> {
        if !(2..=20).contains(&photos.len()) {
            return Err(err("a carousel has 2 to 20 photos"));
        }
        if let Some(n) = self.native_api() {
            return n.post_carousel(photos, caption).await;
        }
        let base = now_ms();
        let mut children = Vec::new();
        for (i, (jpeg, w, h)) in photos.into_iter().enumerate() {
            let upload_id = (base + i as i64).to_string();
            self.rupload_photo(&upload_id, jpeg, w, h, 1).await?;
            children.push(json!({ "upload_id": upload_id }));
        }
        let s = self.session()?;
        let body = json!({
            "archive_only": false, "caption": caption, "children_metadata": children, "client_sidecar_id": now_ms().to_string(),
            "disable_comments": "0", "like_and_view_counts_disabled": 0, "media_share_flow": "creation_flow", "source_type": "library",
            "jazoest": jazoest(&s.fb_dtsg), "fb_dtsg": s.fb_dtsg,
        });
        let rb = self
            .api_request(&s, self.http.post("https://www.instagram.com/api/v1/media/configure_sidecar/"))
            .header("origin", "https://www.instagram.com")
            .header("content-type", "application/json")
            .body(body.to_string());
        let resp = rb.send().await.map_err(err)?;
        let out = Self::unwrap_payload(self.api_answer(resp).await?);
        let pk = Self::media_pk(&out);
        if pk.is_empty() {
            return Err(err(format!("Instagram did not publish the carousel: {}", out.get("message").and_then(Value::as_str).unwrap_or(""))));
        }
        Ok(pk)
    }

    /// Uploads a video (MP4) and its cover under one upload ID.
    async fn rupload_video(&self, upload_id: &str, mp4: Vec<u8>, cover: Vec<u8>, w: u32, h: u32, duration_ms: u64, clips: bool) -> R<()> {
        let entity = format!("fb_uploader_{upload_id}");
        let mut params = json!({
            "client-passthrough": "1", "for_album": false, "is_sidecar": "0", "media_type": 2, "upload_id": upload_id,
            "upload_media_duration_ms": duration_ms, "upload_media_height": h, "upload_media_width": w,
            "video_format": "", "video_transform": null, "provenance_metadata": "{\"origin\":[\"EXTERNAL\"]}",
        });
        if clips {
            params["is_clips_video"] = json!("1");
        }
        let len = mp4.len().to_string();
        let up = self
            .upload(
                &format!("https://i.instagram.com/rupload_igvideo/{entity}"),
                mp4,
                "video/mp4",
                &[("offset", "0".into()), ("x-entity-length", len), ("x-entity-name", entity.clone()), ("x-entity-type", "video/mp4".into()), ("x-instagram-rupload-params", params.to_string())],
            )
            .await?;
        if up.get("status").and_then(Value::as_str) != Some("ok") {
            return Err(err("Instagram did not take the video"));
        }
        self.rupload_photo(upload_id, cover, w, h, 2).await
    }

    /// Publishes a video as a reel (also shown in the feed); returns its ID. Instagram answers
    /// 202 while it still processes the video: asked again until the reel exists.
    pub async fn post_reel(&self, mp4: Vec<u8>, cover: Vec<u8>, w: u32, h: u32, duration_ms: u64, caption: &str) -> R<String> {
        if let Some(n) = self.native_api() {
            return n.post_reel(mp4, cover, (w, h, duration_ms), caption).await;
        }
        let upload_id = now_ms().to_string();
        self.rupload_video(&upload_id, mp4, cover, w, h, duration_ms, true).await?;
        let form = Self::post_form(&upload_id, caption);
        for i in 0..30 {
            let out = self.api_post_web("media/configure_to_clips/", &form).await?;
            let pk = Self::media_pk(&out);
            if !pk.is_empty() {
                return Ok(pk);
            }
            let processing = out.get("statusCode").and_then(Value::as_i64) == Some(202)
                || out.get("message").and_then(Value::as_str).is_some_and(|m| m.contains("ranscode") || m.contains("processing"));
            if !processing && i > 0 {
                return Err(err(format!("Instagram did not publish the reel: {}", out.to_string().chars().take(400).collect::<String>())));
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        Err(err("Instagram is still processing the video; it may appear later"))
    }

    /// Publishes a video as a story; returns its ID.
    pub async fn post_video_story(&self, mp4: Vec<u8>, cover: Vec<u8>, w: u32, h: u32, duration_ms: u64) -> R<String> {
        self.post_video_story_with(mp4, cover, w, h, duration_ms, vec![]).await
    }

    /// Deletes one of this account's posts or reels.
    pub async fn delete_media(&self, media_id: &str) -> R<()> {
        let id = if media_id.contains('_') { media_id.to_string() } else { format!("{media_id}_{}", self.me().unwrap_or_default()) };
        if let Some(n) = self.native_api() {
            return n.delete_media(&id).await;
        }
        let out = self.api_post_web(&format!("web/create/{id}/delete/"), &[]).await?;
        if out.get("did_delete").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            Err(err(format!("Instagram did not delete the post: {}", out.to_string().chars().take(300).collect::<String>())))
        }
    }

    /// A sound's page: the reels made with it (`/api/v1/clips/music/`, a page at a time).
    pub async fn clips_music(&self, cluster_id: &str, asset_id: &str, max_id: &str) -> R<Value> {
        let mut form = vec![("audio_cluster_id", cluster_id.to_string()), ("max_id", max_id.to_string())];
        if !asset_id.is_empty() {
            form.push(("original_sound_audio_asset_id", asset_id.to_string()));
        }
        Ok(Self::unwrap_payload(self.api_post("clips/music/", &form).await?))
    }

    /// Downloads a picture or video of Instagram's or Facebook's CDN.
    pub async fn fetch_cdn(&self, url: &str) -> R<Vec<u8>> {
        if !is_cdn(url) {
            return Err(err("media not allowed"));
        }
        // As the website's <img> or <video> loads it (Chrome's Accept, fetch metadata, order).
        let resp = crate::chrome_net::subresource(self.http.get(url), url, "https://www.instagram.com/", crate::chrome_net::Media::of(url))
            .timeout(Duration::from_secs(120))
            .send()
            .await
            .map_err(err)?;
        if !resp.status().is_success() {
            return Err(err(format!("download failed: HTTP {}", resp.status())));
        }
        crate::chrome_net::body_capped(resp, crate::chrome_net::MAX_MEDIA).await.map_err(err)
    }

    // ---- Shared posts and reels ----

    /// A shared post or reel without a picture (or whose picture link stops working within a
    /// day) gets its card from the post itself: picture, video, author, caption. Read once per
    /// post and kept in `ig_share`, a few at a time, apart from the messages.
    /// A story shared or answered in a chat lasts a day: with premium its picture is downloaded
    /// now, while its link works, so the chat still shows it after (as the app keeps it).
    fn keep_story_picture(&self, share: &Value) {
        let Some(data_dir) = self.inbox.media_dir.parent().map(|d| d.to_path_buf()) else { return };
        let image = share.get("image").and_then(Value::as_str).unwrap_or("").to_string();
        if image.is_empty() || !crate::premium::premium(&data_dir) {
            return;
        }
        let file = crate::engine::remote_cache_file(&data_dir, &image);
        if file.exists() {
            return;
        }
        let me = self.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                if let Ok(data) = me.fetch_cdn(&image).await {
                    if let Some(dir) = file.parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let _ = std::fs::write(&file, data);
                }
            });
        }
    }

    /// Re-fetches expired or incomplete Instagram share cards in a room when opened, so shared
    /// reels and posts always display fresh pictures and open in-app.
    pub fn refresh_room_shares(&self, room: &str) {
        if !self.paired() {
            return;
        }
        let rows: Vec<(String, String)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT m.remote_id, e.content FROM event e JOIN rs_message m ON m.event_id=e.event_id
                 WHERE e.room_id=?1 AND e.redacted=0 AND e.content LIKE '%com.omnichat.ig_share%'
                 ORDER BY e.ts DESC LIMIT 25",
            ) else {
                return;
            };
            st.query_map([room], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map(|it| it.filter_map(Result::ok).collect())
                .unwrap_or_default()
        };
        for (remote_id, raw) in rows {
            if let Ok(v) = serde_json::from_str::<Value>(&raw)
                && let Some(share) = v.get(SHARE) {
                    self.fill_share(room, &remote_id, share);
                }
        }
    }

    fn fill_share(&self, room: &str, remote_id: &str, share: &Value) {
        let code = share.get("code").and_then(Value::as_str).unwrap_or("");
        let url = share.get("url").and_then(Value::as_str).unwrap_or("");
        let is_share_redir = is_share_link(url);
        let kind = share.get("kind").and_then(Value::as_str).unwrap_or("");
        let supported = matches!(kind, "reel" | "post" | "carousel") || (kind == "link" && is_share_redir);
        if (code.is_empty() && !is_share_redir) || !supported {
            return;
        }
        let cache_key = if is_share_redir && !url.is_empty() { url } else { code };
        if cache_key.is_empty() {
            return;
        }
        let image = share.get("image").and_then(Value::as_str).unwrap_or("");
        let has_id = !share.get("id").and_then(Value::as_str).unwrap_or("").is_empty();
        let expiry = link_expiry(image);
        // Refresh when image is missing, expiring within 12h, or the full post/video hasn't been read yet.
        if has_id && !image.is_empty() && (expiry == 0 || expiry > now_ms() / 1000 + 43_200) {
            return;
        }
        let kept: Option<(String, i64)> = self.inbox.db().query_row("SELECT data, ts FROM ig_share WHERE code=?", [cache_key], |r| Ok((r.get(0)?, r.get(1)?))).ok();
        if let Some(data) = kept.as_ref().filter(|(d, ts)| share_fresh(d, *ts)).and_then(|(d, _)| serde_json::from_str::<Value>(d).ok()) {
            self.apply_share(room, remote_id, &data);
            return;
        }
        static WAITING: std::sync::OnceLock<Mutex<std::collections::HashMap<String, Vec<(String, String)>>>> = std::sync::OnceLock::new();
        static SLOTS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
        // A post that could not be read is tried again after a while, not at every redraw of the
        // chat (each refresh of a chat goes through its shares).
        static TRIED: std::sync::OnceLock<Mutex<std::collections::HashMap<String, i64>>> = std::sync::OnceLock::new();
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        let tried = TRIED.get_or_init(Default::default);
        if tried.lock().unwrap_or_else(|e| e.into_inner()).get(cache_key).is_some_and(|t| *t > now_ms() - 600_000) {
            return;
        }
        let waiting = WAITING.get_or_init(Default::default);
        {
            let mut w = waiting.lock().unwrap_or_else(|e| e.into_inner());
            let first = !w.contains_key(cache_key);
            w.entry(cache_key.to_string()).or_default().push((room.to_string(), remote_id.to_string()));
            if !first {
                return;
            }
        }
        let (me, key_owned, code_owned, url_owned) = (self.clone(), cache_key.to_string(), code.to_string(), url.to_string());
        rt.spawn(async move {
            let got = {
                let _slot = SLOTS.get_or_init(|| tokio::sync::Semaphore::new(3)).acquire().await;
                me.fetch_share(&code_owned, &url_owned).await
            };
            let waiters = waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(&key_owned).unwrap_or_default();
            match got {
                Ok(data) => {
                    tried.lock().unwrap_or_else(|e| e.into_inner()).remove(&key_owned);
                    let _ = me.inbox.db().execute(
                        "INSERT INTO ig_share (code, data, ts) VALUES (?,?,?) ON CONFLICT(code) DO UPDATE SET data=excluded.data, ts=excluded.ts",
                        rusqlite::params![key_owned, data.to_string(), now_ms()],
                    );
                    for (room, id) in waiters {
                        me.apply_share(&room, &id, &data);
                    }
                }
                Err(e) => {
                    tried.lock().unwrap_or_else(|e| e.into_inner()).insert(key_owned, now_ms());
                    log::warn!("instagram shared post: {e}");
                }
            }
        });
    }

    /// Resolves `instagram.com/share/...` links (their token is not a shortcode) to the
    /// `/reel/<code>/` or `/p/<code>/` they redirect to: from the redirect, or from the page's
    /// own address when Instagram answers with the page itself.
    pub(crate) async fn resolve_share_url(&self, url: &str) -> Option<(String, String)> {
        let client = crate::chrome_net::client(self.browser())
            .redirect(wreq::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .ok()?;
        // The session's cookies go to instagram.com only: the link comes from someone else's
        // message, and so does every redirect it leads to.
        let mut cur = instagram_url(url)?;
        for _ in 0..4 {
            let mut req = client.get(cur.as_str()).headers(self.browser().headers());
            if let Ok(s) = self.session() {
                req = req.header("cookie", join_cookies(&s.cookies));
            }
            let resp = req.send().await.ok()?;
            let loc = resp.headers().get("location").and_then(|v| v.to_str().ok()).map(str::to_string);
            let Some(loc) = loc else {
                // No redirect: the page names the post it shows.
                let html = resp.text().await.ok()?;
                let found = ["property=\"og:url\" content=\"", "rel=\"canonical\" href=\""]
                    .iter()
                    .find_map(|k| between(&html, k, "\""))
                    .map(|u| u.replace("&amp;", "&"));
                return found.as_deref().and_then(share_found);
            };
            match share_hop(&cur, &loc) {
                ShareHop::Found(code, u) => return Some((code, u)),
                ShareHop::Next(next) => cur = next,
                ShareHop::Stop => {
                    log::warn!("instagram shared link: redirected away from instagram.com, not followed");
                    return None;
                }
            }
        }
        None
    }

    /// The post behind a shortcode (or `/share/...` link), as `media_preview` gives it; `{"gone": true}` when
    /// Instagram no longer shows it (deleted, or a private account).
    async fn fetch_share(&self, code: &str, url: &str) -> R<Value> {
        let gone = json!({ "gone": true });
        let (resolved_code, resolved_url) = if is_share_link(url) {
            // The token of a /share/ link is not a shortcode: read as one, it would name some
            // other post. Not resolved now, it is tried again later.
            match self.resolve_share_url(url).await {
                Some((c, u)) => (c, Some(u)),
                None => return Err(err("couldn't read the shared link")),
            }
        } else {
            (code.to_string(), None)
        };
        let Some(pk) = shortcode_pk(&resolved_code) else { return Ok(gone) };
        match self.api_get(&format!("media/{pk}/info/"), &[]).await {
            Ok(v) => {
                let mut out = v.pointer("/items/0").and_then(media_preview).unwrap_or(gone);
                if let Some(obj) = out.as_object_mut() {
                    if !resolved_code.is_empty() {
                        obj.insert("code".into(), json!(resolved_code));
                    }
                    if let Some(u) = resolved_url {
                        obj.insert("url".into(), json!(u));
                    }
                }
                Ok(out)
            }
            Err(e) => {
                let m = e.to_string().to_lowercase();
                if m.contains("not found") || m.contains("unavailable") { Ok(gone) } else { Err(e) }
            }
        }
    }

    /// Puts what was read of a shared post into its message (the app redraws it).
    fn apply_share(&self, room: &str, remote_id: &str, data: &Value) {
        self.inbox.update_content(room, remote_id, |c| merge_share(c, data));
    }
}

/// Whether a kept post is recent enough to show: its picture link valid for another day
/// (Instagram signs them for a few days), a post that was gone looked at again after a day.
fn share_fresh(data: &str, ts: i64) -> bool {
    let v: Value = serde_json::from_str(data).unwrap_or(Value::Null);
    if v.get("gone").is_some() {
        return ts > now_ms() - 86_400_000;
    }
    link_expiry(v.get("image").and_then(Value::as_str).unwrap_or("")) > now_ms() / 1000 + 86_400
}

/// Merges a read post into a message's content; false when nothing changed.
fn merge_share(c: &mut Value, data: &Value) -> bool {
    let Some(share) = c.get_mut(SHARE).and_then(Value::as_object_mut) else { return false };
    if data.get("gone").is_some() {
        return share.insert("gone".into(), json!(true)).is_none();
    }
    if share.get("image") == data.get("image")
        && share.get("video") == data.get("video")
        && data.get("id").is_none_or(|id| share.get("id") == Some(id))
    {
        return false;
    }
    share.remove("gone");
    for (k, v) in data.as_object().into_iter().flatten() {
        if !(v.is_null() || *v == "" || *v == 0) {
            share.insert(k.clone(), v.clone());
        }
    }
    let (image, author, caption) = (share.get("image").cloned(), share.get("author").cloned(), share.get("caption").cloned());
    // The plain link card the other apps read.
    if let Some(p) = c.pointer_mut("/com.beeper.linkpreviews/0").and_then(Value::as_object_mut) {
        for (k, v) in [("og:image", image), ("og:title", author), ("og:description", caption)] {
            if let Some(v) = v.filter(|v| v != "")
                && (k == "og:image" || p.get(k).is_none_or(|o| o == "")) {
                    p.insert(k.into(), v);
                }
        }
    }
    true
}

/// A web SlideMessage as the app's message content (None for what isn't shown).
/// Links of Instagram's and Facebook's picture servers.
pub(crate) fn is_cdn(url: &str) -> bool {
    crate::cdn::on(url, &["cdninstagram.com", "fbcdn.net", "fbsbx.com", "instagram.com"])
}

pub fn content_of(n: &Value) -> Option<Value> {
    let text = n.get("text_body").and_then(Value::as_str).unwrap_or("");
    let snippet = n.get("igd_snippet").and_then(Value::as_str).unwrap_or(text);
    let c = n.get("content").cloned().unwrap_or(Value::Null);
    match n.get("content_type").and_then(Value::as_str).unwrap_or("") {
        "TEXT" if !text.is_empty() => Some(json!({ "msgtype": "m.text", "body": text })),
        "IMAGES" => {
            let a = c.pointer("/attachments/0").cloned().unwrap_or(Value::Null);
            let url = a.get("attachment_cdn_url").or_else(|| a.get("preview_cdn_url")).and_then(Value::as_str)?;
            Some(json!({ "msgtype": "m.image", "body": "Photo", "url": url,
                         "info": { "w": a.get("preview_width").cloned().unwrap_or(json!(0)), "h": a.get("preview_height").cloned().unwrap_or(json!(0)), "mimetype": "image/jpeg" } }))
        }
        "VIDEOS" => {
            let a = c.pointer("/attachments/0").cloned().unwrap_or(Value::Null);
            let url = a.get("attachment_cdn_url").or_else(|| a.get("playable_url")).and_then(Value::as_str)?;
            Some(json!({ "msgtype": "m.video", "body": "Video", "url": url, "info": { "mimetype": "video/mp4" } }))
        }
        "AUDIOS" => {
            let a = c.pointer("/audio_attachments/0").cloned().unwrap_or(Value::Null);
            let url = a.get("attachment_cdn_url").and_then(Value::as_str)?;
            let ms: i64 = a.get("playable_duration_ms").and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or(0);
            let wave: Vec<i64> = a.get("waveform_data").and_then(Value::as_array).map(|w| w.iter().map(|x| (x.as_f64().unwrap_or(0.0) * 1024.0) as i64).collect()).unwrap_or_default();
            Some(json!({ "msgtype": "m.audio", "body": "Voice message", "url": url, "info": { "duration": ms, "mimetype": "audio/mp4" },
                         "org.matrix.msc3245.voice": {}, "org.matrix.msc1767.audio": { "duration": ms, "waveform": wave } }))
        }
        // Instagram's stickers and GIPHY's GIFs: the picture, shown without a bubble.
        ty if ["STICKER", "ANIMATED", "GIF", "GIPHY"].iter().any(|k| ty.contains(k)) && sticker_url(&c).is_some() => {
            Some(json!({ "msgtype": "m.image", "type": "m.sticker", "body": "Sticker", "url": sticker_url(&c), "info": { "mimetype": "image/webp" } }))
        }
        ty => {
            // Group polls: question and answers, as the app's other polls (votes stay on
            // Instagram until its vote call is known).
            if let Some(p) = poll_of(n, &c) {
                return Some(p);
            }
            // A group poll as instagram.com's thread reads give it (`GROUP_POLL_XMAT`): only its
            // words (`text_fragments`), not its answers. Shown with those words rather than
            // dropped; the poll itself needs instagram.com's own poll read.
            if ty.contains("POLL") {
                return Some(poll_words(&c, snippet));
            }
            note_unknown(ty, n);
            // Shared reels, posts and links: the link with a preview card (picture, author, caption).
            if let Some(mut m) = share_of(&c, snippet) {
                // A story that mentions the user ("Mentioned you in their story"): it can be added
                // to the user's own story. Instagram's words for it are kept (in its language).
                if n.get("content_type").and_then(Value::as_str) == Some("MONTAGE_SHARE_XMA")
                    && m.pointer(&format!("/{SHARE}/kind")).and_then(Value::as_str) == Some("story")
                {
                    m[SHARE]["mention"] = json!(true);
                    if let Some(e) = c.pointer("/xma/eyebrow_text").and_then(Value::as_str).filter(|e| !e.is_empty()) {
                        m[SHARE]["eyebrow"] = json!(e);
                    }
                }
                return Some(m);
            }
            // Other shares: their link when there is one, else what the app shows.
            let link = find_str(&c, "target_url").or_else(|| find_str(&c, "xma_url")).filter(|u| u.starts_with("https://"));
            match link {
                Some(url) => Some(share_content(&plain_link(&url), Map::new(), Map::new(), snippet)),
                None if !snippet.is_empty() => Some(json!({ "msgtype": "m.notice", "body": snippet })),
                None => None,
            }
        }
    }
}

/// Logs the shape of a kind of message not read yet, once per kind and run, so a phone's log
/// tells what it holds (the log stays on the phone).
fn note_unknown(ty: &str, n: &Value) {
    // Every kind not read yet, and anything that speaks of a poll (once per message).
    const KNOWN: &[&str] = &["XMA", "SHARE", "TEXT", "IMAGES", "VIDEOS", "AUDIOS", "LINK"];
    let raw = n.to_string();
    let poll = raw.to_ascii_lowercase().contains("poll");
    if !poll && KNOWN.iter().any(|k| ty.contains(k)) {
        return;
    }
    let key = if poll { format!("poll:{}", n.get("id").or_else(|| n.get("message_id")).and_then(Value::as_str).unwrap_or(ty)) } else { ty.to_string() };
    static SEEN: std::sync::Mutex<std::collections::VecDeque<String>> = std::sync::Mutex::new(std::collections::VecDeque::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.contains(&key) {
        return;
    }
    // Each poll message adds a key: the oldest go, so a long run doesn't keep them all.
    if seen.len() >= 200 {
        seen.pop_front();
    }
    seen.push_back(key);
    // Its shape only: keys and kinds of values, never the words, names or links it holds.
    fn shape(v: &Value, depth: usize) -> Value {
        match v {
            Value::Object(o) if depth < 6 => Value::Object(o.iter().map(|(k, v)| (k.clone(), shape(v, depth + 1))).collect()),
            Value::Array(a) if depth < 6 => Value::Array(a.iter().take(2).map(|v| shape(v, depth + 1)).collect()),
            Value::Object(_) => json!("{…}"),
            Value::Array(_) => json!("[…]"),
            Value::String(_) => json!("s"),
            Value::Number(_) => json!(0),
            other => other.clone(),
        }
    }
    let raw = shape(n, 0).to_string();
    let cut = raw.char_indices().nth(4000).map(|(i, _)| i).unwrap_or(raw.len());
    log::warn!("instagram: message kind {ty:?} not read yet: {}", &raw[..cut]);
}

/// A group poll as the app's poll (`org.matrix.msc3381.poll.start`), wherever Instagram puts its
/// question and answers in the message: an object with a question and a list of answers. Its
/// counts, the viewer's own choice and the IDs a vote needs (the poll's, each answer's) are kept
/// in `com.omnichat.ig_poll` when Instagram gives them.
fn poll_of(n: &Value, c: &Value) -> Option<Value> {
    let ty = n.get("content_type").and_then(Value::as_str).unwrap_or("");
    if !ty.contains("POLL") && !c.to_string().to_ascii_lowercase().contains("poll") {
        return None;
    }
    fn text(v: &Value, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|k| match v.get(*k) {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(o @ Value::Object(_)) => o.get("text").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
            _ => None,
        })
    }
    fn id(v: &Value, keys: &[&str]) -> Option<String> {
        keys.iter().find_map(|k| match v.get(*k) {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        })
    }
    struct Answer {
        text: String,
        count: i64,
        id: Option<String>,
        voted: bool,
    }
    fn find(v: &Value, depth: u8) -> Option<(String, Vec<Answer>, Option<String>)> {
        if depth > 6 {
            return None;
        }
        match v {
            Value::Object(o) => {
                let q = text(v, &["question", "question_text", "poll_question", "title", "poll_title"]);
                let opts = ["options", "poll_options", "answers", "choices", "tallies"]
                    .iter()
                    .find_map(|k| o.get(*k).and_then(Value::as_array).filter(|a| a.len() >= 2));
                if let (Some(q), Some(opts)) = (q, opts) {
                    let answers: Vec<Answer> = opts
                        .iter()
                        .filter_map(|a| {
                            let t = text(a, &["text", "option_text", "title", "answer"])?;
                            let count = ["vote_count", "voters_count", "votes_count", "count", "total_count"].iter().find_map(|k| a.get(*k).and_then(|x| x.as_i64().or_else(|| x.as_str()?.parse().ok()))).unwrap_or(0);
                            let voted = ["viewer_has_voted", "is_voted_by_viewer", "voted_by_viewer", "viewer_voted", "is_selected", "is_voted"].iter().any(|k| a.get(*k) == Some(&Value::Bool(true)));
                            Some(Answer { text: t, count, id: id(a, &["option_id", "id", "option_fbid"]), voted })
                        })
                        .collect();
                    if answers.len() >= 2 {
                        return Some((q, answers, id(v, &["poll_id", "id", "poll_fbid"])));
                    }
                }
                o.values().find_map(|x| find(x, depth + 1))
            }
            Value::Array(a) => a.iter().find_map(|x| find(x, depth + 1)),
            _ => None,
        }
    }
    let (question, answers, poll_id) = find(c, 0).or_else(|| find(n, 0))?;
    let list: Vec<Value> = answers.iter().enumerate().map(|(i, a)| json!({ "id": i.to_string(), "org.matrix.msc1767.text": a.text })).collect();
    let counts: Map<String, Value> = answers.iter().enumerate().map(|(i, a)| (i.to_string(), json!(a.count))).collect();
    let mine: Vec<String> = answers.iter().enumerate().filter(|(_, a)| a.voted).map(|(i, _)| i.to_string()).collect();
    let body = std::iter::once(format!("📊 {question}")).chain(answers.iter().map(|a| format!("• {}", a.text))).collect::<Vec<_>>().join("\n");
    let mut ig = json!({ "counts": counts, "mine": mine });
    if let Some(p) = poll_id {
        ig["poll_id"] = json!(p);
    }
    if answers.iter().all(|a| a.id.is_some()) {
        ig["option_ids"] = json!(answers.iter().map(|a| a.id.clone().unwrap_or_default()).collect::<Vec<_>>());
    }
    Some(json!({
        "msgtype": "m.text", "body": body,
        "org.matrix.msc3381.poll.start": { "question": { "org.matrix.msc1767.text": question }, "kind": "org.matrix.msc3381.poll.disclosed", "max_selections": 1, "answers": list },
        "com.omnichat.ig_poll": ig,
    }))
}

/// A poll known only by its words: a line in the chat, marked so a later read of the same
/// message with its answers turns it into the poll.
fn poll_words(c: &Value, snippet: &str) -> Value {
    let words: String = c["text_fragments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| f["plaintext"].as_str())
        .collect::<Vec<_>>()
        .join("");
    let words = if words.trim().is_empty() { snippet.trim().to_string() } else { words.trim().to_string() };
    let body = if words.is_empty() { "📊 Poll".to_string() } else { format!("📊 {words}") };
    json!({ "msgtype": "m.text", "body": body, "com.omnichat.ig_poll_words": true })
}

/// Whether a poll's votes changed between two copies of it (its counts or the viewer's choice).
pub(crate) fn poll_votes_changed(before: &Value, after: &Value) -> bool {
    let (b, a) = (&before["com.omnichat.ig_poll"], &after["com.omnichat.ig_poll"]);
    !b.is_null() && (b["counts"] != a["counts"] || b["mine"] != a["mine"])
}

/// Where a share's structured card goes in the message (the app's Instagram card).
pub const SHARE: &str = "com.omnichat.ig_share";

/// Whether a share's link is a web address or plain words (not `intent:`, `file:`…).
fn web_or_plain(u: &str) -> bool {
    let lower = u.trim_start().to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return true;
    }
    match lower.split_once(':') {
        Some((scheme, rest)) => {
            let looks_like_scheme = !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c));
            !looks_like_scheme || rest.is_empty() || rest.starts_with(char::is_whitespace)
        }
        None => true,
    }
}

/// A share (`SlideMessageXMAContent`): reels, posts, profiles, stories and outside links.
/// `SHARE` holds what the Instagram card shows; `com.beeper.linkpreviews` the plain card
/// under the link, as in the other networks.
fn share_of(c: &Value, snippet: &str) -> Option<Value> {
    let x = c.get("xma").filter(|x| x.is_object())?;
    let s = |k: &str| x.get(k).and_then(Value::as_str).filter(|v| !v.is_empty()).map(str::to_string);
    // A web link only: the sender's text can't make the card open another kind of address.
    let url = s("target_url")
        .or_else(|| c.get("xma_text_body").and_then(Value::as_str).map(str::to_string))
        .map(|u| plain_link(&u))
        .filter(|u| web_or_plain(u))
        .unwrap_or_default();
    let pic = x.get("preview_image").filter(|p| p.is_object()).or_else(|| x.get("xmaPreviewImage")).cloned().unwrap_or(Value::Null);
    let image = pic.get("url").and_then(Value::as_str).filter(|u| u.starts_with("https://")).unwrap_or_default().to_string();
    if url.is_empty() && image.is_empty() {
        // A share Instagram no longer shows ("Story unavailable"): its own words.
        let words: Vec<String> = [s("eyebrow_text"), s("caption_body_text")].into_iter().flatten().collect();
        if words.is_empty() {
            return None;
        }
        return Some(json!({ "msgtype": "m.notice", "body": words.join("\n") }));
    }
    let mut card = Map::new();
    let mut preview = Map::new();
    let title = s("header_title_text").or_else(|| s("title_text")).unwrap_or_default();
    let caption = s("caption_body_text").or_else(|| s("subtitle_text")).unwrap_or_default();
    // The header of a post or reel share is its author, with their photo.
    card.insert("author".into(), json!(s("header_title_text").unwrap_or_default()));
    card.insert("author_avatar".into(), json!(x.pointer("/header_icon/url").and_then(Value::as_str).unwrap_or("")));
    card.insert("caption".into(), json!(caption));
    card.insert("image".into(), json!(image));
    for k in ["width", "height"] {
        if let Some(n) = pic.get(k).and_then(Value::as_i64).filter(|n| *n > 0) {
            card.insert(k[..1].into(), json!(n));
        }
    }
    preview.insert("og:title".into(), json!(title));
    preview.insert("og:description".into(), json!(caption));
    preview.insert("og:image".into(), json!(image));
    Some(share_content(&url, card, preview, snippet))
}

/// A share's message: its link as the text, with both cards.
fn share_content(url: &str, mut card: Map<String, Value>, mut preview: Map<String, Value>, snippet: &str) -> Value {
    let (kind, code) = share_target(url);
    card.insert("kind".into(), json!(kind));
    card.insert("code".into(), json!(code));
    card.insert("url".into(), json!(url));
    card.retain(|_, v| *v != "");
    preview.insert("matched_url".into(), json!(url));
    preview.insert("og:url".into(), json!(url));
    let body = if !url.is_empty() { url.to_string() } else if !snippet.is_empty() { snippet.to_string() } else { "Shared post".into() };
    json!({ "msgtype": "m.text", "body": body, SHARE: card, "com.beeper.linkpreviews": [preview] })
}

/// What a link points at: ("reel" | "post" | "story" | "profile" | "link", code), the code
/// being the post's shortcode, the story item's ID or the username.
/// An instagram.com address, parsed: https, one of the site's own hosts, no port, user or
/// password in it. Only such an address is sent the session's cookies: a link in a message
/// is someone else's text, and "instagram.com" in its query or inside a longer host name
/// proves nothing.
pub(crate) fn instagram_url(u: &str) -> Option<url::Url> {
    let url = url::Url::parse(u.trim()).ok()?;
    let host = matches!(url.host_str(), Some("instagram.com" | "www.instagram.com" | "m.instagram.com"));
    (url.scheme() == "https" && host && url.port().is_none() && url.username().is_empty() && url.password().is_none()).then_some(url)
}

/// Whether a link is an instagram.com `/share/...` link (its token is not a shortcode).
pub(crate) fn is_share_link(u: &str) -> bool {
    instagram_url(u).is_some_and(|url| url.path().starts_with("/share/"))
}

/// The reel or post a resolved share link names (its shortcode and address).
fn share_found(u: &str) -> Option<(String, String)> {
    let (kind, code) = share_target(u);
    (matches!(kind, "reel" | "post") && !code.is_empty() && !is_share_link(u)).then(|| (code, u.to_string()))
}

/// One redirect of a share link.
#[derive(Debug, PartialEq)]
enum ShareHop {
    /// It names the post: no request more.
    Found(String, String),
    /// Another instagram.com address to read.
    Next(url::Url),
    /// Elsewhere than instagram.com: not followed (it would be sent the cookies).
    Stop,
}

fn share_hop(cur: &url::Url, location: &str) -> ShareHop {
    let Ok(next) = cur.join(location.trim()) else { return ShareHop::Stop };
    if let Some((code, u)) = share_found(next.as_str()) {
        return ShareHop::Found(code, u);
    }
    match instagram_url(next.as_str()) {
        Some(u) => ShareHop::Next(u),
        None => ShareHop::Stop,
    }
}

fn share_target(url: &str) -> (&'static str, String) {
    let rest = ["https://www.instagram.com", "https://instagram.com", "https://m.instagram.com"].iter().find_map(|h| url.strip_prefix(h));
    let Some(path) = rest.filter(|p| p.is_empty() || p.starts_with(['/', '?'])) else { return ("link", String::new()) };
    let seg: Vec<&str> = path.split(['?', '#']).next().unwrap_or("").split('/').filter(|s| !s.is_empty()).collect();
    let code_ok = |c: &&&str| c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-');
    if seg.len() >= 2 && seg[0] == "share" {
        let kind = match seg.get(1).copied() {
            Some("p") => "post",
            Some("reel" | "reels") => "reel",
            _ => "reel",
        };
        let code = seg.last().copied().unwrap_or("");
        if code_ok(&&code) {
            return (kind, code.to_string());
        }
    }
    if let Some(i) = seg.iter().position(|s| matches!(*s, "p" | "reel" | "reels" | "tv"))
        && let Some(code) = seg.get(i + 1).filter(code_ok) {
            return (if seg[i] == "p" { "post" } else { "reel" }, code.to_string());
        }
    if seg.len() >= 3 && seg[0] == "stories" {
        return ("story", seg[2].to_string());
    }
    const PAGES: [&str; 10] = ["explore", "direct", "accounts", "reels", "stories", "about", "legal", "developer", "web", "challenge"];
    if let [user] = seg.as_slice()
        && !PAGES.contains(user) && user.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '.') {
            return ("profile", user.to_string());
        }
    ("link", String::new())
}

/// The media ID behind a shortcode: the code is the ID in base64url (a private post's code
/// has more characters after the first 11).
pub fn shortcode_pk(code: &str) -> Option<String> {
    const ABC: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut n: u128 = 0;
    for ch in code.chars().take(11) {
        n = n * 64 + ABC.find(ch)? as u128;
    }
    (n > 0).then(|| n.to_string())
}

/// A post as its share card shows it, from /api/v1/media/<pk>/info/ (`items[0]`): the
/// picture (a carousel's first), the video of a reel, size, author, caption, and the rest
/// the post viewer shows.
pub fn media_preview(it: &Value) -> Option<Value> {
    let list = |v: &Value, p: &str| v.pointer(p).and_then(Value::as_array).cloned().unwrap_or_default();
    let one = |m: &Value| {
        let (image, video) = (best_candidate(&list(m, "/image_versions2/candidates")), best_candidate(&list(m, "/video_versions")));
        json!({ "kind": if video.is_empty() { "image" } else { "video" }, "image": image, "video": video })
    };
    let num = |v: &Value, k: &str| v.get(k).and_then(|n| n.as_i64().or_else(|| n.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0);
    let items = list(it, "/carousel_media");
    let first = items.first().unwrap_or(it);
    let main = one(first);
    let image = main["image"].as_str().unwrap_or("").to_string();
    if image.is_empty() {
        return None;
    }
    let (w, h) = match (num(it, "original_width"), num(it, "original_height")) {
        (w, h) if w > 0 && h > 0 => (w, h),
        _ => (num(first, "original_width"), num(first, "original_height")),
    };
    let video = main["video"].as_str().unwrap_or("");
    let reel = it.get("product_type").and_then(Value::as_str) == Some("clips") || num(it, "media_type") == 2;
    let kind = if items.len() > 1 { "carousel" } else if reel { "reel" } else { "post" };
    let pk = it.get("pk").map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())).unwrap_or_default();
    let author = it.pointer("/user/username").and_then(Value::as_str).unwrap_or("");
    let author_avatar = it.pointer("/user/profile_pic_url").and_then(Value::as_str).unwrap_or("");
    let mut out = json!({
        "kind": kind, "id": pk, "image": image, "video": if items.len() > 1 { "" } else { video }, "w": w, "h": h,
        "author": author, "author_avatar": author_avatar,
        "owner": author, "owner_pic": author_avatar,
        "caption": it.pointer("/caption/text").and_then(Value::as_str).unwrap_or(""),
        "likes": num(it, "like_count"), "comments": num(it, "comment_count"), "ts": num(it, "taken_at") * 1000,
    });
    if items.len() > 1 {
        out["carousel"] = json!(items.iter().map(one).collect::<Vec<_>>());
    }
    Some(out)
}

/// Instagram's own links made whole (`/reel/…` → https://www.instagram.com/reel/…), and its
/// outside-link redirect (`l.instagram.com/?u=…`) replaced by the link itself.
pub(crate) fn plain_link(u: &str) -> String {
    if u.starts_with('/') {
        return format!("https://www.instagram.com{u}");
    }
    if let Some(q) = u.strip_prefix("https://l.instagram.com/?") {
        for part in q.split('&') {
            if let Some(v) = part.strip_prefix("u=")
                && let Ok(d) = percent_encoding::percent_decode_str(v).decode_utf8()
                    && (d.starts_with("https://") || d.starts_with("http://")) {
                        return d.into_owned();
                    }
        }
    }
    u.to_string()
}

/// The first string value under this key, anywhere in v.
/// The picture of a sticker or GIF, wherever Instagram put it.
fn sticker_url(c: &Value) -> Option<String> {
    ["attachment_cdn_url", "webp_url", "image_url", "uri", "url", "preview_cdn_url"]
        .iter()
        .find_map(|k| find_str(c, k).filter(|u| u.starts_with("https://")))
}

fn find_str(v: &Value, key: &str) -> Option<String> {
    match v {
        Value::Object(m) => {
            if let Some(Value::String(s)) = m.get(key) {
                return Some(s.clone());
            }
            m.values().find_map(|x| find_str(x, key))
        }
        Value::Array(a) => a.iter().find_map(|x| find_str(x, key)),
        _ => None,
    }
}

/// The largest version no wider than 1440 px.
pub fn best_candidate(list: &[Value]) -> String {
    let mut best: Option<&Value> = None;
    for c in list {
        let w = c.get("width").and_then(Value::as_i64).unwrap_or(0);
        if w > 1440 {
            continue;
        }
        if best.is_none_or(|b| w > b.get("width").and_then(Value::as_i64).unwrap_or(0)) {
            best = Some(c);
        }
    }
    best.or(list.first()).and_then(|c| c.get("url")).and_then(Value::as_str).unwrap_or("").to_string()
}

/// The variables of the profile query (`DOC_PROFILE`) for an account ID, as instagram.com sends them.
pub fn profile_vars(igid: &str) -> Value {
    json!({
        "enable_integrity_filters": true, "id": igid,
        "__relay_internal__pv__PolarisCannesGuardianExperienceEnabledrelayprovider": true,
        "__relay_internal__pv__PolarisCASB976ProfileEnabledrelayprovider": false,
        "__relay_internal__pv__PolarisProfileInformTreatmentBannerEnabledrelayprovider": false,
        "__relay_internal__pv__PolarisWebSchoolsEnabledrelayprovider": false,
        "__relay_internal__pv__PolarisProfileRingsGradientEnabledrelayprovider": true,
        "__relay_internal__pv__PolarisRepostsConsumptionEnabledrelayprovider": true,
        "__relay_internal__pv__PolarisShortDramaEnabledrelayprovider": true,
    })
}

/// A user of Instagram's REST answers, as the app lists people.
/// Whether the user can write to this account, when Instagram says: no "Message" button on its
/// profile (`remove_message_entrypoint`: messages closed to the user), blocked, or a memorial
/// account. None when the answer says nothing of it (search results, lists).
pub fn can_message(u: &Value) -> Option<bool> {
    let closed = u.get("remove_message_entrypoint").and_then(Value::as_bool);
    let blocking = u.pointer("/friendship_status/blocking").and_then(Value::as_bool);
    if closed.is_none() && blocking.is_none() {
        return None;
    }
    let memorial = u.get("is_memorialized").and_then(Value::as_bool).unwrap_or(false);
    Some(!closed.unwrap_or(false) && !blocking.unwrap_or(false) && !memorial)
}

pub fn user_out(u: &Value) -> Value {
    let id = u.get("pk_id").and_then(Value::as_str).map(String::from).or_else(|| u.get("pk").map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))).or_else(|| u.get("id").and_then(Value::as_str).map(String::from)).unwrap_or_default();
    let mut out = json!({
        "id": id, "username": u.get("username").and_then(Value::as_str).unwrap_or(""),
        "full_name": u.get("full_name").and_then(Value::as_str).unwrap_or(""),
        "pic": u.get("profile_pic_url").and_then(Value::as_str).unwrap_or(""),
        "verified": u.get("is_verified").and_then(Value::as_bool).unwrap_or(false),
        "private": u.get("is_private").and_then(Value::as_bool).unwrap_or(false),
    });
    // Their messaging ID (follower lists give it): what a new group is made with.
    if let Some(f) = u.get("fbid_v2").map(|f| f.as_str().map(String::from).unwrap_or_else(|| f.to_string())).filter(|f| f.chars().all(|c| c.is_ascii_digit()) && !f.is_empty()) {
        out["fbid"] = json!(f);
    }
    if let Some(c) = can_message(u) {
        out["can_message"] = json!(c);
    }
    out
}

/// Whether a GraphQL answer is Instagram's passing `field_exception` refusal: the error names
/// it and no field of the data came back (or no data at all).
fn field_exception(answer: &R<(Value, String)>) -> bool {
    match answer {
        Ok((data, errors)) => errors.contains("field_exception") && data.as_object().is_none_or(|o| o.values().all(Value::is_null)),
        Err(e) => e.to_string().contains("field_exception"),
    }
}

/// The cookies to write after an answer changed them (None: nothing to write yet). A session
/// without its sessionid is never written: logging out is decided elsewhere.
fn cookies_to_save(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>, due: bool) -> Option<String> {
    if before == after || !after.contains_key("sessionid") {
        return None;
    }
    let key_changed = ["sessionid", "csrftoken", "ds_user_id"].iter().any(|k| before.get(*k) != after.get(*k));
    (key_changed || due).then(|| join_cookies(after))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renewed_cookies_are_kept() {
        let jar = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<BTreeMap<_, _>>();
        let a = jar(&[("sessionid", "1"), ("csrftoken", "c"), ("rur", "x")]);
        // A renewed session is written at once.
        assert!(cookies_to_save(&a, &jar(&[("sessionid", "2"), ("csrftoken", "c"), ("rur", "x")]), false).is_some());
        // Only rur changed: written when due.
        let rur = jar(&[("sessionid", "1"), ("csrftoken", "c"), ("rur", "y")]);
        assert!(cookies_to_save(&a, &rur, false).is_none());
        assert!(cookies_to_save(&a, &rur, true).is_some());
        // Nothing changed, or the session taken back: nothing written.
        assert!(cookies_to_save(&a, &a, true).is_none());
        assert!(cookies_to_save(&a, &jar(&[("csrftoken", "c")]), true).is_none());
    }

    #[test]
    fn field_exception_is_retried() {
        let msg = "A server error field_exception occured. Check server logs for details. / Query error / 1675030".to_string();
        assert!(field_exception(&Ok((json!({"xdt_api__v1__direct_v2__edit": null}), msg.clone()))));
        assert!(field_exception(&Ok((Value::Null, msg.clone()))));
        assert!(field_exception(&Err(err(format!("Instagram (IGDirectEditMessageMutation): {msg}")))));
        // A field that came back, another error, or no error: no second call.
        assert!(!field_exception(&Ok((json!({"xdt_api__v1__direct_v2__edit": {"id": "1"}}), msg))));
        assert!(!field_exception(&Ok((json!({"x": null}), "Rate limited".into()))));
        assert!(!field_exception(&Ok((json!({"x": {}}), String::new()))));
        assert!(!field_exception(&Err(err("Instagram (IGDirectReactionSendMutation): login required"))));
    }

    #[test]
    fn contents() {
        let n = json!({"content_type": "TEXT", "text_body": "salut"});
        assert_eq!(content_of(&n).unwrap()["body"], "salut");
        let n = json!({"content_type": "AUDIOS", "content": {"audio_attachments": [{"attachment_cdn_url": "https://cdn.fbsbx.com/a", "playable_duration_ms": "10309", "waveform_data": [0, 0.5, 1]}]}});
        let c = content_of(&n).unwrap();
        assert_eq!(c["info"]["duration"], 10309);
        assert_eq!(c["org.matrix.msc1767.audio"]["waveform"][2], 1024);
        let n = json!({"content_type": "MONTAGE_SHARE_XMA", "content": {}, "igd_snippet": "a partagé une story"});
        assert_eq!(content_of(&n).unwrap()["msgtype"], "m.notice");
        assert_eq!(best_candidate(&[json!({"url": "a", "width": 2000}), json!({"url": "b", "width": 1080}), json!({"url": "c", "width": 640})]), "b");
    }
}

#[cfg(test)]
mod share_tests {
    use super::*;

    #[test]
    fn a_shared_reel_gets_a_preview_card() {
        // As the thread page sends a live shared reel (lab/ig-map2, anonymized).
        let n = json!({ "content_type": "MESSAGE_INLINE_SHARE", "text_body": "", "content": {
            "__typename": "SlideMessageXMAContent", "__isSlideMessageContent": "SlideMessageXMAContent", "xma_text_body": "",
            "xma": {
                "__typename": "SlideMessagePortraitXMA",
                "preview_image": { "url": "https://scontent.cdninstagram.com/x.jpg", "fallback_url": "/api/v1/direct_v2/x/", "width": 1080, "height": 1920, "preview_image_decoration_type": "REEL" },
                "header_icon": { "url": "https://scontent.cdninstagram.com/a.jpg" }, "header_subtitle_text": null,
                "header_title_text": "someone", "verified_type": "NOT_VERIFIED", "target_id": "1",
                "target_url": "https://www.instagram.com/reel/ABC123/?id=1_2&is_sponsored=false&is_from_ads=false",
                "favicon": null, "is_quoted": null, "xmaHeaderTitle": "someone",
                "xmaPreviewImage": { "preview_image_decoration_type": "REEL", "url": "https://scontent.cdninstagram.com/x.jpg" },
                "eyebrow_text": null, "collapsible_id": null } } });
        let m = content_of(&n).unwrap();
        assert_eq!(m["body"], "https://www.instagram.com/reel/ABC123/?id=1_2&is_sponsored=false&is_from_ads=false");
        let p = &m["com.beeper.linkpreviews"][0];
        assert_eq!(p["og:title"], "someone");
        assert_eq!(p["og:image"], "https://scontent.cdninstagram.com/x.jpg");
        assert_eq!(plain_link("https://l.instagram.com/?u=https%3A%2F%2Fvm.tiktok.com%2FZN%2F&e=1"), "https://vm.tiktok.com/ZN/");
    }

    #[test]
    fn only_instagram_addresses_are_share_links() {
        assert!(is_share_link("https://www.instagram.com/share/reel/BAabc123/"));
        assert!(is_share_link("https://instagram.com/share/p/BAabc123/"));
        assert!(is_share_link("https://m.instagram.com/share/BAabc123"));
        assert!(is_share_link("https://WWW.Instagram.com/share/BAabc123"));
        for evil in [
            "https://evil.tld/steal?x=instagram.com/share/",
            "https://evil.tld/instagram.com/share/x",
            "https://instagram.com.evil.tld/share/x",
            "https://www.instagram.com@evil.tld/share/x",
            "https://user:pw@www.instagram.com/share/x",
            "https://www.instagram.com:8443/share/x",
            "http://www.instagram.com/share/x",
            "https://notinstagram.com/share/x",
            "https://www.instagram.com/reel/abc/?next=/share/x",
            "instagram.com/share/x",
        ] {
            assert!(!is_share_link(evil), "{evil}");
        }
        assert!(instagram_url("https://evil.tld/?instagram.com").is_none());
    }

    #[test]
    fn share_redirects_stay_on_instagram() {
        let cur = instagram_url("https://www.instagram.com/share/reel/BAabc123/").unwrap();
        assert_eq!(share_hop(&cur, "/reel/Cz9_aB3-xYq/"), ShareHop::Found("Cz9_aB3-xYq".into(), "https://www.instagram.com/reel/Cz9_aB3-xYq/".into()));
        assert_eq!(share_hop(&cur, "https://instagram.com/p/Cz9_aB3-xYq/?igsh=1"), ShareHop::Found("Cz9_aB3-xYq".into(), "https://instagram.com/p/Cz9_aB3-xYq/?igsh=1".into()));
        assert_eq!(share_hop(&cur, "https://www.instagram.com/accounts/login/?next=%2Fshare%2F"), ShareHop::Next(instagram_url("https://www.instagram.com/accounts/login/?next=%2Fshare%2F").unwrap()));
        assert_eq!(share_hop(&cur, "/share/reel/BAother/"), ShareHop::Next(instagram_url("https://www.instagram.com/share/reel/BAother/").unwrap()));
        for away in [
            "https://evil.tld/reel/Cz9_aB3-xYq/",
            "https://evil.tld/?x=https://www.instagram.com/accounts/",
            "//evil.tld/share/x",
            "http://www.instagram.com/accounts/login/",
            "https://www.instagram.com.evil.tld/accounts/",
        ] {
            assert_eq!(share_hop(&cur, away), ShareHop::Stop, "{away}");
        }
    }
}

#[cfg(test)]
mod shared_post_tests {
    use super::*;
    use crate::inbox::ChangeListener;

    struct Quiet;
    impl ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    fn far() -> String {
        format!("{:x}", now_ms() / 1000 + 5 * 86_400)
    }

    /// `items[0]` of /api/v1/media/<pk>/info/ for a reel, shaped like a real answer.
    fn reel_item() -> Value {
        json!({ "pk": "3242026172426163754", "code": "Cz9_aB3-xYq", "media_type": 2, "product_type": "clips",
            "taken_at": 1_700_000_000, "like_count": 12, "comment_count": 3, "original_width": 720, "original_height": 1280,
            "image_versions2": { "candidates": [
                { "url": format!("https://scontent.cdninstagram.com/v/t51/r_n.jpg?oe={}", far()), "width": 720, "height": 1280 },
                { "url": "https://scontent.cdninstagram.com/v/t51/r_s.jpg", "width": 320, "height": 569 } ] },
            "video_versions": [ { "url": "https://scontent.cdninstagram.com/o1/v/t2/r.mp4", "width": 720, "height": 1280, "type": 101 } ],
            "user": { "pk": "1", "username": "some.creator", "profile_pic_url": "https://scontent.cdninstagram.com/v/t51/a.jpg" },
            "caption": { "text": "a caption" } })
    }

    #[test]
    fn shortcodes_are_media_ids() {
        assert_eq!(shortcode_pk("Cz9_aB3-xYq").as_deref(), Some("3242026172426163754"));
        assert_eq!(shortcode_pk("Cz9_aB3-xYqEXTRAPRIVATEPART").as_deref(), Some("3242026172426163754"));
        assert_eq!(shortcode_pk("not!valid"), None);
    }

    #[test]
    fn links_say_what_they_share() {
        assert_eq!(share_target("https://www.instagram.com/reel/Cz9_aB3-xYq/?id=1_2&x=false"), ("reel", "Cz9_aB3-xYq".into()));
        assert_eq!(share_target("https://www.instagram.com/some.creator/p/Cz9_aB3-xYq/"), ("post", "Cz9_aB3-xYq".into()));
        assert_eq!(share_target("https://www.instagram.com/stories/some.creator/3242026172426163754/"), ("story", "3242026172426163754".into()));
        assert_eq!(share_target("https://www.instagram.com/some.creator/?utm_source=ig"), ("profile", "some.creator".into()));
        assert_eq!(share_target("https://www.instagram.com/explore/"), ("link", String::new()));
        assert_eq!(share_target("https://www.instagram.com.evil.example/reel/X/"), ("link", String::new()));
        assert_eq!(share_target("https://vm.tiktok.com/ZN/"), ("link", String::new()));
    }

    #[test]
    fn a_reel_share_carries_its_card() {
        // As the web inbox sends a shared reel (SlideMessagePortraitXMA).
        let n = json!({ "content_type": "MESSAGE_INLINE_SHARE", "content": { "__typename": "SlideMessageXMAContent", "xma_text_body": "", "xma": {
            "__typename": "SlideMessagePortraitXMA",
            "preview_image": { "url": "https://scontent.cdninstagram.com/v/t51/p.jpg", "width": 1080, "height": 1920 },
            "header_icon": { "url": "https://scontent.cdninstagram.com/v/t51/a.jpg" },
            "header_title_text": "some.creator", "target_id": "3242026172426163754",
            "target_url": "https://www.instagram.com/reel/Cz9_aB3-xYq/?id=3242026172426163754_1" } } });
        let m = content_of(&n).unwrap();
        let card = &m[SHARE];
        assert_eq!((card["kind"].as_str(), card["code"].as_str()), (Some("reel"), Some("Cz9_aB3-xYq")));
        assert_eq!((card["w"].as_i64(), card["h"].as_i64()), (Some(1080), Some(1920)));
        assert_eq!(card["author"], "some.creator");
        assert_eq!(card["author_avatar"], "https://scontent.cdninstagram.com/v/t51/a.jpg");
        assert!(card.get("caption").is_none());
        assert_eq!(m["com.beeper.linkpreviews"][0]["og:image"], "https://scontent.cdninstagram.com/v/t51/p.jpg");
    }

    #[test]
    fn a_share_without_picture_is_filled_from_the_post() {
        let n = json!({ "content_type": "MONTAGE_SHARE_XMA", "content": { "xma": { "__typename": "SlideMessageStandardXMA",
            "target_url": "/reel/Cz9_aB3-xYq/" } } });
        let mut m = content_of(&n).unwrap();
        assert_eq!(m["body"], "https://www.instagram.com/reel/Cz9_aB3-xYq/");
        assert!(m[SHARE].get("image").is_none());
        let data = media_preview(&reel_item()).unwrap();
        assert!(merge_share(&mut m, &data));
        let card = &m[SHARE];
        assert_eq!(card["kind"], "reel");
        assert!(card["image"].as_str().unwrap().contains("r_n.jpg"));
        assert_eq!(card["video"], "https://scontent.cdninstagram.com/o1/v/t2/r.mp4");
        assert_eq!((card["w"].as_i64(), card["h"].as_i64()), (Some(720), Some(1280)));
        assert_eq!((card["author"].as_str(), card["caption"].as_str()), (Some("some.creator"), Some("a caption")));
        let p = &m["com.beeper.linkpreviews"][0];
        assert_eq!((p["og:image"].as_str(), p["og:title"].as_str()), (card["image"].as_str(), Some("some.creator")));
        assert!(!merge_share(&mut m, &data), "the same post twice changes nothing");
        assert!(merge_share(&mut m, &json!({ "gone": true })) && m[SHARE]["gone"] == true);
    }

    #[test]
    fn carousels_list_their_pictures() {
        let pic = |n: &str| json!({ "media_type": 1, "original_width": 1080, "original_height": 1350,
            "image_versions2": { "candidates": [ { "url": format!("https://scontent.cdninstagram.com/v/t51/{n}.jpg"), "width": 1080, "height": 1350 } ] } });
        let it = json!({ "pk": 7, "media_type": 8, "product_type": "carousel_container", "carousel_media": [pic("one"), pic("two")],
            "image_versions2": { "candidates": [] }, "user": { "username": "someone" }, "caption": null });
        let p = media_preview(&it).unwrap();
        assert_eq!((p["kind"].as_str(), p["id"].as_str()), (Some("carousel"), Some("7")));
        assert_eq!(p["image"], "https://scontent.cdninstagram.com/v/t51/one.jpg");
        assert_eq!((p["w"].as_i64(), p["h"].as_i64()), (Some(1080), Some(1350)));
        assert_eq!(p["carousel"][1]["image"], "https://scontent.cdninstagram.com/v/t51/two.jpg");
        assert_eq!(media_preview(&json!({ "image_versions2": { "candidates": [] } })), None);
    }

    #[test]
    fn unavailable_shares_say_so() {
        let n = json!({ "content_type": "MONTAGE_SHARE_XMA", "content": { "xma_text_body": "", "xma": {
            "__typename": "SlideMessageExpiredPlaceholderXMA", "eyebrow_text": "Shared a story", "caption_body_text": "Story unavailable" } } });
        let m = content_of(&n).unwrap();
        assert_eq!((m["msgtype"].as_str(), m["body"].as_str()), (Some("m.notice"), Some("Shared a story\nStory unavailable")));
    }

    #[test]
    fn sending_uses_the_threads_new_id() {
        let dir = std::env::temp_dir().join(format!("omni-ig-fbid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, 0);
        // Not listed yet: the key is all there is.
        assert_eq!(ig.thread_fbid("17845790313197811|340282366841710301244259345961929162750"), "17845790313197811");
        // As PolarisDirectInboxQuery lists a migrated thread (IDs anonymized).
        let t = json!({ "thread_key": "17845790313197811", "thread_fbid": "1170944352075774", "id": "1170944352075774",
                        "thread_id": "340282366841710301244259345961929162750", "is_group": false, "users": [] });
        ig.upsert_thread(&t);
        assert_eq!(ig.thread_fbid("17845790313197811|340282366841710301244259345961929162750"), "1170944352075774");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn two_accounts(name: &str) -> (std::path::PathBuf, Ig, Ig) {
        let dir = std::env::temp_dir().join(format!("omni-ig-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let (a, b) = (Ig::new(inbox.clone(), 0), Ig::new(inbox.clone(), 2));
        inbox.set_setting(&a.skey("user_id"), "111");
        inbox.set_setting(&b.skey("user_id"), "222");
        (dir, a, b)
    }

    #[test]
    fn a_link_elsewhere_is_never_requested() {
        let (dir, a, _) = two_accounts("evil-share");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for evil in ["https://evil.tld/steal?x=instagram.com/share/", "https://instagram.com.evil.tld/share/x", "http://www.instagram.com/share/x"] {
            assert_eq!(rt.block_on(a.resolve_share_url(evil)), None, "{evil}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stories_seen_here_are_kept_per_account() {
        let (dir, a, b) = two_accounts("seen-here");
        a.seen_here("owner1", "900", 1_000);
        assert_eq!((a.seen_here_upto("owner1"), b.seen_here_upto("owner1")), (1_000, 0));
        assert!(a.seen_item_here("900") && !b.seen_item_here("900"));
        // What was kept before, for no account, still counts for each.
        a.inbox.db().execute("INSERT INTO ig_seen_here (owner, upto) VALUES ('owner2', 50)", []).unwrap();
        a.inbox.db().execute("INSERT INTO status_seen (event_id) VALUES ('ig:901')", []).unwrap();
        assert_eq!((a.seen_here_upto("owner2"), b.seen_here_upto("owner2")), (50, 50));
        assert!(a.seen_item_here("901") && b.seen_item_here("901"));
        b.seen_here("owner2", "902", 70);
        assert_eq!((a.seen_here_upto("owner2"), b.seen_here_upto("owner2")), (50, 70));
        // The account that opened someone's stories is the one a ghost view is filed under.
        a.opened_stories(&["owner3".into()]);
        assert!(a.opened_stories_at("owner3") > 0 && b.opened_stories_at("owner3") == 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_ended_web_session_keeps_the_account_to_reconnect() {
        let (dir, a, b) = two_accounts("web-ended");
        a.inbox.set_setting(&a.skey("cookies"), "sessionid=s; csrftoken=c; ds_user_id=111");
        a.inbox.set_setting(&a.skey("username"), "alice");
        b.inbox.set_setting(&b.skey("cookies"), "sessionid=t; ds_user_id=222");
        assert!(a.paired() && !a.web_ended());
        assert!(a.end_web_session());
        // Signed out as after an expired session: no web session, the same ID and name.
        assert!(!a.paired() && a.web_ended() && a.lock().stopped);
        assert_eq!((a.me().as_deref(), a.my_name().as_str()), (Some("111"), "alice"));
        assert_eq!(a.bridge_state(), "BAD_CREDENTIALS");
        assert!(b.paired() && !b.web_ended(), "only its own account");
        // Logged in again (as the app): no longer to reconnect.
        a.set_native_mode(true);
        a.inbox.set_setting(&a.skey("native.token"), "tok");
        assert!(a.paired() && !a.web_ended());
        assert!(!a.end_web_session(), "an account logged in as the app keeps its session");
        assert!(a.paired());
        // A logout forgets the mark with the rest.
        a.set_native_mode(false);
        a.end_web_session();
        a.logout();
        assert!(!a.web_ended() && a.inbox.setting(&a.skey("web_ended")).unwrap_or_default().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refused_call_is_checked_per_account() {
        let (dir, a, b) = two_accounts("expired");
        a.expired();
        assert!(a.lock().expired_checked > 0);
        assert_eq!(b.lock().expired_checked, 0, "account A's 401 must not hold back B's check");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_second_refusal_plans_a_check_instead_of_stopping() {
        let (dir, a, _b) = two_accounts("expired-twice");
        a.expired();
        assert!(a.lock().retry_pending, "the first 401 plans a check");
        let first = a.lock().expired_checked;
        // The second within 5 min: still one check planned, for after the 5 min.
        a.lock().retry_pending = false;
        a.expired();
        assert!(a.lock().retry_pending, "a second 401 must not leave the account stopped");
        assert!(a.lock().expired_checked >= first + 290_000);
        // Disconnected on purpose: nothing is planned.
        a.disconnect();
        a.lock().retry_pending = false;
        a.expired();
        assert!(!a.lock().retry_pending);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_login_page_ends_a_session() {
        assert!(is_login_url("/accounts/login/"));
        assert!(!is_login_url("/direct/inbox/"));
        // Pages where instagram.com wants the account checked: never followed, never asked again.
        for p in ["/challenge/", "/challenge/action/AXH/", "/accounts/scraping_warning/", "/accounts/suspended", "/checkpoint/1/", "/auth_platform/codeentry/", "/consent/"] {
            assert!(is_verification_url(p), "{p}");
        }
        for p in ["/direct/inbox/", "/accounts/login/", "/some.user/", "/accounts/edit/"] {
            assert!(!is_verification_url(p), "{p}");
        }
        // Meta's consent questions keep the session: the account waits for the user's answer.
        for p in ["/consent/", "/privacy/consent/", "/terms/unblock/"] {
            assert!(is_consent_url(p), "{p}");
        }
        for p in ["/challenge/", "/accounts/suspended/", "/direct/inbox/"] {
            assert!(!is_consent_url(p), "{p}");
        }
        assert!(is_verification_answer(r#"{"message":"challenge_required","challenge":{"url":"x"}}"#));
        assert!(is_verification_answer(r#"{"message":"checkpoint_required","checkpoint_url":"/challenge/"}"#));
        assert!(!is_verification_answer(r#"{"data":{"viewer":{}}}"#));
        assert_eq!(redirect_target("/accounts/scraping_warning/?next=/").map(|u| u.path().to_string()).as_deref(), Some("/accounts/scraping_warning/"));
        assert!(redirect_target("https://www.instagram.com/direct/").is_some());
        assert!(redirect_target("https://evil.example/").is_none() && redirect_target("//evil.example/").is_none());
        assert!(redirect_target("https://www.instagram.com@evil.example/").is_none());
        assert!(retry_wait(1) >= Duration::from_secs(24) && retry_wait(1) <= Duration::from_secs(36));
        assert!(retry_wait(50) <= Duration::from_secs(2_160));
    }

    #[test]
    fn a_kept_post_fills_its_message_without_an_edit_mark() {
        let dir = std::env::temp_dir().join(format!("omni-ig-share-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox.clone(), 0);
        let (room, _) = inbox.room_for(NET, "1", "k|l", true, "Someone");
        let n = json!({ "content_type": "XMA_REEL_SHARE", "content": { "xma": { "target_url": "https://www.instagram.com/reel/Cz9_aB3-xYq/" } } });
        let content = content_of(&n).unwrap();
        inbox.add_message(NET, NewMessage { room: &room, remote_id: "m1", remote_sender: "2", mine: false, ts: 1, content: content.clone(), status: "sent", live: false });
        let data = media_preview(&reel_item()).unwrap();
        inbox.db().execute("INSERT INTO ig_share (code, data, ts) VALUES (?,?,?)", rusqlite::params!["Cz9_aB3-xYq", data.to_string(), now_ms()]).unwrap();
        ig.fill_share(&room, "m1", &content[SHARE]);
        let (c, edited): (String, Option<i64>) =
            inbox.db().query_row("SELECT content, edited_ts FROM event WHERE room_id=?", [&room], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        let c: Value = serde_json::from_str(&c).unwrap();
        assert_eq!(c[SHARE]["video"], "https://scontent.cdninstagram.com/o1/v/t2/r.mp4");
        assert_eq!(edited.unwrap_or(0), 0);
        // A share that already has its full post ID and a still-valid picture is left as it is.
        let pic = format!("https://scontent.cdninstagram.com/v/t51/p.jpg?oe={}", far());
        let mut content = json!({
            "msgtype": "m.text",
            "body": "https://www.instagram.com/reel/Cz9_aB3-xYq/",
            SHARE: { "id": "3242026172426163754", "kind": "reel", "code": "Cz9_aB3-xYq", "url": "https://www.instagram.com/reel/Cz9_aB3-xYq/", "image": pic }
        });
        inbox.add_message(NET, NewMessage { room: &room, remote_id: "m2", remote_sender: "2", mine: false, ts: 2, content: content.clone(), status: "sent", live: false });
        ig.fill_share(&room, "m2", &content[SHARE]);
        let c: String = inbox.db().query_row("SELECT content FROM event WHERE ts=2", [], |r| r.get(0)).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&c).unwrap(), content);
        let _ = &mut content;
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// True the first time a chat is opened in this run.
pub(crate) fn first_open(room: &str) -> bool {
    static OPENED: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    OPENED.get_or_init(Default::default).lock().map(|mut s| s.insert(room.to_string())).unwrap_or(false)
}

/// Messages asked for when a chat is opened here (the rest of Instagram's pages are not read).
const BACKFILL: i64 = 100;

/// Instagram gives each picture a new signed link on every sync: the one already shown is kept
/// while it is the same picture and its link is valid for another day, so photos don't reload
/// (and flicker) at each sync.
fn stable_pic<'a>(old: &'a str, new: &'a str) -> &'a str {
    if old.is_empty() || new.is_empty() || old.split('?').next() != new.split('?').next() {
        return new;
    }
    if link_expiry(old) > now_ms() / 1000 + 86_400 { old } else { new }
}

/// When a signed CDN link stops working (its `oe`, Unix seconds in hex; 0 if unknown).
fn link_expiry(u: &str) -> i64 {
    u.split(['?', '&']).find_map(|p| p.strip_prefix("oe=")).and_then(|h| i64::from_str_radix(h, 16).ok()).unwrap_or(0)
}

#[cfg(test)]
mod pic_tests {
    #[test]
    fn same_picture_keeps_its_link() {
        let far = format!("{:X}", super::now_ms() / 1000 + 5 * 86_400);
        let old = format!("https://scontent.cdninstagram.com/v/t51/1_n.jpg?stp=a&oh=1&oe={far}");
        let new = "https://scontent.cdninstagram.com/v/t51/1_n.jpg?stp=b&oh=2&oe=FFFFFFFF";
        assert_eq!(super::stable_pic(&old, new), old);
        assert_eq!(super::stable_pic(&old, "https://scontent.cdninstagram.com/v/t51/2_n.jpg?oe=1"), "https://scontent.cdninstagram.com/v/t51/2_n.jpg?oe=1");
        let soon = "https://scontent.cdninstagram.com/v/t51/1_n.jpg?oe=10";
        assert_eq!(super::stable_pic(soon, new), new);
    }
}

impl crate::accounts::Account for Ig {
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

#[cfg(test)]
mod poll_tests {
    #[test]
    fn a_share_link_is_the_web_or_plain_words() {
        assert!(web_or_plain("https://www.instagram.com/p/x/") && web_or_plain("http://a.b") && web_or_plain("just words") && web_or_plain("Look: this"));
        assert!(!web_or_plain("intent://x#Intent;end") && !web_or_plain("file:///data/x") && !web_or_plain("javascript:alert(1)"));
    }

    use super::*;

    /// A group poll, whatever the exact place of its question and answers: shown as a poll.
    #[test]
    fn group_poll_is_read() {
        let n = json!({ "content_type": "POLL", "igd_snippet": "a créé un sondage",
            "content": { "__typename": "SlideMessagePollContent", "poll": { "question_text": "Ce soir ?",
                "options": [{ "text": "Oui", "vote_count": 2 }, { "text": "Non", "vote_count": "1" }] } } });
        let c = content_of(&n).unwrap();
        assert_eq!(c["org.matrix.msc3381.poll.start"]["question"]["org.matrix.msc1767.text"], "Ce soir ?");
        assert_eq!(c["org.matrix.msc3381.poll.start"]["answers"][1]["org.matrix.msc1767.text"], "Non");
        assert_eq!(c["com.omnichat.ig_poll"]["counts"]["0"], 2);
        assert_eq!(c["com.omnichat.ig_poll"]["counts"]["1"], 1);
        // With the IDs a vote needs and the viewer's own choice; a vote is told apart from a copy.
        let n2 = json!({ "content_type": "POLL", "content": { "poll": { "poll_id": "p9", "question_text": "Ce soir ?",
            "options": [{ "option_id": "o1", "text": "Oui", "vote_count": 2 }, { "option_id": 22, "text": "Non", "vote_count": 2, "viewer_has_voted": true }] } } });
        let c2 = content_of(&n2).unwrap();
        assert_eq!(c2["com.omnichat.ig_poll"]["poll_id"], "p9");
        assert_eq!(c2["com.omnichat.ig_poll"]["option_ids"], json!(["o1", "22"]));
        assert_eq!(c2["com.omnichat.ig_poll"]["mine"], json!(["1"]));
        assert!(poll_votes_changed(&c, &c2) && !poll_votes_changed(&c2, &c2.clone()));
        let v = crate::polls::view(&c2, &[], "@me").unwrap();
        assert_eq!((v["total"].as_i64(), v["mine"].clone()), (Some(4), json!(["1"])));
        // instagram.com's thread reads give a group poll only as words: shown, not dropped.
        let xmat = json!({ "content_type": "GROUP_POLL_XMAT", "igd_snippet": "Ana a créé un sondage",
            "content": { "__isSlideMessageContent": "SlideMessageXMATContent", "text_fragments": [{ "link_fragment": null, "plaintext": "Ce soir ?" }] } });
        let w = content_of(&xmat).unwrap();
        assert_eq!((w["msgtype"].as_str(), w["body"].as_str()), (Some("m.text"), Some("📊 Ce soir ?")));
        assert_eq!(w["com.omnichat.ig_poll_words"], true);
        // A shared post that only says "poll" in its words stays a share.
        let share = json!({ "content_type": "XMA_SHARE", "content": { "xma": { "target_url": "https://www.instagram.com/p/abc/", "title_text": "a poll" } } });
        assert!(content_of(&share).unwrap().get("org.matrix.msc3381.poll.start").is_none());
    }
}
