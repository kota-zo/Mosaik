//! Instagram direct messages, through the web app's own GraphQL calls.
//!
//! Our own client, written from what instagram.com does in a browser (lab/ig-map: the calls,
//! their doc IDs and variables, captured on the lab account). The session is the user's
//! instagram.com cookies, from the app's login web view.
//!
//! First version: the inbox is read every few seconds (the realtime channel comes next).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::{AccountState, ChatKind, Content, CoreError, Event, Message, Network, Shared, Status};

const ACCOUNT: &str = "main";
const APP_ID: &str = crate::client_id::IG_WEB_APP_ID;
const DESKTOP_UA: &str = crate::client_id::CHROME_LINUX_UA;
const ASBD_ID: &str = crate::client_id::IG_ASBD_ID;
const POLL: Duration = Duration::from_secs(5);

// Doc IDs of the web client (lab/ig-map/FEATURES.md). They change when Instagram ships a new
// build; a failing call names the friendly name, to re-capture.
const DOC_INBOX: (&str, &str) = ("PolarisDirectInboxQuery", "28881837051457834");
const DOC_THREAD: (&str, &str) = ("IGDThreadDetailQuery", "29771386949125951");
const DOC_SEND: (&str, &str) = ("IGDirectTextSendMutation", "28737274835943013");
const DOC_REACT: (&str, &str) = ("IGDirectReactionSendMutation", "28788023287533800");
const DOC_READ: (&str, &str) = ("useIGDMarkThreadAsReadMutation", "27399783383056109");
const DOC_UNSEND: (&str, &str) = ("IGDMessageUnsendDialogOffMsysMutation", "26948700068153789");

#[derive(Clone)]
pub struct Instagram {
    shared: Arc<Shared>,
    inner: Arc<Mutex<Inner>>,
    http: wreq::Client,
}

#[derive(Default)]
struct Session {
    cookies: BTreeMap<String, String>,
    user_agent: String,
    fb_dtsg: String,
    lsd: String,
    /// The viewer's messaging ID (interop_messaging_user_fbid): tells our messages apart.
    me: String,
    device: String,
    /// The viewer's Instagram user ID (ds_user_id), the "av" field.
    user_id: String,
    revision: String,
    haste_session: String,
    hsi: String,
    spin_t: String,
    req: u32,
}

struct Inner {
    state: AccountState,
    session: Option<Session>,
    running: bool,
}

