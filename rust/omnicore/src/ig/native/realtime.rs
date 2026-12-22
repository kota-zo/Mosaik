//! The app's realtime, for an account logged in as the Android app: one MQTToT connection
//! (native/mqtt.rs) to `edge-mqtt.facebook.com`, as the app keeps it open. After its CONNECT the
//! client publishes:
//!
//! - on 134 (`/ig_sub_iris`) `{seq_id, snapshot_at_ms, snapshot_app_version}` of the last inbox
//!   read: the broker answers on 135 (`succeeded`, or an error such as a sequence too old, then
//!   the inbox is read again and the subscription sent anew), then sends what changes after that
//!   snapshot on 146 (`/ig_message_sync`): `[{event: "patch", seq_id, data: [{op, path, value}]}]`;
//! - on 149 (`/ig_realtime_sub`) `{"sub": [...]}`: the typing indicator of the account's threads
//!   and app presence, whose events come back on 149 as a Thrift `{1: topic, 2: JSON}`.
//!
//! The user's typing goes out on 132 (`/ig_send_message`): `{"action": "indicate_activity", …}`.
//!
//! The patches' paths, under `/direct_v2/threads/<thread_id>/`:
//! - `items/<item_id>`: add (a new message, the app's item JSON), replace (changed), remove (unsent);
//! - `items/<item_id>/reactions/{likes|emojis}/<user_id>`: a reaction added or taken back;
//! - `participants/<user_id>/has_seen`: someone's "seen" (`{item_id, timestamp}`);
//! - `activity_indicator_id/<id>`: typing (`{sender_id, activity_status, ttl}`);
//! - the thread itself (or `/direct_v2/inbox/threads/<id>`): read again over the API.
//!
//! Everything goes to the Inbox through the same calls as the inbox reads (native_sync.rs) and
//! the web's realtime (rt.rs), so the chats look the same whichever brought a change. While the
//! subscription holds, the inbox is read only now and then (`Inner::live`).
//!
//! Payload shapes and topic numbers adapted from aiograpi's `realtime/client.py` (MIT).

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

use super::direct::{NInbox, parse_item};
use super::mqtt::{self, ConnectInfo, Packet, topic};
use super::{APP_ID, APP_VERSION, CAPABILITIES, Native, Session};
use crate::ig::{Ig, NET, R, err};
use crate::inbox::{Inbox, now_ms};

/// What goes out on the connection while it is up: (topic, uncompressed payload).
pub(crate) type RtTx = tokio::sync::mpsc::UnboundedSender<(&'static str, Vec<u8>)>;

/// Seconds the broker may wait for a ping before dropping the connection.
const KEEP_ALIVE: u16 = 60;
const PING_EVERY: Duration = Duration::from_secs(25);
/// Nothing received (not even a ping's answer) for this long: the connection is dead.
const SILENCE: Duration = Duration::from_secs(90);
/// The topics the connection takes from the broker (pubsub, IRIS answers, realtime
/// subscriptions, region hint, send answers, message sync).
const SUBSCRIBE_TOPICS: [i32; 6] = [88, 135, 149, 150, 133, 146];
/// `clientCapabilities` of the CONNECT, as the app reports them.
const CLIENT_CAPABILITIES: i64 = 183;
/// The realtime GraphQL subscriptions: typing in the account's threads, and app presence.
const TYPING_SUB: &str = "17867973967082385";
const PRESENCE_SUB: &str = "17846944882223835";
/// The "everclear" subscriptions the app names in its CONNECT (key order as the app writes them).
const EVERCLEAR: &str = r#"{"inapp_notification_subscribe_comment":"17899377895239777","inapp_notification_subscribe_comment_mention_and_reply":"17899377895239777","video_call_participant_state_delivery":"17977239895057311","presence_subscribe":"17846944882223835"}"#;
/// The most people whose "active now" is asked (the 1:1 chats', latest first).
const PRESENCE_PEOPLE: usize = 100;
/// Items read when a thread is read again for a change the realtime names.
const THREAD_PAGE: u32 = 20;

/// The CONNECT payload for this device and session. `foreground` false (ghost mode) keeps the
/// account from being shown active by this connection.
pub(crate) fn connect_info(n: &Native, s: &Session, foreground: bool, session_id: i64) -> ConnectInfo {
    // A login copied from a paired device connects under a name of its own: the broker keeps one
    // connection per name, and each device would close the other's.
    let phone = &n.rt_phone();
    let ua = n.hardware.user_agent(&n.locale);
    ConnectInfo {
        client_identifier: phone.chars().take(20).collect(),
        user_id: s.user_id.parse().unwrap_or(0),
        user_agent: ua.clone(),
        client_capabilities: CLIENT_CAPABILITIES,
        endpoint_capabilities: 0,
        publish_format: 1,
        no_automatic_foreground: !foreground,
        make_user_available_in_foreground: foreground,
        device_id: phone.clone(),
        is_initially_foreground: foreground,
        network_type: 1,
        network_subtype: 0,
        client_mqtt_session_id: session_id & 0xFFFF_FFFF,
        subscribe_topics: SUBSCRIBE_TOPICS.to_vec(),
        client_type: "cookie_auth".into(),
        app_id: APP_ID.parse().unwrap_or(0),
        device_secret: String::new(),
        client_stack: 3,
        password: format!("sessionid={}", s.sessionid),
        app_specific_info: [
            ("app_version", APP_VERSION.to_string()),
            ("X-IG-Capabilities", CAPABILITIES.to_string()),
            ("everclear_subscriptions", EVERCLEAR.to_string()),
            ("User-Agent", ua),
            ("Accept-Language", n.locale.replace('_', "-")),
            ("platform", "android".into()),
            ("ig_mqtt_route", "django".into()),
            ("pubsub_msg_type_blacklist", "direct, typing_type".into()),
            ("auth_cache_enabled", "0".into()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect(),
    }
}

/// The foreground state the app publishes on "/t_fs" as it comes to the front or leaves it:
/// a zero byte, then a compact-Thrift `{1: inForegroundApp, 2: inForegroundDevice,
/// 3: keepAliveTimeout}` (the app's `ForegroundState`, fields from its Thrift descriptors).
/// In the foreground the account shows as active now; in the background it doesn't.
pub(crate) fn foreground_payload(foreground: bool) -> Vec<u8> {
    use crate::msgr::thrift::{Struct, Value as T};
    let s = Struct::new().set(1, T::Bool(foreground)).set(2, T::Bool(foreground)).set(3, T::I32(KEEP_ALIVE as i32));
    let mut out = vec![0u8];
    out.extend(s.encode());
    out
}

/// The IRIS subscription from an inbox snapshot.
pub(crate) fn iris_payload(seq_id: i64, snapshot_at_ms: i64) -> String {
    format!("{{\"seq_id\":{seq_id},\"snapshot_at_ms\":{snapshot_at_ms},\"snapshot_app_version\":\"{APP_VERSION}\"}}")
}

/// The realtime subscriptions: typing for the account (by its pk), and app presence.
pub(crate) fn subs_payload(user_id: &str, client_sub_id: &str) -> String {
    let typing = format!("1/graphqlsubscriptions/{TYPING_SUB}/{}", json!({ "input_data": { "user_id": user_id } }));
    let presence = format!("1/graphqlsubscriptions/{PRESENCE_SUB}/{}", json!({ "input_data": { "client_subscription_id": client_sub_id } }));
    json!({ "sub": [typing, presence] }).to_string()
}

/// The user typing (or stopped) in a thread, as the app sends it (key order as it writes them).
pub(crate) fn typing_payload(thread_id: &str, on: bool, client_context: &str) -> String {
    format!(
        "{{\"action\":\"indicate_activity\",\"thread_id\":{},\"activity_status\":\"{}\",\"client_context\":{}}}",
        Value::String(thread_id.into()),
        u8::from(on),
        Value::String(client_context.into())
    )
}

/// One change the realtime brings.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Ev {
    /// A message added or changed (the app's item JSON).
    Item { thread: String, item: Value },
    /// A message unsent.
    Unsent { thread: String, item_id: String },
    /// Someone's reaction to a message; `emoji` empty: taken back.
    Reaction { thread: String, item_id: String, sender: String, emoji: String, ts_ms: i64 },
    /// Someone saw the thread up to a message.
    Seen { thread: String, user: String, item_id: String, ts_ms: i64 },
    Typing { thread: String, sender: String, on: bool, ttl_ms: i64 },
    /// The thread itself changed (or is new here): read it again.
    Thread(String),
    Presence { user: String, online: bool, last_ms: i64 },
}

/// The IRIS subscription's answer.
#[derive(Debug, PartialEq)]
pub(crate) enum Iris {
    Subscribed,
    /// Refused (a sequence too old, an unknown snapshot): its error, without IDs.
    Refused(String),
}

pub(crate) fn iris_answer(v: &Value) -> Iris {
    if v.get("succeeded").and_then(Value::as_bool).unwrap_or(false) {
        return Iris::Subscribed;
    }
    let s = |k: &str| v.get(k).map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).unwrap_or_default();
    Iris::Refused(format!("error {} {}", s("error_type"), s("error_message")).trim().to_string())
}

/// A string or number field as a string.
fn id_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn num(v: Option<&Value>) -> i64 {
    v.and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)).or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))).unwrap_or(0)
}

