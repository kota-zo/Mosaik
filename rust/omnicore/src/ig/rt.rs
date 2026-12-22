//! Instagram's realtime channel, as instagram.com opens it: who is active now and who is typing.
//!
//! instagram.com keeps one WebSocket to `gateway.instagram.com/ws/streamcontroller` and opens
//! "streams" on it, each one a subscription. Its frames are small binary records:
//!
//! - `[type: u8][stream: u16 LE][length: u24 LE][body]`; ping (9) and pong (10) are one byte;
//! - 15 opens a stream: its body is the subscription's JSON headers, answered `{"code":200}`;
//! - 13 carries data: `[seq: u16 LE, high bit = ack wanted]` then a Thrift compact struct whose
//!   binary field holds JSON; 12 acknowledges a data frame by its seq.
//!
//! Two streams are opened: the typing subscription (`IGDTypingIndicatorClientSubscription`)
//! and `PresenceUnifiedJSON`, told which people to follow with `additionalContacts`.
//!
//! Ghost mode ("online" hidden): the presence stream is opened without any report of our own
//! activity, so Instagram is never told this account is active. Typing is only read.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_websockets::Message as WsMessage;

use super::{Ig, NET, err, R};
use crate::inbox::{Inbox, now_ms};
use crate::instagram::uuid4;

const HOST: &str = "gateway.instagram.com";
const APP_ID: &str = crate::client_id::IG_WEB_APP_ID;
const TYPING_DOC: &str = "28367799366176340";
/// Presence capabilities, as instagram.com reports them.
const CAPABILITIES: &str = "268435466";

pub(super) const T_PING: u8 = 9;
pub(super) const T_PONG: u8 = 10;
pub(super) const T_ACK: u8 = 12;
pub(super) const T_DATA: u8 = 13;
pub(super) const T_OPEN: u8 = 15;

const S_TYPING: u16 = 1;
const S_PRESENCE: u16 = 2;

pub(super) type Ws = crate::chrome_net::Ws;

pub(super) fn frame(kind: u8, stream: u16, body: &[u8]) -> Vec<u8> {
    let n = body.len() as u32;
    let mut f = vec![kind, stream as u8, (stream >> 8) as u8, n as u8, (n >> 8) as u8, (n >> 16) as u8];
    f.extend_from_slice(body);
    f
}

pub(super) fn varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// A data frame: the first one of a stream is field 2 `{1: json}`, the next ones field 3
/// `{1: i64 count, 2: json}` (Thrift compact).
fn data(stream: u16, seq: u16, count: Option<u64>, json: &str) -> Vec<u8> {
    let mut b = vec![seq as u8, ((seq >> 8) as u8 & 0x7f) | 0x80];
    match count {
        None => b.extend_from_slice(&[0x2c, 0x18]),
        Some(n) => {
            b.extend_from_slice(&[0x3c, 0x16]);
            varint(n << 1, &mut b); // zigzag of a positive number
            b.push(0x18);
        }
    }
    varint(json.len() as u64, &mut b);
    b.extend_from_slice(json.as_bytes());
    b.extend_from_slice(&[0, 0]);
    frame(T_DATA, stream, &b)
}

/// The JSON inside a data frame: the first `{` from which a whole JSON value parses.
pub(super) fn json_in(body: &[u8]) -> Option<Value> {
    let mut from = 0;
    while let Some(i) = body[from..].iter().position(|&c| c == b'{') {
        let at = from + i;
        let mut it = serde_json::Deserializer::from_slice(&body[at..]).into_iter::<Value>();
        if let Some(Ok(v)) = it.next() {
            return Some(v);
        }
        from = at + 1;
    }
    None
}

fn open_headers(method: &str, extra: &[(&str, &str)]) -> String {
    let mut h = serde_json::Map::new();
    h.insert("x-dgw-app-XRSS-method".into(), json!(method));
    for (k, v) in extra {
        h.insert((*k).into(), json!(v));
    }
    h.insert("x-dgw-app-xrs-body".into(), json!("true"));
    h.insert("x-dgw-app-XRS-Accept-Ack".into(), json!("RSAck"));
    h.insert("x-dgw-app-XRSS-http_referer".into(), json!("https://www.instagram.com/direct/inbox/"));
    Value::Object(h).to_string()
}