impl Instagram {
    pub fn new(shared: Arc<Shared>) -> Self {
        let state = if shared.store.setting("instagram.cookies").is_some_and(|c| !c.is_empty()) { AccountState::Disconnected { reason: String::new() } } else { AccountState::LoggedOut };
        let browser = crate::client_id::Browser::current(crate::client_id::Platform::Linux);
        let http = crate::chrome_net::client(browser).timeout(Duration::from_secs(30)).build().expect("http client");
        Self { shared, inner: Arc::new(Mutex::new(Inner { state, session: None, running: false })), http }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state(&self) -> AccountState {
        self.lock().state.clone()
    }

    fn set_state(&self, state: AccountState) {
        {
            let mut i = self.lock();
            if i.state == state {
                return;
            }
            i.state = state.clone();
        }
        self.shared.emit(Event::AccountChanged { network: Network::Instagram, state });
    }

    /// Connects with the cookies of an instagram.com login ("name=value; name2=value2"), or
    /// the saved ones when empty.
    pub async fn connect(&self, cookies: String, user_agent: String) -> Result<(), CoreError> {
        let cookies = if cookies.trim().is_empty() { self.shared.store.setting("instagram.cookies").unwrap_or_default() } else { cookies };
        let jar = parse_cookies(&cookies);
        if !jar.contains_key("sessionid") {
            self.set_state(AccountState::LoggedOut);
            return Err(CoreError::Failed("not logged in to Instagram".into()));
        }
        self.set_state(AccountState::Connecting);
        let device = self.shared.store.setting("instagram.device").filter(|d| !d.is_empty()).unwrap_or_else(|| {
            let d = uuid4();
            self.shared.store.set_setting("instagram.device", &d);
            d
        });
        let mut s = Session { cookies: jar, user_agent: if user_agent.is_empty() { DESKTOP_UA.into() } else { user_agent }, device, ..Default::default() };
        // The page carries the request tokens.
        let html = self.get_page(&mut s, "https://www.instagram.com/direct/inbox/").await?;
        s.fb_dtsg = between(&html, "\"DTSGInitialData\",[],{\"token\":\"", "\"").unwrap_or_default();
        s.lsd = between(&html, "\"LSD\",[],{\"token\":\"", "\"").unwrap_or_default();
        s.revision = between(&html, "\"client_revision\":", ",").unwrap_or_default();
        s.haste_session = between(&html, "\"haste_session\":\"", "\"").unwrap_or_default();
        s.hsi = between(&html, "\"hsi\":\"", "\"").unwrap_or_default();
        s.spin_t = between(&html, "\"__spin_t\":", ",").unwrap_or_default();
        s.user_id = s.cookies.get("ds_user_id").cloned().unwrap_or_default();
        if s.fb_dtsg.is_empty() {
            self.set_state(AccountState::LoggedOut);
            return Err(CoreError::Failed("Instagram asked to log in again".into()));
        }
        self.shared.store.set_setting("instagram.cookies", &join_cookies(&s.cookies));
        self.lock().session = Some(s);
        // The first inbox read tells who we are, then the loop keeps reading it.
        self.poll_once().await?;
        self.set_state(AccountState::Connected);
        let start = {
            let mut i = self.lock();
            let start = !i.running;
            i.running = true;
            start
        };
        if start {
            let me = self.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(POLL).await;
                    if me.lock().session.is_none() {
                        break;
                    }
                    if let Err(e) = me.poll_once().await {
                        log::warn!("instagram poll: {e}");
                    }
                }
                me.lock().running = false;
            });
        }
        Ok(())
    }

    pub fn logout(&self) {
        self.lock().session = None;
        self.shared.store.set_setting("instagram.cookies", "");
        self.set_state(AccountState::LoggedOut);
    }

    async fn get_page(&self, s: &mut Session, url: &str) -> Result<String, CoreError> {
        let resp = crate::chrome_net::navigate(self.http.get(url), "none")
            .header("cookie", join_cookies(&s.cookies))
            .header("user-agent", &s.user_agent)
            .send()
            .await
            .map_err(|e| CoreError::Failed(e.to_string()))?;
        update_cookies(&mut s.cookies, &resp);
        resp.text().await.map_err(|e| CoreError::Failed(e.to_string()))
    }

    /// One GraphQL call of the web client.
    async fn graphql(&self, doc: (&str, &str), variables: Value) -> Result<Value, CoreError> {
        let (cookie, ua, lsd, csrf, form) = {
            let mut i = self.lock();
            let s = i.session.as_mut().ok_or(CoreError::NotConnected)?;
            s.req += 1;
            let form: Vec<(&str, String)> = vec![
                ("av", s.user_id.clone()),
                ("__d", "www".into()),
                ("__user", "0".into()),
                ("__a", "1".into()),
                ("__req", radix36(s.req)),
                ("__hs", s.haste_session.clone()),
                ("dpr", "1".into()),
                ("__ccg", "EXCELLENT".into()),
                ("__rev", s.revision.clone()),
                ("__hsi", s.hsi.clone()),
                ("__comet_req", "7".into()),
                ("fb_dtsg", s.fb_dtsg.clone()),
                ("jazoest", jazoest(&s.fb_dtsg)),
                ("lsd", s.lsd.clone()),
                ("__spin_r", s.revision.clone()),
                ("__spin_b", "trunk".into()),
                ("__spin_t", s.spin_t.clone()),
                ("fb_api_caller_class", "RelayModern".into()),
                ("fb_api_req_friendly_name", doc.0.into()),
                ("server_timestamps", "true".into()),
                ("variables", variables.to_string()),
                ("doc_id", doc.1.into()),
            ];
            (join_cookies(&s.cookies), s.user_agent.clone(), s.lsd.clone(), s.cookies.get("csrftoken").cloned().unwrap_or_default(), form)
        };
        let resp = self
            .http
            .post("https://www.instagram.com/api/graphql")
            .header("cookie", cookie)
            .header("user-agent", ua)
            .header("x-csrftoken", csrf)
            .header("x-fb-lsd", lsd)
            .header("x-ig-app-id", APP_ID)
            .header("x-fb-friendly-name", doc.0)
            .header("x-asbd-id", ASBD_ID)
            .header("sec-fetch-site", "same-origin")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-dest", "empty")
            .header("origin", "https://www.instagram.com")
            .header("referer", "https://www.instagram.com/direct/inbox/")
            .form(&form)
            .send()
            .await
            .map_err(|e| CoreError::Failed(e.to_string()))?;
        if let Some(s) = self.lock().session.as_mut() {
            update_cookies(&mut s.cookies, &resp);
        }
        let status = resp.status();
        let body = resp.text().await.map_err(|e| CoreError::Failed(e.to_string()))?;
        let body = body.trim_start_matches("for (;;);");
        let v: Value = serde_json::from_str(body).map_err(|_| CoreError::Failed(format!("{}: HTTP {status}, not JSON", doc.0)))?;
        if v.get("data").is_none_or(Value::is_null) {
            let msg = v.pointer("/errors/0/message").and_then(Value::as_str).or_else(|| v.get("message").and_then(Value::as_str)).unwrap_or("no data");
            log::warn!("instagram {}: HTTP {status}: {}", doc.0, body.chars().take(300).collect::<String>());
            if status.as_u16() == 401 || msg.contains("login") {
                self.set_state(AccountState::LoggedOut);
            }
            return Err(CoreError::Failed(format!("{}: {msg} (HTTP {status}: {})", doc.0, body.chars().take(200).collect::<String>())));
        }
        Ok(v)
    }

    /// Reads the inbox; fetches the threads whose last message is new to us.
    async fn poll_once(&self) -> Result<(), CoreError> {
        let device = self.lock().session.as_ref().map(|s| s.device.clone()).unwrap_or_default();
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
        let edges = v.pointer("/data/get_slide_mailbox_for_iris_subscription/threads_by_folder/edges").and_then(Value::as_array).cloned().unwrap_or_default();
        for e in edges {
            let Some(t) = e.pointer("/node/as_ig_direct_thread") else { continue };
            if let Some(me) = t.pointer("/viewer/interop_messaging_user_fbid").and_then(Value::as_str)
                && let Some(s) = self.lock().session.as_mut() {
                    s.me = me.to_string();
                }
            let Some(chat) = self.upsert_thread(t) else { continue };
            let last = t.pointer("/slide_messages/edges/0/node/id").and_then(Value::as_str).unwrap_or("");
            if !last.is_empty() && !self.shared.store.has_message(&chat, last)
                && let Some(key) = t.get("thread_key").and_then(Value::as_str) {
                    let _ = self.fetch_thread(&chat, key).await;
                }
        }
        Ok(())
    }

    fn upsert_thread(&self, t: &Value) -> Option<String> {
        let key = t.get("thread_key")?.as_str()?;
        let long = t.get("thread_id").and_then(Value::as_str).unwrap_or("");
        let group = t.get("is_group").and_then(Value::as_bool).unwrap_or(false);
        let title = t.get("thread_title").and_then(Value::as_str).unwrap_or("");
        let name = if !title.is_empty() {
            title.to_string()
        } else {
            t.pointer("/users/0/username").and_then(Value::as_str).unwrap_or("").to_string()
        };
        // Both IDs: sending and reacting use the thread key, reading and unsending the long ID.
        Some(self.shared.store.upsert_chat(Network::Instagram, ACCOUNT, &format!("{key}|{long}"), if group { ChatKind::Group } else { ChatKind::Direct }, &name))
    }

    async fn fetch_thread(&self, chat: &str, key: &str) -> Result<(), CoreError> {
        let v = self
            .graphql(
                DOC_THREAD,
                json!({
                    "min_uq_seq_id": null,
                    "thread_fbid": key,
                    "__relay_internal__pv__IGDEnableOffMsysChatThemesQErelayprovider": false,
                    "__relay_internal__pv__IGDInitialMessagePageCountrelayprovider": 20,
                    "__relay_internal__pv__IGDSafetyNoticesWebEnabledrelayprovider": false,
                }),
            )
            .await?;
        let me = self.lock().session.as_ref().map(|s| s.me.clone()).unwrap_or_default();
        let t = v.pointer("/data/get_slide_thread_nullable/as_ig_direct_thread").cloned().unwrap_or(Value::Null);
        let mut edges = t.pointer("/slide_messages/edges").and_then(Value::as_array).cloned().unwrap_or_default();
        edges.reverse(); // oldest first
        let mut added = false;
        for e in edges {
            let Some(n) = e.get("node") else { continue };
            let Some(m) = message_of(chat, n, &me) else { continue };
            if self.shared.store.add_message(&m) {
                added = true;
                if !m.mine {
                    self.shared.emit(Event::MessageAdded { message: m });
                }
            }
        }
        if added {
            self.shared.emit(Event::ChatChanged { chat: chat.to_string() });
        }
        Ok(())
    }

    pub async fn send_text(&self, chat: &str, remote: &str, text: &str, reply_to: Option<String>) -> Result<Message, CoreError> {
        let key = remote.split('|').next().unwrap_or(remote);
        let v = self
            .graphql(
                DOC_SEND,
                json!({
                    "ig_thread_igid": key,
                    "offline_threading_id": offline_id(),
                    "recipient_igids": null,
                    "replied_to_client_context": null,
                    "replied_to_item_id": null,
                    "reply_to_message_id": reply_to,
                    "sampled": null,
                    "text": {"sensitive_string_value": text},
                    "mentions": [],
                    "mentioned_user_ids": [],
                    "commands": null,
                    "forwarded_from_thread_id": null,
                    "is_forwarded_from_own_message": null,
                    "send_attribution": "igd_web_chat_tab:in_thread",
                }),
            )
            .await?;
        let r = v.pointer("/data/xig_direct_text_send_with_slide_messaging_response").cloned().unwrap_or(Value::Null);
        let id = r.get("message_id").and_then(Value::as_str).ok_or_else(|| CoreError::Failed("Instagram did not take the message".into()))?;
        let ts = r.get("timestamp_ms").and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or_else(now_ms);
        let msg = Message {
            chat: chat.into(), id: id.into(), sender: String::new(), sender_name: String::new(), mine: true, ts,
            content: Content::Text { text: text.into() }, reply_to: None, status: Status::Sent, edited: false, deleted: false,
        };
        self.shared.store.add_message(&msg);
        self.shared.emit(Event::ChatChanged { chat: chat.into() });
        Ok(msg)
    }

    pub async fn react(&self, remote: &str, message_id: &str, emoji: &str, on: bool) -> Result<(), CoreError> {
        let key = remote.split('|').next().unwrap_or(remote);
        self.graphql(
            DOC_REACT,
            json!({"input": {"emoji": emoji, "item_id": "", "message_id": message_id, "reaction_status": if on { "created" } else { "deleted" }, "thread_id": key}}),
        )
        .await
        .map(|_| ())
    }

    pub async fn unsend(&self, remote: &str, message_id: &str) -> Result<(), CoreError> {
        let long = remote.split('|').nth(1).unwrap_or("");
        self.graphql(DOC_UNSEND, json!({"message_id": message_id, "send_data": {"thread_id": long}})).await.map(|_| ())
    }

    pub async fn mark_read(&self, remote: &str, last_id: Option<String>) {
        let (Some(long), Some(id)) = (remote.split('|').nth(1), last_id) else { return };
        let _ = self.graphql(DOC_READ, json!({"metadata": {"ig_thread_igid": long}, "data": {"item_id": "", "message_id": id}})).await;
    }
}