/// A timestamp in micro-, milli- or seconds, as milliseconds.
fn to_ms(t: i64) -> i64 {
    match t {
        t if t > 100_000_000_000_000 => t / 1000,
        t if t > 100_000_000_000 => t,
        t if t > 0 => t * 1000,
        _ => 0,
    }
}

/// The patches in a payload: every object with a `path` and an `op` or a `value`.
fn collect_ops<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(m) => {
            if m.get("path").is_some_and(Value::is_string) && (m.contains_key("op") || m.contains_key("value")) {
                out.push(v);
                return;
            }
            m.values().for_each(|x| collect_ops(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| collect_ops(x, out)),
        _ => {}
    }
}

/// A patch as a change; None for what isn't used.
fn op_event(op: &Value) -> Option<Ev> {
    let path = op.get("path")?.as_str()?;
    let kind = op.get("op").and_then(Value::as_str).unwrap_or("add");
    // Values come as JSON text, as JSON, or (an unsend) as a bare id.
    let value = match op.get("value") {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).ok().filter(|v| v.is_object()).unwrap_or_else(|| Value::String(s.clone())),
        Some(v) => v.clone(),
        None => Value::Null,
    };
    let rest = path.strip_prefix("/direct_v2/threads/").or_else(|| path.strip_prefix("/direct_v2/inbox/threads/"))?;
    let parts: Vec<&str> = rest.split('/').collect();
    let thread = parts[0].to_string();
    if thread.is_empty() {
        return None;
    }
    let remove = kind == "remove";
    let ts = to_ms(num(value.get("timestamp")));
    match parts[1..] {
        // A thread left or deleted elsewhere: nothing to read.
        [] if remove => None,
        [] => Some(Ev::Thread(thread)),
        ["items", id] if remove => Some(Ev::Unsent { thread, item_id: if id.is_empty() { id_of(Some(&value)) } else { id.to_string() } }),
        ["items", id] => {
            let mut item = value;
            let obj = item.as_object_mut()?;
            obj.entry("item_id").or_insert_with(|| json!(id));
            Some(Ev::Item { thread, item })
        }
        ["items", id, "reactions", list @ ("likes" | "emojis"), sender] => {
            let emoji = if remove {
                String::new()
            } else {
                match value.get("emoji").and_then(Value::as_str).filter(|e| !e.is_empty()) {
                    Some(e) => super::direct::emoji_shown(e),
                    None if list == "likes" => "❤️".to_string(),
                    None => return None,
                }
            };
            Some(Ev::Reaction { thread, item_id: id.to_string(), sender: sender.to_string(), emoji, ts_ms: ts })
        }
        ["participants", user, "has_seen"] if !remove => {
            Some(Ev::Seen { thread, user: user.to_string(), item_id: id_of(value.get("item_id")), ts_ms: ts })
        }
        ["activity_indicator_id", ..] => {
            let status = num(value.get("activity_status"));
            let ttl = value.get("ttl").map(|t| num(Some(t))).filter(|t| *t > 0).unwrap_or(12_000).clamp(3_000, 30_000);
            Some(Ev::Typing { thread, sender: id_of(value.get("sender_id")), on: !remove && status > 0, ttl_ms: ttl })
        }
        _ => None,
    }
}

fn ops_events(v: &Value) -> Vec<Ev> {
    let mut ops = Vec::new();
    collect_ops(v, &mut ops);
    ops.into_iter().filter_map(op_event).collect()
}

/// The changes of a message sync batch (topic 146), and its highest sequence id.
pub(crate) fn sync_events(v: &Value) -> (Vec<Ev>, i64) {
    let seq = match v {
        Value::Array(a) => a.iter().map(|b| num(b.get("seq_id"))).max().unwrap_or(0),
        o => num(o.get("seq_id")),
    };
    (ops_events(v), seq)
}

/// "Active now" changes: `presence_event` objects anywhere in the payload.
fn presence_events(v: &Value, out: &mut Vec<Ev>) {
    match v {
        Value::Object(m) => {
            if let Some(p) = m.get("presence_event").filter(|p| p.is_object()) {
                let user = id_of(p.get("user_id"));
                if !user.is_empty() && user != "0" {
                    let online = p.get("is_active").and_then(Value::as_bool).unwrap_or(false);
                    out.push(Ev::Presence { user, online, last_ms: to_ms(num(p.get("last_activity_at_ms"))) });
                }
            }
            m.values().for_each(|x| presence_events(x, out));
        }
        Value::Array(a) => a.iter().for_each(|x| presence_events(x, out)),
        _ => {}
    }
}

/// The "active now" a presence fetch answers (`user_presence: {pk: {is_active,
/// last_activity_at_ms}}`).
pub(crate) fn presence_answer(v: &Value) -> Vec<Ev> {
    let Some(m) = v.get("user_presence").and_then(Value::as_object) else { return Vec::new() };
    m.iter()
        .filter(|(pk, p)| !pk.is_empty() && pk.bytes().all(|b| b.is_ascii_digit()) && p.is_object())
        .map(|(pk, p)| Ev::Presence { user: pk.clone(), online: p.get("is_active").and_then(Value::as_bool).unwrap_or(false), last_ms: to_ms(num(p.get("last_activity_at_ms"))) })
        .collect()
}

/// The changes of a realtime subscription event (topic 149): a Thrift `{1: topic, 2: JSON}`,
/// or JSON (whose `message` may itself be JSON text).
pub(crate) fn realtime_sub_events(payload: &[u8]) -> Vec<Ev> {
    let body = mqtt::inflate(payload).unwrap_or_default();
    let json = match serde_json::from_slice::<Value>(&body) {
        Ok(v) => Some(v),
        Err(_) => mqtt::read_struct(&body)
            .and_then(|f| mqtt::field(&f, 2).and_then(|p| p.str().and_then(|s| serde_json::from_str::<Value>(s).ok())))
            .or_else(|| crate::ig::rt::json_in(&body)),
    };
    let Some(mut v) = json else { return Vec::new() };
    if let Some(inner) = v.get("message").and_then(Value::as_str).and_then(|m| serde_json::from_str::<Value>(m).ok()) {
        v = inner;
    }
    let mut out = ops_events(&v);
    presence_events(&v, &mut out);
    out
}

/// A /pubsub publish's outline for the log, no values: the topic its Thrift wrapper names
/// (when it reads as one: a path or a number) and its JSON's keys and kinds.
fn pubsub_outline(payload: &[u8]) -> String {
    let body = mqtt::inflate(payload).unwrap_or_default();
    let fields = mqtt::read_struct(&body).or_else(|| body.get(1..).and_then(mqtt::read_struct));
    let named = fields
        .as_ref()
        .and_then(|f| mqtt::field(f, 1).and_then(|t| t.str()))
        .filter(|t| t.len() <= 60 && (t.starts_with('/') || t.bytes().all(|c| c.is_ascii_digit())))
        .unwrap_or("")
        .to_string();
    let json = serde_json::from_slice::<Value>(&body)
        .ok()
        .or_else(|| fields.as_ref().and_then(|f| mqtt::field(f, 2).and_then(|p| p.str().and_then(|s| serde_json::from_str::<Value>(s).ok()))))
        .or_else(|| crate::ig::rt::json_in(&body));
    format!("topic {named:?}, {}", json.map(|v| shape(&v, 0)).unwrap_or_else(|| format!("not JSON ({} bytes inflated)", body.len())))
}