/// How long a gateway socket may stay silent (its pongs included) before it counts as dead.
const SILENCE: Duration = Duration::from_secs(90);

impl Ig {
    /// Keeps the realtime channel open while the account is connected; reconnects after a drop.
    pub(crate) async fn realtime(&self) {
        let mut wait = 5u64;
        let mut net = self.net_watch();
        loop {
            if self.lock().session.is_none() {
                return;
            }
            let started = now_ms();
            // The phone changed networks: this socket may be dead without knowing it.
            let (r, moved) = tokio::select! {
                r = self.realtime_once() => (r, false),
                _ = net.changed() => (Err(err("the phone changed networks")), true),
            };
            match r {
                Ok(()) => log::info!("instagram realtime: closed"),
                Err(e) => log::warn!("instagram realtime: {e}"),
            }
            // A connection that lasted resets the wait; one refused at once waits longer.
            wait = if moved || now_ms() - started > 120_000 { 5 } else { (wait * 2).min(600) };
            let pause = if moved { Duration::from_secs(1) } else { crate::client_id::jitter(Duration::from_secs(wait), 0.2) };
            if crate::client_id::wait_or_network(&mut net, pause).await {
                wait = 5;
            }
        }
    }

    fn ghost_online(&self) -> bool {
        self.inbox.setting("ghost").and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v["online"].as_bool()).unwrap_or(false)
    }

    async fn connect_gateway(&self) -> R<Ws> {
        let user = self.lock().session.as_ref().map(|s| s.user_id.clone()).ok_or_else(|| err("not connected"))?;
        let device = self.inbox.setting(&self.skey("rt_device")).filter(|d| d.len() == 36).unwrap_or_else(|| {
            let d = uuid4();
            self.inbox.set_setting(&self.skey("rt_device"), &d);
            d
        });
        self.connect_dgw("streamcontroller", &user, &device, "&x-dgw-app-stream-group=group1").await
    }

    /// Opens one of instagram.com's gateway sockets (`/ws/<endpoint>`) as the account, for the
    /// user ID and device it names ([extra]: more of its query, starting with "&").
    pub(super) async fn connect_dgw(&self, endpoint: &str, user: &str, device: &str, extra: &str) -> R<Ws> {
        let (cookies, ua) = {
            let i = self.lock();
            let s = i.session.as_ref().ok_or_else(|| err("not connected"))?;
            (crate::instagram::join_cookies(&s.cookies), s.user_agent.clone())
        };
        let path = format!(
            "/ws/{endpoint}?x-dgw-appid={APP_ID}&x-dgw-appversion=0&x-dgw-authtype=6%3A0&x-dgw-version=5&x-dgw-uuid={user}&x-dgw-tier=prod&x-dgw-deviceid={device}{extra}"
        );
        // The whole opening (TCP, TLS, upgrade) within 30 s: a server that takes the connection
        // and then says nothing must not hold the socket's loop forever.
        tokio::time::timeout(std::time::Duration::from_secs(30), Self::open_dgw(&path, &ua, &cookies))
            .await
            .map_err(|_| err("Instagram's socket did not answer in time"))?
    }

    async fn open_dgw(path: &str, ua: &str, cookies: &str) -> R<Ws> {
        let b = crate::chrome_net::browser_for(ua);
        crate::chrome_net::websocket(b, &format!("wss://{HOST}{path}"), "https://www.instagram.com", Some(cookies))
            .await
            .map_err(|e| err(format!("the gateway refused the connection ({e})")))
    }

    /// The people whose activity is followed: the other person of each 1:1 chat.
    pub(crate) fn presence_contacts(&self) -> Vec<String> {
        let login = self.me().unwrap_or_default();
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare(
            "SELECT DISTINCT m.user_id FROM room r JOIN member m ON m.room_id=r.room_id
             WHERE r.network=?1 AND r.login_id=?2 AND r.is_dm=1 ORDER BY r.last_ts DESC LIMIT 300",
        ) else {
            return Vec::new();
        };
        let prefix = format!("@{NET}_");
        st.query_map(rusqlite::params![NET, login], |r| r.get::<_, String>(0))
            .map(|it| {
                it.filter_map(Result::ok)
                    .filter_map(|u| u.strip_prefix(&prefix).and_then(|r| r.split(':').next()).map(str::to_string))
                    .filter(|id| !id.is_empty() && id.bytes().all(|c| c.is_ascii_digit()))
                    .collect()
            })
            .unwrap_or_default()
    }

    async fn realtime_once(&self) -> R<()> {
        let mut ws = self.connect_gateway().await?;
        let user = self.lock().session.as_ref().map(|s| s.user_id.clone()).unwrap_or_default();
        let ghost = self.ghost_online();
        log::info!("instagram realtime: connected (ghost online: {ghost})");
        let send = |f: Vec<u8>| WsMessage::binary(f);

        // Typing.
        ws.send(send(frame(T_OPEN, S_TYPING, open_headers("FBGQLS:XDT_DIRECT_REALTIME_EVENT", &[("x-dgw-app-XRSS-doc_id", TYPING_DOC), ("x-dgw-app-XRSS-routing_hint", "IGDTypingIndicatorClientSubscription")]).as_bytes()))).await.map_err(err)?;
        let typing_init = json!({ "input_data": { "user_id": user }, "%options": { "useOSSResponseFormat": true, "client_has_ods_usecase_counters": true } });
        ws.send(send(data(S_TYPING, 0, None, &typing_init.to_string()))).await.map_err(err)?;

        // Presence: our own activity is reported only out of ghost mode, and as in the
        // background (never "foregrounded").
        ws.send(send(frame(T_OPEN, S_PRESENCE, open_headers("PresenceUnifiedJSON", &[]).as_bytes()))).await.map_err(err)?;
        let mut init = json!({ "appFamily": 3, "pollingMode": 1, "appId": APP_ID, "publishEncoding": 2 });
        if !ghost {
            init["presenceReportingRequest"] = json!({ "capabilities": CAPABILITIES, "mutationId": uuid4(), "availability": 2 });
        }
        ws.send(send(data(S_PRESENCE, 0, None, &init.to_string()))).await.map_err(err)?;
        let mut seq: u16 = 1;
        let mut count: u64 = 0;
        let contacts = self.presence_contacts();
        for chunk in contacts.chunks(50) {
            let body = json!({ "payload": { "additionalContacts": { "additionalContacts": chunk } } }).to_string();
            ws.send(send(data(S_PRESENCE, seq, Some(count), &body))).await.map_err(err)?;
            seq = seq.wrapping_add(1) & 0x7fff;
            count += 1;
        }
        log::info!("instagram realtime: following {} people", contacts.len());

        let mut ping = tokio::time::interval(Duration::from_secs(25));
        ping.tick().await;
        // Nothing received (not even a pong) for this long: the socket is dead. Checked on
        // each ping, since a read timeout restarted by every ping would never fire.
        let mut last_rx = tokio::time::Instant::now();
        let mut logged = 0u32;
        let mut typing_logged = 0u32;
        loop {
            tokio::select! {
                _ = ping.tick() => {
                    // Logged out, or ghost mode turned on or off: start again (with or without
                    // our own activity).
                    if self.lock().session.is_none() || self.ghost_online() != ghost {
                        let _ = ws.close().await;
                        return Ok(());
                    }
                    if last_rx.elapsed() > SILENCE {
                        return Err(err("no answer from the gateway"));
                    }
                    ws.send(send(vec![T_PING])).await.map_err(err)?;
                }
                msg = ws.next() => {
                    last_rx = tokio::time::Instant::now();
                    let Some(msg) = msg else { return Ok(()) };
                    let msg = msg.map_err(err)?;
                    if msg.is_close() {
                        return Err(err(format!("closed by the gateway {:?}", msg.as_close())));
                    }
                    if !msg.is_binary() {
                        continue;
                    }
                    let buf: &[u8] = &msg.as_payload()[..];
                    // Same records as Messenger's gateway (drain, deauth and end of stream included).
                    for f in crate::msgr::dgw::frames(buf) {
                        let (kind, stream, body) = (f.kind, f.stream, f.body);
                        match kind {
                            T_PING => ws.send(send(vec![T_PONG])).await.map_err(err)?,
                            T_PONG | crate::msgr::dgw::T_END => {}
                            // The gateway is about to close this connection: reconnect now.
                            crate::msgr::dgw::T_DRAIN => return Err(err(format!("the gateway asked to reconnect (drain {:?})", body.first()))),
                            crate::msgr::dgw::T_DEAUTH => log::info!("instagram realtime: deauth frame from the gateway"),
                            T_DATA if body.len() >= 2 => {
                                let s = u16::from_le_bytes([body[0], body[1] & 0x7f]);
                                if body[1] & 0x80 != 0 {
                                    let ack = frame(T_ACK, stream, &s.to_le_bytes());
                                    ws.send(send(ack)).await.map_err(err)?;
                                }
                                if let Some(v) = json_in(&body[2..]) {
                                    // Presence frames come often: they don't use up the typing ones' log lines.
                                    if (stream == S_TYPING && typing_logged < 20) || logged < 6 {
                                        if stream == S_TYPING { typing_logged += 1 } else { logged += 1 }
                                        log::info!("instagram realtime: stream {stream}: {}", shape(&v, 0));
                                    }
                                    match stream {
                                        S_TYPING => self.on_typing(&v),
                                        S_PRESENCE => self.on_presence(&v),
                                        _ => {}
                                    }
                                }
                            }
                            T_OPEN => {
                                let v = json_in(body).unwrap_or(Value::Null);
                                let code = v["code"].as_i64().unwrap_or(0);
                                if code != 200 {
                                    log::warn!("instagram realtime: stream {stream} refused: {v}");
                                }
                            }
                            T_ACK => {}
                            other => log::info!("instagram realtime: frame {other} on stream {stream} ({} bytes)", body.len()),
                        }
                    }
                }
            }
        }
    }

    /// The chats where someone (by messaging ID or Instagram ID) is the other person.
    fn dm_rooms_of(&self, id: &str) -> Vec<String> {
        let login = self.me().unwrap_or_default();
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare(
            "SELECT DISTINCT r.room_id FROM room r JOIN member m ON m.room_id=r.room_id LEFT JOIN profile p ON p.user_id=m.user_id
             WHERE r.network=?1 AND r.login_id=?2 AND r.is_dm=1 AND (m.user_id=?3 OR json_extract(p.extra, '$.igid')=?4)",
        ) else {
            return Vec::new();
        };
        st.query_map(rusqlite::params![NET, login, Inbox::user_id(NET, id), id], |r| r.get::<_, String>(0))
            .map(|it| it.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    fn on_presence(&self, v: &Value) {
        let Some(list) = v.get("presenceUpdates").and_then(Value::as_array) else { return };
        for p in list {
            let id = match p.get("userId") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => continue,
            };
            if id.is_empty() || id == "0" {
                continue;
            }
            let status = p.get("presenceStatus").and_then(Value::as_i64);
            let last = p.get("lastActiveTimeSeconds").and_then(Value::as_i64).map(|s| s * 1000).unwrap_or(0);
            if status.is_none() && last == 0 {
                continue;
            }
            for room in self.dm_rooms_of(&id) {
                let was = self.inbox.presence(&room);
                let was_online = was.get("online").and_then(Value::as_bool);
                let was_last = was.get("last_seen").and_then(Value::as_i64).unwrap_or(0);
                if let Some((online, last)) = presence_now(was_online, was_last, status, last) {
                    self.inbox.set_presence(&room, online, last);
                }
            }
        }
    }

    fn on_typing(&self, v: &Value) {
        // {"data":{"xdt_direct_realtime_event":{"event":"patch","data":[{"op","path","value"}]}}}
        let mut ops = Vec::new();
        collect_ops(v, &mut ops);
        for op in ops {
            let path = op.get("path").and_then(Value::as_str).unwrap_or("");
            let Some(rest) = path.strip_prefix("/direct_v2/threads/") else { continue };
            let Some((thread, _)) = rest.split_once("/activity_indicator_id/") else { continue };
            let value = match op.get("value") {
                Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
                Some(o) => o.clone(),
                None => Value::Null,
            };
            let sender = match value.get("sender_id") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => String::new(),
            };
            let status = value.get("activity_status").and_then(|s| s.as_i64().or_else(|| s.as_str().and_then(|x| x.parse().ok()))).unwrap_or(0);
            let ttl = value.get("ttl").and_then(Value::as_i64).unwrap_or(12_000).clamp(3_000, 30_000);
            let Some(room) = self.room_of_thread_id(thread) else {
                log::info!("instagram realtime: typing in a chat not found here (id of {} chars)", thread.len());
                continue;
            };
            if !sender.is_empty() && Some(&sender) == self.me().as_ref() {
                continue;
            }
            let Some(user) = self.typing_user(&room, &sender) else { continue };
            let timeout = if status > 0 { ttl } else { 0 };
            log::info!("instagram realtime: typing status {status}, ttl {ttl} ms, sent {} ms after its own time", now_ms() - value.get("timestamp").and_then(|t| t.as_i64().or_else(|| t.as_str().and_then(|x| x.parse().ok()))).map(|t| if t > 10_000_000_000_000 { t / 1000 } else { t }).unwrap_or(now_ms()));
            self.inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": user, "timeout_ms": timeout, "type": "text" })));
        }
    }

    pub(super) fn room_of_thread_id(&self, thread: &str) -> Option<String> {
        if thread.is_empty() {
            return None;
        }
        let login = self.me().unwrap_or_default();
        let db = self.inbox.db();
        let by_portal = |t: &str| -> Option<String> {
            db.query_row(
                "SELECT room_id FROM room WHERE network=? AND login_id=? AND (portal_id LIKE ? OR portal_id LIKE ?)",
                rusqlite::params![NET, login, format!("%|{t}"), format!("{t}|%")],
                |r| r.get(0),
            )
            .ok()
        };
        // instagram.com names threads by their new ID (thread_fbid, its "threadIgId") in typing
        // events; the chat here is known by its thread_key, kept against that ID.
        by_portal(thread).or_else(|| {
            let key: String = db
                .query_row("SELECT substr(key, 9) FROM setting WHERE key LIKE 'ig.fbid.%' AND value=? LIMIT 1", [thread], |r| r.get(0))
                .ok()?;
            by_portal(&key)
        })
    }

    /// The member typing: found by Instagram ID, else a 1:1 chat's other person (in a group,
    /// someone not known here is never taken for another member).
    fn typing_user(&self, room: &str, sender: &str) -> Option<String> {
        let db = self.inbox.db();
        if !sender.is_empty()
            && let Ok(u) = db.query_row(
                "SELECT m.user_id FROM member m LEFT JOIN profile p ON p.user_id=m.user_id WHERE m.room_id=?1 AND (m.user_id=?2 OR json_extract(p.extra, '$.igid')=?3)",
                rusqlite::params![room, Inbox::user_id(NET, sender), sender],
                |r| r.get::<_, String>(0),
            ) {
                return Some(u);
            }
        let dm = db.query_row("SELECT is_dm FROM room WHERE room_id=?", [room], |r| r.get::<_, bool>(0)).unwrap_or(false);
        if !dm {
            return (!sender.is_empty()).then(|| Inbox::user_id(NET, sender));
        }
        let me = self.lock().session.as_ref().map(|s| Inbox::user_id(NET, &s.me)).unwrap_or_default();
        db.query_row("SELECT user_id FROM member WHERE room_id=?1 AND user_id<>?2 LIMIT 1", rusqlite::params![room, me], |r| r.get(0))
            .ok()
            .or_else(|| (!sender.is_empty()).then(|| Inbox::user_id(NET, sender)))
    }
}