/// A web SlideMessage as a message of ours (None for what isn't shown).
fn message_of(chat: &str, n: &Value, me: &str) -> Option<Message> {
    let id = n.get("id").or_else(|| n.get("message_id"))?.as_str()?;
    let sender = n.get("sender_fbid").and_then(Value::as_str).unwrap_or("");
    let ts = n.get("timestamp_ms").and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or(0);
    let text = n.get("text_body").and_then(Value::as_str).unwrap_or("");
    let content = match n.get("content_type").and_then(Value::as_str).unwrap_or("") {
        "TEXT" if !text.is_empty() => Content::Text { text: text.into() },
        "IMAGES" => Content::Media { kind: "image".into(), caption: String::new(), mime: String::new() },
        "VIDEOS" => Content::Media { kind: "video".into(), caption: String::new(), mime: String::new() },
        "AUDIOS" => Content::Media { kind: "audio".into(), caption: String::new(), mime: String::new() },
        _ => {
            let snippet = n.get("igd_snippet").and_then(Value::as_str).unwrap_or(text);
            if snippet.is_empty() {
                return None;
            }
            Content::Unsupported { label: snippet.into() }
        }
    };
    Some(Message {
        chat: chat.into(),
        id: id.into(),
        sender: sender.into(),
        sender_name: n.pointer("/sender/name").and_then(Value::as_str).unwrap_or("").into(),
        mine: !me.is_empty() && sender == me,
        ts,
        content,
        reply_to: n.get("replied_to_message_id").and_then(Value::as_str).map(String::from),
        status: Status::Sent,
        edited: n.get("slide_edit_history").and_then(Value::as_array).is_some_and(|h| !h.is_empty()),
        deleted: false,
    })
}