/// A JSON value's outline for the log: keys and kinds, no values.
fn shape(v: &Value, depth: usize) -> String {
    match v {
        Value::Object(m) if depth < 4 => format!("{{{}}}", m.iter().map(|(k, x)| format!("{k}:{}", shape(x, depth + 1))).collect::<Vec<_>>().join(",")),
        Value::Object(_) => "{…}".into(),
        Value::Array(a) => format!("[{}×{}]", a.len(), a.first().map(|x| shape(x, depth + 1)).unwrap_or_default()),
        Value::String(s) if s.starts_with("/direct_v2/") => s.split('/').filter(|p| !p.bytes().all(|c| c.is_ascii_digit())).collect::<Vec<_>>().join("/"),
        Value::String(s) => format!("s{}", s.len()),
        Value::Number(_) => "n".into(),
        other => other.to_string(),
    }
}

/// Times a thread the realtime named is read before its changes wait for the next inbox read.
const THREAD_TRIES: u32 = 4;

/// What a received publish asks of the connection.
enum Flow {
    Go,
    /// IRIS refused the subscription, or a sync can't be read: read the inbox again and subscribe from it.
    Resubscribe(String),
}

/// The next packet id (1..=65535; 0 is not one).
fn next_id(id: &mut u16) -> u16 {
    *id = id.wrapping_add(1).max(1);
    *id
}

/// A TLS connection to the broker.
async fn open_tls() -> R<tokio_websockets::MaybeTlsStream<tokio::net::TcpStream>> {
    let tcp = tokio::net::TcpStream::connect((mqtt::HOST, mqtt::PORT)).await.map_err(err)?;
    let _ = tcp.set_nodelay(true);
    let tls = tokio_websockets::Connector::new().map_err(err)?;
    tls.wrap(mqtt::HOST, tcp).await.map_err(err)
}

impl Ig {
    /// Keeps the app's realtime connection open while the account is connected as the app;
    /// opens it again after a drop (at once on a new network, else after a growing wait).
    /// Disconnected, it closes the connection at once and idles: the task lives as long as the
    /// inbox reads' loop, which ends it (a quick reconnection finds it still there).
    pub(crate) async fn native_realtime(&self) {
        // The lab's way to measure the inbox reads alone, as the web's sync socket.
        if std::env::var_os("MOSAIK_IG_NO_LIVE").is_some() {
            return;
        }
        self.native_realtime_with(open_tls).await;
    }