/// Someone's presence after an update, (online, last seen), None when nothing changed. 1 is
/// active now, another status is away; an update with only a last activity leaves whether they
/// are active as it was, and the last time seen never goes back.
fn presence_now(was_online: Option<bool>, was_last: i64, status: Option<i64>, last: i64) -> Option<(bool, i64)> {
    let online = status.map(|s| s == 1).unwrap_or(was_online.unwrap_or(false));
    (was_online != Some(online) || (!online && last > was_last + 60_000)).then_some((online, last.max(was_last)))
}

/// A JSON value's outline for the log: keys, numbers' kinds, no values (no IDs, no names).
fn shape(v: &Value, depth: usize) -> String {
    match v {
        Value::Object(m) if depth < 5 => format!("{{{}}}", m.iter().map(|(k, x)| format!("{k}:{}", shape(x, depth + 1))).collect::<Vec<_>>().join(",")),
        Value::Object(_) => "{…}".into(),
        Value::Array(a) => format!("[{}×{}]", a.len(), a.first().map(|x| shape(x, depth + 1)).unwrap_or_default()),
        Value::String(s) if s.starts_with('{') => format!("json{}", serde_json::from_str::<Value>(s).map(|x| shape(&x, depth + 1)).unwrap_or_default()),
        Value::String(s) => if s.starts_with("/direct_v2/") { s.split('/').filter(|p| !p.bytes().all(|c| c.is_ascii_digit())).collect::<Vec<_>>().join("/") } else { format!("s{}", s.len()) },
        Value::Number(n) => if n.as_i64().is_some_and(|x| x.abs() < 1000) { n.to_string() } else { "n".into() },
        other => other.to_string(),
    }
}