pub(crate) fn parse_cookies(s: &str) -> BTreeMap<String, String> {
    s.split(';')
        .filter_map(|p| {
            let (k, v) = p.trim().split_once('=')?;
            (!k.is_empty()).then(|| (k.trim().to_string(), v.trim().to_string()))
        })
        .collect()
}

pub(crate) fn join_cookies(c: &BTreeMap<String, String>) -> String {
    c.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
}

pub(crate) fn update_cookies(jar: &mut BTreeMap<String, String>, resp: &wreq::Response) {
    for h in resp.headers().get_all("set-cookie") {
        let Ok(h) = h.to_str() else { continue };
        let first = h.split(';').next().unwrap_or("");
        if let Some((k, v)) = first.split_once('=') {
            if v.is_empty() || v == "\"\"" || h.contains("Max-Age=0") {
                jar.remove(k.trim());
            } else {
                jar.insert(k.trim().to_string(), v.to_string());
            }
        }
    }
}

pub(crate) fn between(s: &str, start: &str, end: &str) -> Option<String> {
    let i = s.find(start)? + start.len();
    let j = s[i..].find(end)?;
    Some(s[i..i + j].to_string())
}

/// The request counter as the web client writes it (base 36).
pub(crate) fn radix36(mut n: u32) -> String {
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        out.push(digits[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

/// The web client's checksum of fb_dtsg.
pub(crate) fn jazoest(dtsg: &str) -> String {
    format!("2{}", dtsg.bytes().map(u32::from).sum::<u32>())
}

pub(crate) fn offline_id() -> String {
    // As the web client makes it: milliseconds shifted left 22 bits, plus random low bits.
    let ms = now_ms() as u64;
    ((ms << 22) | (rand_u64() & 0x3f_ffff)).to_string()
}

pub(crate) fn uuid4() -> String {
    let a = rand_u64();
    let b = rand_u64();
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        (a >> 32) as u32,
        (a >> 16) as u16,
        a as u16 & 0x0fff,
        ((b >> 48) as u16 & 0x3fff) | 0x8000,
        b & 0xffff_ffff_ffff
    )
}

fn rand_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.finish()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_message() {
        let n = json!({"id": "mid.$x", "sender_fbid": "17", "timestamp_ms": "1792771833404", "content_type": "TEXT", "text_body": "bonjour", "sender": {"name": "K"}});
        let m = message_of("c", &n, "18").unwrap();
        assert_eq!(m.content, Content::Text { text: "bonjour".into() });
        assert!(!m.mine);
        assert_eq!(m.ts, 1792771833404);
        assert!(message_of("c", &n, "17").unwrap().mine);
    }

    #[test]
    fn cookies_and_tokens() {
        let jar = parse_cookies("sessionid=abc; csrftoken=x=y; ds_user_id=5");
        assert_eq!(jar["sessionid"], "abc");
        assert_eq!(jar["csrftoken"], "x=y");
        assert_eq!(between(r#"..."LSD",[],{"token":"tok"}..."#, "\"LSD\",[],{\"token\":\"", "\"").as_deref(), Some("tok"));
        assert_eq!(jazoest("ab"), "2195");
    }
}