    /// [Self::native_realtime] over the connections `open` makes (the tests' are in memory).
    pub(crate) async fn native_realtime_with<F, Fut, S>(&self, mut open: F)
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = R<S>>,
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let mut net = self.net_watch();
        let mut backoff = crate::client_id::Backoff::new(Duration::from_secs(5), Duration::from_secs(600));
        loop {
            if self.lock().native.is_none() {
                crate::client_id::wait_or_network(&mut net, Duration::from_secs(1)).await;
                continue;
            }
            let started = now_ms();
            // The phone changed networks: this connection may be dead without knowing it.
            let (r, moved) = tokio::select! {
                r = self.native_rt_once(&mut open) => (r, false),
                _ = net.changed() => (Err(err("the phone changed networks")), true),
            };
            {
                let mut i = self.lock();
                i.live = false;
                i.native_rt = None;
            }
            self.set_app_call_mqtt(None);
            match r {
                Ok(()) => log::info!("instagram (app) realtime: closed"),
                Err(e) => log::warn!("instagram (app) realtime: {e}"),
            }
            if self.lock().native.is_none() {
                continue;
            }
            // A connection that lasted starts the waits over; one refused at once waits longer.
            if moved || now_ms() - started > 120_000 {
                backoff.ok();
            }
            let pause = if moved { Duration::from_secs(1) } else { backoff.fail() };
            if crate::client_id::wait_or_network(&mut net, pause).await {
                backoff.ok();
            }
        }
    }

    async fn native_rt_once<F, Fut, S>(&self, open: &mut F) -> R<()>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = R<S>>,
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let n = self.lock().native.clone().ok_or_else(|| err("not connected"))?;
        let s = n.saved_session().ok_or_else(|| err("no native session"))?;
        if s.sessionid.is_empty() {
            return Err(err("the session carries no sessionid for the realtime"));
        }
        let (seq, snapshot) = self.take_iris_seq(&n).await?;
        let io = tokio::time::timeout(Duration::from_secs(30), open()).await.map_err(|_| err("the broker did not answer in time"))??;
        self.native_rt_session(&n, &s, io, seq, snapshot).await
    }

    /// The sequence of a fresh inbox read (what came before it is stored already): the last
    /// read's, taken once, or a new read's.
    async fn take_iris_seq(&self, n: &Native) -> R<(i64, i64)> {
        let kept = std::mem::take(&mut self.lock().iris_seq);
        if kept.0 > 0 {
            return Ok(kept);
        }
        self.native_poll(n).await?;
        let s = std::mem::take(&mut self.lock().iris_seq);
        if s.0 <= 0 {
            return Err(err("the inbox gave no sequence number"));
        }
        Ok(s)
    }

    /// Keeps an inbox read's snapshot for the IRIS subscription (the first page's only).
    pub(crate) fn keep_iris_seq(&self, page: &NInbox) {
        if page.seq_id > 0 {
            self.lock().iris_seq = (page.seq_id, page.snapshot_at_ms);
        }
    }

    /// Whether the account should show as active now: one of its chats is on screen, or one
    /// of its calls rings or goes on (the app is on screen for a call), and ghost mode doesn't
    /// hide it. A device left in the background has its calls rung on /pubsub only and its
    /// call requests left unanswered (seen from mosaik-mcp, where no chat is ever open).
    fn shown_active(&self) -> bool {
        if self.native_ghost() {
            return false;
        }
        if self.call_in_progress() {
            return true;
        }
        let room = crate::inbox::viewing_room_id();
        if room.is_empty() {
            return false;
        }
        let Some(login) = self.me() else { return false };
        self.inbox
            .db()
            .query_row("SELECT 1 FROM room WHERE room_id=? AND network=? AND login_id=?", rusqlite::params![room, NET, login], |_| Ok(()))
            .is_ok()
    }

    /// Says the app is in the foreground now, ahead of the realtime's next look, so that a
    /// call placed right after finds the device in the foreground. False when the realtime
    /// is down or ghost mode hides the account.
    pub(crate) fn app_foreground_now(&self) -> bool {
        if self.native_ghost() {
            return false;
        }
        let Some(tx) = self.lock().native_rt.clone() else { return false };
        tx.send((topic::FOREGROUND_STATE, foreground_payload(true))).is_ok()
    }

    /// Whether ghost mode hides the account's "active now" (the setting rt.rs reads too).
    fn native_ghost(&self) -> bool {
        self.inbox.setting("ghost").and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v["online"].as_bool()).unwrap_or(false)
    }

    async fn native_rt_session<S>(&self, n: &Arc<Native>, s: &Session, io: S, seq: i64, snapshot: i64) -> R<()>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let ghost = self.native_ghost();
        let (rd, mut wr) = tokio::io::split(io);
        let mut rd = mqtt::Reader::new(rd);
        // Always connected as in the background: the account shows as active only while one
        // of its chats is open here (`shown_active`), never in ghost mode.
        let info = connect_info(n, s, false, now_ms());
        wr.write_all(&mqtt::connect(&info.to_thrift(), KEEP_ALIVE)).await.map_err(err)?;
        match tokio::time::timeout(Duration::from_secs(20), rd.next()).await {
            Ok(Ok(Packet::ConnAck { code: 0 })) => {}
            Ok(Ok(Packet::ConnAck { code })) => return Err(err(format!("the broker refused the connection (code {code})"))),
            Ok(Ok(other)) => return Err(err(format!("the broker answered {other:?} to the connection"))),
            Ok(Err(e)) => return Err(err(e)),
            Err(_) => return Err(err("the broker did not accept the connection in time")),
        }
        log::info!("instagram (app) realtime: connected (ghost online: {ghost})");
        let mut id = 0u16;
        let publish = |id: &mut u16, topic: &str, payload: &[u8]| mqtt::publish(topic, &mqtt::compress(payload), 1, next_id(id));
        wr.write_all(&publish(&mut id, topic::IRIS_SUB, iris_payload(seq, snapshot).as_bytes())).await.map_err(err)?;
        let subs = subs_payload(&s.user_id, &crate::instagram::uuid4());
        wr.write_all(&publish(&mut id, topic::REALTIME_SUB, subs.as_bytes())).await.map_err(err)?;
        // The people of the 1:1 chats: their "active now", and its changes on this connection.
        let mut pks = self.presence_contacts();
        pks.truncate(PRESENCE_PEOPLE);
        // (The tests' in-memory broker has no API behind it; their live check does.)
        if !pks.is_empty() && (!cfg!(test) || std::env::var_os("IG_LIVE_DIR").is_some()) {
            match tokio::time::timeout(Duration::from_secs(15), n.presence(&pks)).await {
                Ok(Ok(v)) => {
                    let evs = presence_answer(&v);
                    let active = evs.iter().filter(|e| matches!(e, Ev::Presence { online: true, .. })).count();
                    log::info!("instagram (app) realtime: presence of {} people asked, {} given, {active} active now", pks.len(), evs.len());
                    self.apply_native_events(evs);
                }
                Ok(Err(e)) => log::warn!("instagram (app) realtime: presence: {e}"),
                Err(_) => log::warn!("instagram (app) realtime: presence: no answer in time"),
            }
        }
        // The queue typing goes out through while this connection is up; dropped by a
        // disconnection, which ends the connection at once.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        self.lock().native_rt = Some(tx);
        // Calls ring on this connection too (/pubsub): their answers go back on it, as whole
        // packets on /t_rtc_multi. `rtc` is held for the whole connection, so `rtc_rx` never
        // ends while it is up.
        let (rtc_tx, mut rtc_rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let rtc = crate::msgr::rpsig::Signaling::mqtt_on(rtc_tx, "instagram", topic::RTC_MULTI, true);
        self.set_app_call_mqtt(Some(rtc.clone()));
        let mut ping = tokio::time::interval(PING_EVERY);
        ping.tick().await;
        let mut look = tokio::time::interval(Duration::from_secs(1));
        let mut shown = false;
        let mut last_rx = tokio::time::Instant::now();
        let mut resubscribed = false;
        loop {
            tokio::select! {
                _ = ping.tick() => {
                    // Disconnected, or ghost mode turned on or off: start again (or stop).
                    if self.lock().native.is_none() || self.native_ghost() != ghost {
                        let _ = wr.write_all(&mqtt::DISCONNECT).await;
                        return Ok(());
                    }
                    if last_rx.elapsed() > SILENCE {
                        return Err(err("no answer from the broker"));
                    }
                    wr.write_all(&mqtt::PINGREQ).await.map_err(err)?;
                }
                _ = look.tick() => {
                    let want = self.shown_active();
                    if want != shown {
                        shown = want;
                        log::info!("instagram (app) realtime: shown active {want}");
                        wr.write_all(&publish(&mut id, topic::FOREGROUND_STATE, &foreground_payload(want))).await.map_err(err)?;
                    }
                }
                Some(p) = rtc_rx.recv() => {
                    if !p.is_empty() {
                        wr.write_all(&p).await.map_err(err)?;
                    }
                }
                out = rx.recv() => match out {
                    Some((topic, payload)) => {
                        // A foreground state sent ahead of the look (a call placed): the look
                        // takes it back once nothing keeps the account shown.
                        if topic == topic::FOREGROUND_STATE {
                            shown = payload == foreground_payload(true);
                        }
                        wr.write_all(&publish(&mut id, topic, &payload)).await.map_err(err)?
                    }
                    None => {
                        let _ = wr.write_all(&mqtt::DISCONNECT).await;
                        return Ok(());
                    }
                },
                p = rd.next() => {
                    let p = p.map_err(err)?;
                    last_rx = tokio::time::Instant::now();
                    match &p {
                        Packet::Publish { topic, qos, payload, .. } => log::debug!("instagram (app) realtime: rx publish {} qos {qos} {} bytes", topic::id(topic), payload.len()),
                        Packet::PingResp => {}
                        other => log::debug!("instagram (app) realtime: rx {other:?}"),
                    }
                    match p {
                        Packet::Publish { topic, qos, id: pid, payload } => {
                            if let (1.., Some(pid)) = (qos, pid) {
                                wr.write_all(&mqtt::puback(pid)).await.map_err(err)?;
                            }
                            if let Flow::Resubscribe(why) = self.on_native_publish(topic::id(&topic), &payload) {
                                if std::mem::replace(&mut resubscribed, true) {
                                    return Err(err(format!("IRIS refused again ({why})")));
                                }
                                log::info!("instagram (app) realtime: IRIS refused ({why}): reading the inbox again");
                                self.native_poll(n).await?;
                                let (seq, snapshot) = std::mem::take(&mut self.lock().iris_seq);
                                wr.write_all(&publish(&mut id, topic::IRIS_SUB, iris_payload(seq, snapshot).as_bytes())).await.map_err(err)?;
                            }
                        }
                        Packet::PingReq => wr.write_all(&[0xD0, 0x00]).await.map_err(err)?,
                        Packet::Disconnect => return Err(err("the broker closed the connection")),
                        _ => {}
                    }
                }
            }
        }
    }

    fn on_native_publish(&self, topic: &str, payload: &[u8]) -> Flow {
        match topic {
            topic::MESSAGE_SYNC => {
                // Changes that can't be read are not lost: the inbox is read again.
                let Some(body) = mqtt::inflate(payload) else { return Flow::Resubscribe("a message sync that can't be inflated".into()) };
                let Ok(v) = serde_json::from_slice::<Value>(&body) else {
                    log::info!("instagram (app) realtime: message sync not JSON ({} bytes)", body.len());
                    return Flow::Go;
                };
                let (evs, seq) = sync_events(&v);
                if evs.is_empty() {
                    log::info!("instagram (app) realtime: sync {} (seq {seq})", shape(&v, 0));
                }
                self.apply_native_events(evs);
            }
            topic::REALTIME_SUB => self.apply_native_events(realtime_sub_events(payload)),
            topic::PUBSUB | topic::RTC_MULTI => {
                if !self.on_app_rtc_publish(payload) {
                    log::debug!("instagram (app) realtime: publish {topic} of {} bytes without a call message: {}", payload.len(), pubsub_outline(payload));
                }
            }
            topic::IRIS_SUB_RESPONSE => {
                let v = serde_json::from_slice::<Value>(&mqtt::inflate(payload).unwrap_or_default()).unwrap_or(Value::Null);
                match iris_answer(&v) {
                    Iris::Subscribed => {
                        log::info!("instagram (app) realtime: subscribed");
                        self.lock().live = true;
                    }
                    Iris::Refused(why) => return Flow::Resubscribe(why),
                }
            }
            topic::SEND_MESSAGE_RESPONSE => {
                let v = serde_json::from_slice::<Value>(&mqtt::inflate(payload).unwrap_or_default()).unwrap_or(Value::Null);
                if v.get("status").and_then(Value::as_str) != Some("ok") {
                    log::info!("instagram (app) realtime: send answer {}", shape(&v, 0));
                }
            }
            _ => {}
        }
        Flow::Go
    }

    /// Applies the realtime's changes to the Inbox. A thread not known here, or one that
    /// changed itself, is read again over the API (its new items then added live).
    pub(crate) fn apply_native_events(&self, evs: Vec<Ev>) {
        let me = self.me().unwrap_or_default();
        let mut reads: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for ev in evs {
            match ev {
                Ev::Item { thread, item } => match self.room_of_thread_id(&thread) {
                    Some(room) => {
                        if let Some(it) = parse_item(&item) {
                            self.native_live_item(&room, &it);
                        }
                    }
                    None => reads.entry(thread).or_default().push(item),
                },
                Ev::Unsent { thread, item_id } => {
                    // Only the app's own ids (digits): never a message kept from a web login.
                    if let Some(room) = self.room_of_thread_id(&thread)
                        && !item_id.is_empty()
                        && item_id.bytes().all(|c| c.is_ascii_digit())
                    {
                        self.inbox.redact(&room, &item_id);
                    }
                }
                Ev::Reaction { thread, item_id, sender, emoji, ts_ms } => {
                    let Some(room) = self.room_of_thread_id(&thread) else { continue };
                    let mine = !me.is_empty() && sender == me;
                    let ts = if ts_ms > 0 { ts_ms } else { now_ms() };
                    self.inbox.react(NET, &room, &item_id, if mine { "" } else { &sender }, mine, &emoji, ts);
                }
                Ev::Seen { thread, user, item_id, ts_ms } => {
                    let Some(room) = self.room_of_thread_id(&thread) else { continue };
                    // The seen item's own time when it is here (the receipt points at it).
                    let at = self
                        .inbox
                        .event_of(&room, &item_id)
                        .and_then(|ev| self.inbox.db().query_row("SELECT ts FROM event WHERE event_id=?", [&ev], |r| r.get::<_, i64>(0)).ok())
                        .unwrap_or(ts_ms);
                    if at <= 0 || me.is_empty() {
                        continue;
                    }
                    if user == me {
                        self.inbox.read_elsewhere_upto(&room, at);
                    } else {
                        self.inbox.receipt_upto(NET, &room, &user, at);
                    }
                }
                Ev::Typing { thread, sender, on, ttl_ms } => {
                    if let Some((room, data)) = self.native_typing_change(&thread, &sender, on, ttl_ms, &me) {
                        self.inbox.emit("typing", &room, "", NET, Some(data));
                    }
                }
                Ev::Thread(thread) => {
                    reads.entry(thread).or_default();
                }
                Ev::Presence { user, online, last_ms } => self.native_presence(&user, online, last_ms, &me),
            }
        }
        if !reads.is_empty() {
            self.read_threads_later(reads);
        }
    }

    /// A typing change as the web's realtime hands it to the Inbox: (room, `{user_id,
    /// timeout_ms, type}`); None for the user's own typing or a chat not here.
    pub(crate) fn native_typing_change(&self, thread: &str, sender: &str, on: bool, ttl_ms: i64, me: &str) -> Option<(String, Value)> {
        if !sender.is_empty() && sender == me {
            return None;
        }
        let room = self.room_of_thread_id(thread)?;
        let user = {
            let db = self.inbox.db();
            let them = Inbox::user_id(NET, sender);
            // Not a member here: a 1:1 chat's other person; in a group, never another member.
            db.query_row("SELECT user_id FROM member WHERE room_id=?1 AND user_id=?2", rusqlite::params![room, them], |r| r.get::<_, String>(0))
                .or_else(|_| {
                    db.query_row("SELECT m.user_id FROM member m JOIN room r ON r.room_id=m.room_id WHERE m.room_id=?1 AND r.is_dm=1 AND m.user_id<>?2 LIMIT 1", rusqlite::params![room, Inbox::user_id(NET, me)], |r| r.get(0))
                })
                .unwrap_or(them)
        };
        Some((room, json!({ "user_id": user, "timeout_ms": if on { ttl_ms } else { 0 }, "type": "text" })))
    }

    /// Someone's "active now" in the 1:1 chats with them, by the web's rule (a change only).
    fn native_presence(&self, user: &str, online: bool, last_ms: i64, me: &str) {
        let rooms: Vec<String> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(
                "SELECT DISTINCT r.room_id FROM room r JOIN member m ON m.room_id=r.room_id
                 WHERE r.network=?1 AND r.login_id=?2 AND r.is_dm=1 AND m.user_id=?3",
            ) else {
                return;
            };
            st.query_map(rusqlite::params![NET, me, Inbox::user_id(NET, user)], |r| r.get(0)).map(|it| it.flatten().collect()).unwrap_or_default()
        };
        for room in rooms {
            let was = self.inbox.presence(&room);
            let was_online = was.get("online").and_then(Value::as_bool);
            let was_last = was.get("last_seen").and_then(Value::as_i64).unwrap_or(0);
            if was_online != Some(online) || (!online && last_ms > was_last + 60_000) {
                self.inbox.set_presence(&room, online, last_ms);
            }
        }
    }

    /// Reads threads again, one after the other a little apart (a burst of reads is what
    /// Instagram limits). A thread new here is stored as history, then the items the realtime
    /// brought for it added live (they notify). A read that fails is tried again later, up to
    /// [THREAD_TRIES] times in all, with those items kept.
    fn read_threads_later(&self, reads: BTreeMap<String, Vec<Value>>) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut queue: std::collections::VecDeque<(String, Vec<Value>, u32)> = reads.into_iter().map(|(t, i)| (t, i, 1)).collect();
            let mut first = true;
            while let Some((thread, items, tries)) = queue.pop_front() {
                if tries > 1 {
                    tokio::time::sleep(crate::client_id::jitter(Duration::from_secs(5 * tries as u64 * tries as u64), 0.3)).await;
                } else if !std::mem::take(&mut first) {
                    tokio::time::sleep(crate::client_id::jitter(Duration::from_millis(375), 0.3)).await;
                }
                let Some(n) = me.lock().native.clone() else { return };
                let mut t = match n.thread(&thread, None, THREAD_PAGE).await {
                    Ok(t) => t,
                    Err(e) => {
                        log::warn!("instagram (app) realtime: thread read (try {tries}): {e}");
                        if tries < THREAD_TRIES {
                            queue.push_back((thread, items, tries + 1));
                        }
                        continue;
                    }
                };
                let live: Vec<_> = items.iter().filter_map(parse_item).collect();
                if let Some(room) = me.room_of_thread_id(&thread) {
                    me.store_native_thread(&t, true);
                    // Made meanwhile by another read: the items brought here may not be in it.
                    for it in live.iter().rev().filter(|l| !t.items.iter().any(|x| x.item_id == l.item_id)) {
                        me.native_live_item(&room, it);
                    }
                    continue;
                }
                t.items.retain(|x| !live.iter().any(|l| l.item_id == x.item_id));
                if let Some(room) = me.store_native_thread(&t, false) {
                    for it in live.iter().rev() {
                        me.native_live_item(&room, it);
                    }
                }
            }
        });
    }

    /// Tells a thread's people that the user is typing (or stopped), over the realtime
    /// connection; an error while it is down (typing is not worth a request of its own).
    pub(crate) async fn native_typing(&self, portal: &str, on: bool) -> R<()> {
        let thread = Self::thread_long(portal);
        if thread.is_empty() || !thread.bytes().all(|c| c.is_ascii_digit()) {
            return Err(err("Instagram: unknown chat"));
        }
        let tx = self.lock().native_rt.clone().ok_or_else(|| err("Instagram's realtime connection is not open"))?;
        let payload = typing_payload(thread, on, &crate::instagram::uuid4());
        tx.send((topic::SEND_MESSAGE, payload.into_bytes())).map_err(|_| err("Instagram's realtime connection closed"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_foreground_state_says_whether_the_account_shows_active() {
        // A zero byte, then compact Thrift (field ids as deltas): bools true (1) or false (2),
        // keepAliveTimeout 60 (i32 zigzag), stop.
        assert_eq!(foreground_payload(true), [0x00, 0x11, 0x11, 0x15, 0x78, 0x00]);
        assert_eq!(foreground_payload(false), [0x00, 0x12, 0x12, 0x15, 0x78, 0x00]);
    }
    use crate::ig::native::direct::{parse_inbox, parse_thread};

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    const ME: &str = "1111";
    const THEM: &str = "2222";
    const TID: &str = "340282366841710300949128100000000002";

    fn token(user: &str) -> String {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(json!({ "ds_user_id": user, "sessionid": format!("{user}%3Aabc%3A1") }).to_string());
        format!("Bearer IGT:2:{b64}")
    }

    /// An account logged in as the app, connected without any request made, with a 1:1 chat
    /// (Alice's "hello", my "hi") stored as history.
    fn account(name: &str) -> (std::path::PathBuf, Ig, String) {
        let dir = std::env::temp_dir().join(format!("omni-ig-rt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, 0);
        ig.inbox.set_setting(&ig.skey("user_id"), ME);
        ig.inbox.set_setting(&ig.skey("native.token"), &token(ME));
        ig.set_native_mode(true);
        ig.lock().native = Some(Arc::new(Native::new(ig.inbox.clone(), 0).unwrap()));
        let page = parse_inbox(&json!({ "inbox": { "threads": [dm(vec![
            json!({ "item_id": "2", "user_id": ME, "timestamp": 1_765_600_002_000_000_i64, "item_type": "text", "text": "hi" }),
            json!({ "item_id": "1", "user_id": THEM, "timestamp": 1_765_600_001_000_000_i64, "item_type": "text", "text": "hello" }),
        ])], "has_older": false }, "seq_id": 77, "snapshot_at_ms": 1_765_600_003_000_i64 }));
        ig.store_native_inbox(&page, false);
        ig.keep_iris_seq(&page);
        let room = ig.room_of_thread_id(TID).unwrap();
        (dir, ig, room)
    }

    fn dm(items: Vec<Value>) -> Value {
        json!({ "thread_id": TID, "thread_v2_id": "17890000000000002", "is_group": false,
                "users": [{ "pk": THEM, "username": "alice", "full_name": "Alice" }],
                "last_activity_at": 1_765_600_002_000_000_i64, "items": items, "has_older": false })
    }

    fn body(ig: &Ig, room: &str, remote: &str) -> Option<(String, String, bool)> {
        let ev = ig.inbox.event_of(room, remote)?;
        ig.inbox
            .db()
            .query_row("SELECT sender, content, redacted FROM event WHERE event_id=?", [&ev], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .ok()
            .map(|(s, c, d): (String, String, bool)| (s, serde_json::from_str::<Value>(&c).unwrap()["body"].as_str().unwrap_or("").to_string(), d))
    }

    /// A message sync batch as the broker sends it (values as JSON text).
    fn sync(ops: Vec<(&str, &str, Value)>) -> Value {
        let data: Vec<Value> = ops
            .into_iter()
            .map(|(op, path, value)| json!({ "op": op, "path": path, "value": if value.is_string() { value } else { Value::String(value.to_string()) } }))
            .collect();
        json!([{ "event": "patch", "seq_id": 78, "realtime": true, "data": data }])
    }

    #[test]
    fn subscriptions_are_written_as_the_app_does() {
        let iris: Value = serde_json::from_str(&iris_payload(123, 456)).unwrap();
        assert_eq!(iris, json!({ "seq_id": 123, "snapshot_at_ms": 456, "snapshot_app_version": APP_VERSION }));
        let subs: Value = serde_json::from_str(&subs_payload(ME, "sub-1")).unwrap();
        let list: Vec<&str> = subs["sub"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
        assert_eq!(list, vec![
            r#"1/graphqlsubscriptions/17867973967082385/{"input_data":{"user_id":"1111"}}"#,
            r#"1/graphqlsubscriptions/17846944882223835/{"input_data":{"client_subscription_id":"sub-1"}}"#,
        ]);
        assert_eq!(typing_payload("42", false, "ctx-1"), r#"{"action":"indicate_activity","thread_id":"42","activity_status":"0","client_context":"ctx-1"}"#);
        assert_eq!(iris_answer(&json!({ "succeeded": true, "seq_id": 5 })), Iris::Subscribed);
        assert_eq!(iris_answer(&json!({ "succeeded": false, "error_type": 1, "error_message": "seq_id too old" })), Iris::Refused("error 1 seq_id too old".into()));
        assert!(matches!(iris_answer(&Value::Null), Iris::Refused(_)));
    }

    #[test]
    fn the_connect_names_this_device_and_session() {
        let (dir, ig, _) = account("connect");
        let n = ig.lock().native.clone().unwrap();
        let s = n.saved_session().unwrap();
        let info = connect_info(&n, &s, true, 0x1_2345_6789);
        assert_eq!(info.client_identifier, n.device.phone_id[..20]);
        assert_eq!(info.device_id, n.device.phone_id);
        assert_eq!(info.user_id, 1111);
        assert_eq!(info.password, "sessionid=1111%3Aabc%3A1");
        assert_eq!(info.app_id, 567_067_343_352_427);
        assert_eq!(info.client_mqtt_session_id, 0x2345_6789, "kept to 32 bits");
        assert!(info.user_agent.starts_with("Instagram 458.0.0.58.163 Android"));
        let asi: BTreeMap<_, _> = info.app_specific_info.iter().cloned().collect();
        assert_eq!(asi["X-IG-Capabilities"], CAPABILITIES);
        assert_eq!(asi["app_version"], APP_VERSION);
        assert!(serde_json::from_str::<Value>(&asi["everclear_subscriptions"]).is_ok());
        assert!(info.make_user_available_in_foreground && info.is_initially_foreground && !info.no_automatic_foreground);
        // Ghost mode: never shown active by this connection.
        let ghost = connect_info(&n, &s, false, 0);
        assert!(!ghost.make_user_available_in_foreground && !ghost.is_initially_foreground && ghost.no_automatic_foreground);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn message_sync_patches_are_read() {
        let v = sync(vec![
            ("add", &format!("/direct_v2/threads/{TID}/items/30"), json!({ "item_id": "30", "user_id": THEM, "timestamp": "1765600010000000", "item_type": "text", "text": "new" })),
            ("replace", &format!("/direct_v2/threads/{TID}/items/1"), json!({ "user_id": THEM, "item_type": "text", "text": "hello!" })),
            ("remove", &format!("/direct_v2/threads/{TID}/items/2"), json!("2")),
            ("add", &format!("/direct_v2/threads/{TID}/items/1/reactions/emojis/{THEM}"), json!({ "emoji": "❤", "sender_id": THEM, "timestamp": 1_765_600_011_000_000_i64 })),
            ("remove", &format!("/direct_v2/threads/{TID}/items/1/reactions/likes/{ME}"), Value::Null),
            ("replace", &format!("/direct_v2/threads/{TID}/participants/{THEM}/has_seen"), json!({ "item_id": "2", "timestamp": "1765600012000000" })),
            ("add", &format!("/direct_v2/threads/{TID}/activity_indicator_id/6800011111"), json!({ "timestamp": 1_765_600_013_000_i64, "sender_id": THEM, "ttl": 12000, "activity_status": 1 })),
            ("add", "/direct_v2/inbox/threads/999", json!({ "thread_id": "999" })),
            ("replace", "/direct_v2/inbox/unseen_count", json!(3)),
            ("replace", &format!("/direct_v2/threads/{TID}/admin_user_ids"), json!([])),
        ]);
        let (evs, seq) = sync_events(&v);
        assert_eq!(seq, 78);
        let Ev::Item { thread, item } = &evs[0] else { panic!("{evs:?}") };
        assert_eq!((thread.as_str(), item["text"].as_str()), (TID, Some("new")));
        let Ev::Item { item, .. } = &evs[1] else { panic!("{evs:?}") };
        assert_eq!(item["item_id"], "1", "the id taken from the path");
        assert_eq!(&evs[2..], &[
            Ev::Unsent { thread: TID.into(), item_id: "2".into() },
            Ev::Reaction { thread: TID.into(), item_id: "1".into(), sender: THEM.into(), emoji: "❤️".into(), ts_ms: 1_765_600_011_000 },
            Ev::Reaction { thread: TID.into(), item_id: "1".into(), sender: ME.into(), emoji: String::new(), ts_ms: 0 },
            Ev::Seen { thread: TID.into(), user: THEM.into(), item_id: "2".into(), ts_ms: 1_765_600_012_000 },
            Ev::Typing { thread: TID.into(), sender: THEM.into(), on: true, ttl_ms: 12_000 },
            Ev::Thread("999".into()),
        ]);
    }

    #[test]
    fn a_presence_answer_is_read() {
        let v = json!({ "status": "ok", "user_presence": {
            "2222": { "is_active": true, "last_activity_at_ms": 1_765_600_000_000_i64, "in_threads": [] },
            "3333": { "is_active": false, "last_activity_at_ms": "1765600000" },
            "x": { "is_active": true }
        } });
        let mut evs = presence_answer(&v);
        evs.sort_by_key(|e| format!("{e:?}"));
        assert_eq!(
            evs,
            vec![
                Ev::Presence { user: "2222".into(), online: true, last_ms: 1_765_600_000_000 },
                Ev::Presence { user: "3333".into(), online: false, last_ms: 1_765_600_000_000 },
            ]
        );
        assert!(presence_answer(&json!({ "status": "ok" })).is_empty());
    }

    #[test]
    fn realtime_subscription_events_are_read() {
        // Thrift {1: "direct", 2: JSON}, compressed, as the broker sends typing.
        let typing = json!({ "event": "patch", "data": [{ "op": "add", "path": format!("/direct_v2/threads/{TID}/activity_indicator_id/5"),
            "value": json!({ "sender_id": THEM, "activity_status": "0", "ttl": 1000 }).to_string() }] });
        let mut w = mqtt::ThriftWriter::default();
        w.string(1, "direct").string(2, &typing.to_string());
        let evs = realtime_sub_events(&mqtt::compress(&w.finish()));
        assert_eq!(evs, vec![Ev::Typing { thread: TID.into(), sender: THEM.into(), on: false, ttl_ms: 3_000 }]);
        // JSON whose message is JSON text (aiograpi's shape), and app presence.
        let wrapped = json!({ "message": json!({ "data": [{ "path": format!("/direct_v2/threads/{TID}/activity_indicator_id"),
            "value": json!({ "activity_status": "1", "sender_id": THEM }).to_string() }] }).to_string() });
        assert_eq!(realtime_sub_events(wrapped.to_string().as_bytes()), vec![Ev::Typing { thread: TID.into(), sender: THEM.into(), on: true, ttl_ms: 12_000 }]);
        let presence = json!({ "presence_event": { "user_id": THEM, "is_active": false, "last_activity_at_ms": "1765600000000", "in_threads": null } });
        let mut w = mqtt::ThriftWriter::default();
        w.string(1, "app_presence").string(2, &presence.to_string());
        assert_eq!(realtime_sub_events(&w.finish()), vec![Ev::Presence { user: THEM.into(), online: false, last_ms: 1_765_600_000_000 }]);
        assert!(realtime_sub_events(b"\x00garbage").is_empty());
    }

    #[test]
    fn changes_reach_the_inbox() {
        let (dir, ig, room) = account("apply");
        let (evs, _) = sync_events(&sync(vec![
            ("add", &format!("/direct_v2/threads/{TID}/items/30"), json!({ "item_id": "30", "user_id": THEM, "timestamp": 1_765_600_010_000_000_i64, "item_type": "text", "text": "new" })),
            ("add", &format!("/direct_v2/threads/{TID}/items/1/reactions/emojis/{THEM}"), json!({ "emoji": "😂", "sender_id": THEM, "timestamp": 1_765_600_011_000_000_i64 })),
            ("replace", &format!("/direct_v2/threads/{TID}/participants/{THEM}/has_seen"), json!({ "item_id": "2", "timestamp": "1765600012000000" })),
        ]));
        ig.apply_native_events(evs);
        let alice = Inbox::user_id(NET, THEM);
        assert_eq!(body(&ig, &room, "30"), Some((alice.clone(), "new".into(), false)), "the new message, live");
        let unread: i64 = ig.inbox.db().query_row("SELECT unread FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert_eq!(unread, 1);
        let target = ig.inbox.event_of(&room, "1").unwrap();
        let key: String = ig.inbox.db().query_row("SELECT key FROM reaction WHERE target=? AND sender=?", [&target, &alice], |r| r.get(0)).unwrap();
        assert_eq!(key, "😂");
        let seen: String = ig.inbox.db().query_row("SELECT event_id FROM receipt WHERE room_id=? AND user_id=?", [&room, &alice], |r| r.get(0)).unwrap();
        assert_eq!(seen, ig.inbox.event_of(&room, "2").unwrap(), "her receipt on my message");

        // An edit, the reaction taken back, my message unsent; a web id is never touched.
        let (evs, _) = sync_events(&sync(vec![
            ("replace", &format!("/direct_v2/threads/{TID}/items/30"), json!({ "user_id": THEM, "timestamp": 1_765_600_010_000_000_i64, "item_type": "text", "text": "new!" })),
            ("remove", &format!("/direct_v2/threads/{TID}/items/1/reactions/emojis/{THEM}"), Value::Null),
            ("remove", &format!("/direct_v2/threads/{TID}/items/2"), json!("2")),
            ("remove", &format!("/direct_v2/threads/{TID}/items/mid.$x"), json!("mid.$x")),
        ]));
        ig.apply_native_events(evs);
        assert_eq!(body(&ig, &room, "30").map(|b| b.1), Some("new!".into()));
        let left: i64 = ig.inbox.db().query_row("SELECT count(*) FROM reaction WHERE target=?", [&target], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        assert!(body(&ig, &room, "2").unwrap().2, "unsent");
        assert!(!body(&ig, &room, "1").unwrap().2);

        // Typing: handed over as the web's realtime does; mine is not shown.
        let (r, data) = ig.native_typing_change(TID, THEM, true, 12_000, ME).unwrap();
        assert_eq!(r, room);
        assert_eq!(data, json!({ "user_id": alice, "timeout_ms": 12_000, "type": "text" }));
        assert_eq!(ig.native_typing_change(TID, THEM, false, 12_000, ME).unwrap().1["timeout_ms"], 0);
        assert!(ig.native_typing_change(TID, ME, true, 12_000, ME).is_none());
        assert!(ig.native_typing_change("123", THEM, true, 12_000, ME).is_none(), "a chat not here");

        // Presence on the 1:1 chat with her.
        ig.apply_native_events(vec![Ev::Presence { user: THEM.into(), online: true, last_ms: 0 }]);
        assert_eq!(ig.inbox.presence(&room)["online"], true);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The broker's side of a connection in memory: the packets the client sends, in order
    /// (its pings skipped).
    async fn next_sent(r: &mut mqtt::Reader<tokio::io::ReadHalf<tokio::io::DuplexStream>>) -> Packet {
        loop {
            match tokio::time::timeout(Duration::from_secs(5), r.next()).await.expect("the client sent nothing").unwrap() {
                Packet::PingReq => continue,
                p => return p,
            }
        }
    }

    async fn until(what: &str, ok: impl Fn() -> bool) {
        for _ in 0..200 {
            if ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {what}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_loop_subscribes_applies_and_stops() {
        let (dir, ig, room) = account("loop");
        let portal = format!("17890000000000002|{TID}");
        let (to_test, mut conns) = tokio::sync::mpsc::unbounded_channel();
        let opened = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = opened.clone();
        let rt = ig.clone();
        let task = tokio::spawn(async move {
            rt.native_realtime_with(move || {
                let (client, broker) = tokio::io::duplex(1 << 16);
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = to_test.send(broker);
                async move { Ok::<_, crate::engine::EngineError>(client) }
            })
            .await
        });
        let broker = conns.recv().await.unwrap();
        let (rd, mut wr) = tokio::io::split(broker);
        let mut rd = mqtt::Reader::new(rd);

        // CONNECT with the session, then the IRIS subscription from the stored inbox read.
        let Packet::Connect { payload, .. } = next_sent(&mut rd).await else { panic!("no CONNECT") };
        let f = mqtt::read_struct(&mqtt::inflate(&payload).unwrap()).unwrap();
        assert_eq!(mqtt::field(&f, 5).and_then(mqtt::TValue::str), Some("sessionid=1111%3Aabc%3A1"));
        wr.write_all(&[0x20, 0x02, 0x00, 0x00]).await.unwrap();
        let Packet::Publish { topic, payload, .. } = next_sent(&mut rd).await else { panic!() };
        assert_eq!(topic, topic::IRIS_SUB);
        let iris: Value = serde_json::from_slice(&mqtt::inflate(&payload).unwrap()).unwrap();
        assert_eq!((iris["seq_id"].as_i64(), iris["snapshot_at_ms"].as_i64()), (Some(77), Some(1_765_600_003_000)));
        let Packet::Publish { topic, payload, .. } = next_sent(&mut rd).await else { panic!() };
        assert_eq!(topic, topic::REALTIME_SUB);
        assert!(String::from_utf8(mqtt::inflate(&payload).unwrap()).unwrap().contains(TYPING_SUB));
        assert!(!ig.lock().live);

        // Subscribed: the inbox reads slow down. Publishes at QoS 1 are acknowledged.
        wr.write_all(&mqtt::publish("/ig_sub_iris_response", &mqtt::compress(br#"{"succeeded":true,"seq_id":77}"#), 1, 41)).await.unwrap();
        assert_eq!(next_sent(&mut rd).await, Packet::PubAck(41));
        until("live", || ig.lock().live).await;

        // A new message and Alice's "seen", as one batch.
        let batch = sync(vec![
            ("add", &format!("/direct_v2/threads/{TID}/items/31"), json!({ "item_id": "31", "user_id": THEM, "timestamp": 1_765_600_020_000_000_i64, "item_type": "text", "text": "live" })),
            ("replace", &format!("/direct_v2/threads/{TID}/participants/{THEM}/has_seen"), json!({ "item_id": "2", "timestamp": 1_765_600_021_000_000_i64 })),
        ]);
        wr.write_all(&mqtt::publish(topic::MESSAGE_SYNC, &mqtt::compress(batch.to_string().as_bytes()), 1, 42)).await.unwrap();
        assert_eq!(next_sent(&mut rd).await, Packet::PubAck(42));
        until("the message", || body(&ig, &room, "31").is_some()).await;
        // The batch's "seen" comes right after the message: waited for, not read at once.
        let receipts = || ig.inbox.db().query_row("SELECT count(*) FROM receipt WHERE room_id=?", [&room], |r| r.get::<_, i64>(0)).unwrap();
        until("the receipt", || receipts() == 1).await;

        // Typing goes out on the connection.
        ig.typing(&portal, true).await.unwrap();
        let Packet::Publish { topic, payload, qos, .. } = next_sent(&mut rd).await else { panic!() };
        assert_eq!((topic.as_str(), qos), (topic::SEND_MESSAGE, 1));
        let t: Value = serde_json::from_slice(&mqtt::inflate(&payload).unwrap()).unwrap();
        assert_eq!((t["action"].as_str(), t["thread_id"].as_str(), t["activity_status"].as_str()), (Some("indicate_activity"), Some(TID), Some("1")));

        // Disconnected: the connection says goodbye at once and the loop idles (no new one).
        ig.disconnect();
        assert_eq!(next_sent(&mut rd).await, Packet::Disconnect);
        until("down", || !ig.lock().live).await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        assert_eq!(opened.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(!task.is_finished());
        task.abort();
        assert!(ig.typing(&portal, false).await.is_err(), "no connection to send on");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dropped_connection_is_opened_again() {
        let (dir, ig, _) = account("again");
        let (to_test, mut conns) = tokio::sync::mpsc::unbounded_channel();
        let rt = ig.clone();
        let task = tokio::spawn(async move {
            rt.native_realtime_with(move || {
                let (client, broker) = tokio::io::duplex(1 << 16);
                let _ = to_test.send(broker);
                async move { Ok::<_, crate::engine::EngineError>(client) }
            })
            .await
        });
        // The first connection: subscribed, then cut by the broker.
        let broker = conns.recv().await.unwrap();
        let (rd, mut wr) = tokio::io::split(broker);
        let mut rd = mqtt::Reader::new(rd);
        assert!(matches!(next_sent(&mut rd).await, Packet::Connect { .. }));
        wr.write_all(&[0x20, 0x02, 0x00, 0x00]).await.unwrap();
        wr.write_all(&mqtt::publish(topic::IRIS_SUB_RESPONSE, br#"{"succeeded":true}"#, 0, 0)).await.unwrap();
        until("live", || ig.lock().live).await;
        // A fresh inbox read's snapshot for the next subscription (none would read the inbox).
        ig.lock().iris_seq = (90, 1_765_600_100_000);
        drop((rd, wr));
        until("down", || !ig.lock().live).await;
        // The second one, after the wait (5 s or so): subscribed from the new snapshot.
        let broker = tokio::time::timeout(Duration::from_secs(15), conns.recv()).await.expect("not opened again").unwrap();
        let (rd, mut wr) = tokio::io::split(broker);
        let mut rd = mqtt::Reader::new(rd);
        assert!(matches!(next_sent(&mut rd).await, Packet::Connect { .. }));
        wr.write_all(&[0x20, 0x02, 0x00, 0x00]).await.unwrap();
        let Packet::Publish { payload, .. } = next_sent(&mut rd).await else { panic!() };
        let iris: Value = serde_json::from_slice(&mqtt::inflate(&payload).unwrap()).unwrap();
        assert_eq!(iris["seq_id"], 90);
        ig.disconnect();
        task.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_thread_patch_reads_the_thread() {
        // Only the parse: the read itself is a request.
        let t = parse_thread(&dm(vec![])).unwrap();
        assert_eq!(t.thread_id, TID);
        assert_eq!(op_event(&json!({ "op": "replace", "path": format!("/direct_v2/threads/{TID}"), "value": "{}" })), Some(Ev::Thread(TID.into())));
        assert_eq!(op_event(&json!({ "op": "remove", "path": format!("/direct_v2/threads/{TID}"), "value": "{}" })), None);
    }

    /// Live check of the app's realtime on the session `native::tests::live_login` saved:
    /// connects as the app, opens the realtime and prints, for about a minute, every typing,
    /// message, reaction, receipt and presence change it brings (its kind, the chat's portal and
    /// the sender's id; never a message's text, never a token). Sends nothing but the
    /// subscriptions. Run with:
    ///   IG_LIVE_DIR=... cargo test --lib ig::native::realtime::tests::live_native_realtime -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "hits the live Instagram servers"]
    async fn live_native_realtime() {
        struct Tap(tokio::sync::mpsc::UnboundedSender<String>);
        impl crate::inbox::ChangeListener for Tap {
            fn on_change(&self, change: String) {
                let _ = self.0.send(change);
            }
        }
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else {
            println!("(set IG_LIVE_DIR to the directory live_login used)");
            return;
        };
        let secs: u64 = std::env::var("IG_LIVE_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(60);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let inbox = Arc::new(Inbox::open(std::path::Path::new(&dir), Arc::new(Tap(tx))).unwrap());
        // Typing is handed to the app only for the chat on screen, or with the premium option.
        crate::inbox::ACTIVITY_ALLOWED.store(true, std::sync::atomic::Ordering::Relaxed);
        // The realtime's own lines (topics and sizes, never contents) on stderr.
        struct Err2;
        impl log::Log for Err2 {
            fn enabled(&self, m: &log::Metadata) -> bool {
                m.target().contains("ig")
            }
            fn log(&self, r: &log::Record) {
                if self.enabled(r.metadata()) && r.args().to_string().contains("realtime") {
                    eprintln!("{:>6} ms  [{}] {}", now_ms() % 1_000_000, r.level(), r.args());
                }
            }
            fn flush(&self) {}
        }
        let _ = log::set_logger(&Err2).map(|()| log::set_max_level(log::LevelFilter::Debug));
        let ig = Ig::new(inbox, 0);
        ig.set_native_mode(true);
        if let Err(e) = ig.connect(None).await {
            println!("CONNECT error: {e} (state {})", ig.bridge_state());
            return;
        }
        println!("CONNECT OK: listening {secs} s");
        let end = tokio::time::Instant::now() + Duration::from_secs(secs);
        let mut was_live = false;
        loop {
            let live = ig.lock().live;
            if live != was_live {
                println!("{:>6} ms  REALTIME {}", now_ms() % 1_000_000, if live { "SUBSCRIBED (inbox reads slowed)" } else { "DOWN" });
                was_live = live;
            }
            let change = tokio::select! {
                c = rx.recv() => c,
                _ = tokio::time::sleep_until(end) => break,
                _ = tokio::time::sleep(Duration::from_millis(500)) => continue,
            };
            let Some(change) = change else { break };
            let Ok(v) = serde_json::from_str::<Value>(&change) else { continue };
            let kind = v["kind"].as_str().unwrap_or("");
            if !matches!(kind, "typing" | "event" | "event_update" | "receipt" | "reaction" | "presence" | "room") {
                continue;
            }
            let room = v["room_id"].as_str().unwrap_or("");
            let db = ig.inbox.db();
            let portal: String = db.query_row("SELECT portal_id FROM room WHERE room_id=?", [room], |r| r.get(0)).unwrap_or_default();
            let sender: String = match kind {
                "typing" | "receipt" => v.pointer("/data/user_id").and_then(Value::as_str).unwrap_or("").to_string(),
                _ => v["event_id"].as_str().and_then(|e| db.query_row("SELECT sender FROM event WHERE event_id=?", [e], |r| r.get(0)).ok()).unwrap_or_default(),
            };
            let extra = match kind {
                "typing" => format!(" timeout {}", v.pointer("/data/timeout_ms").and_then(Value::as_i64).unwrap_or(-1)),
                "presence" => format!(" online {}", v.pointer("/data/online").and_then(Value::as_bool).unwrap_or(false)),
                _ => String::new(),
            };
            println!("{:>6} ms  {kind:<12} chat {portal}  sender {sender}{extra}", now_ms() % 1_000_000);
        }
        ig.disconnect();
        println!("DONE (realtime was {})", if was_live { "subscribed" } else { "never subscribed" });
    }
}