fn collect_ops<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
    match v {
        Value::Object(m) => {
            if m.contains_key("path") && m.contains_key("op") {
                out.push(v);
                return;
            }
            for x in m.values() {
                collect_ops(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| collect_ops(x, out)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_match_the_browser() {
        // First data frame of a stream: "0d 01 00 7f 00 00 00 80 2c 18 78 {…} 00 00".
        let j = "x".repeat(120);
        let f = data(1, 0, None, &j);
        assert_eq!(&f[..11], &[0x0d, 0x01, 0x00, 0x7f, 0x00, 0x00, 0x00, 0x80, 0x2c, 0x18, 0x78]);
        assert_eq!(f.len(), 133);
        // The next ones: "0d 02 00 .. .. .. 02 80 3c 16 02 18 4f".
        let f = data(2, 2, Some(1), &"y".repeat(79));
        assert_eq!(&f[6..13], &[0x02, 0x80, 0x3c, 0x16, 0x02, 0x18, 0x4f]);
        let body = [0x5c, 0x29, 0x1c, 0x4c, 0x7b, b'{', b'"', b'a', b'"', b':', b'1', b'}', 0, 0];
        assert_eq!(json_in(&body).unwrap()["a"], 1);
    }

    #[test]
    fn a_last_activity_alone_does_not_put_someone_away() {
        assert_eq!(presence_now(Some(true), 5, None, 900_000), None);
        assert_eq!(presence_now(Some(true), 5, Some(0), 900_000), Some((false, 900_000)));
        assert_eq!(presence_now(Some(false), 900_000, Some(1), 0), Some((true, 900_000)));
        assert_eq!(presence_now(None, 0, None, 900_000), Some((false, 900_000)));
        assert_eq!(presence_now(Some(false), 900_000, Some(0), 100), None);
    }

    #[test]
    fn typing_ops_are_found() {
        let v = json!({"data":{"xdt_direct_realtime_event":{"event":"patch","data":[{"op":"add","path":"/direct_v2/threads/123/activity_indicator_id/9","value":"{\"sender_id\":\"5\",\"activity_status\":1,\"ttl\":12000}"}]}}});
        let mut ops = Vec::new();
        collect_ops(&v, &mut ops);
        assert_eq!(ops.len(), 1);
    }
}
