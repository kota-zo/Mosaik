//! Direct messages as they happen, on instagram.com's own sync socket
//! (`gateway.instagram.com/ws/lightspeed`), instead of reading the inbox again every few seconds.
//!
//! instagram.com opens that socket with its messaging FBID and the device ID of its inbox query
//! (`device_id_for_iris_subscription`), opens one stream (parameters `{}`) and sends a JSON
//! "subscribe" naming database 223 and the sequence number the inbox gave
//! (`iris_inactive_subscription_uq_seq_id`). Each answer is JSON `{request_id, payload}` whose
//! payload (base64) is a protobuf list of operations:
//!
//! - 1 subscribed (group, subscribed seq, latest seq);
//! - 2 resnapshot: the sequence is too old, the inbox must be read again;
//! - 3 delta: JSON `[{data: {slide_delta_processor: [{__typename, uq_seq_id, thread_fbid, …}]}}]`;
//! - 4 nothing; 5 failure.
//!
//! A delta names its thread: that thread is read again at once (the same read as the inbox
//! poll, so new messages, reactions, edits and unsent messages come as they do now). A thread
//! not known here, a resnapshot or a failure brings a read of the inbox. While the socket is
//! subscribed, the inbox is still read now and then, as a fallback.

use std::collections::BTreeSet;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_websockets::Message as WsMessage;

use super::manage::raw_data;
use super::rt::{T_ACK, T_DATA, T_OPEN, T_PING, T_PONG, frame, json_in};
use super::{Ig, R, err};
use crate::inbox::now_ms;

/// The GraphQL query the socket runs to build its deltas, as instagram.com names it
/// (captured 25 Nov 2026).
const DELTA_DOC: &str = "29410918118524512";
const APP_ID: &str = crate::client_id::IG_WEB_APP_ID;

/// One operation of the socket's answer.
#[derive(Debug, PartialEq)]
pub(super) enum Op {
    Subscribed { subscribed: i64, latest: i64 },
    Resnapshot(String),
    Delta(String),
    Noop,
    Failure(String),
}

// ---- Protobuf, read by hand (the few fields used) ----

fn read_varint(b: &[u8], at: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..64).step_by(7) {
        let c = *b.get(*at)?;
        *at += 1;
        v |= u64::from(c & 0x7f) << shift;
        if c & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// The fields of a message: (number, varint value or bytes).
fn fields(b: &[u8]) -> Option<Vec<(u64, Result<u64, &[u8]>)>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < b.len() {
        let key = read_varint(b, &mut at)?;
        let (num, wire) = (key >> 3, key & 7);
        match wire {
            0 => out.push((num, Ok(read_varint(b, &mut at)?))),
            1 => {
                at += 8;
                out.push((num, Ok(0)));
            }
            2 => {
                let n = read_varint(b, &mut at)? as usize;
                let end = at.checked_add(n).filter(|e| *e <= b.len())?;
                out.push((num, Err(&b[at..end])));
                at = end;
            }
            5 => {
                at += 4;
                out.push((num, Ok(0)));
            }
            _ => return None,
        }
    }
    (at <= b.len()).then_some(out)
}

fn text_of(f: &[(u64, Result<u64, &[u8]>)], num: u64) -> String {
    f.iter().find(|(n, _)| *n == num).and_then(|(_, v)| v.err()).map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
}

fn int_of(f: &[(u64, Result<u64, &[u8]>)], num: u64) -> i64 {
    f.iter().find(|(n, _)| *n == num).and_then(|(_, v)| v.ok()).unwrap_or(0) as i64
}

/// The operations of an answer's payload (`LSResponse`: field 2 repeated `Operation`).
pub(super) fn operations(payload: &[u8]) -> Vec<Op> {
    let Some(top) = fields(payload) else { return Vec::new() };
    let mut out = Vec::new();
    for (num, v) in top {
        let (2, Err(op)) = (num, v) else { continue };
        let Some(op) = fields(op) else { continue };
        for (kind, body) in op {
            let Err(body) = body else { continue };
            let f = fields(body).unwrap_or_default();
            out.push(match kind {
                1 => Op::Subscribed { subscribed: int_of(&f, 2), latest: int_of(&f, 3) },
                2 => Op::Resnapshot(text_of(&f, 2)),
                3 => Op::Delta(text_of(&f, 2)),
                4 => Op::Noop,
                5 => Op::Failure(text_of(&f, 2)),
                _ => continue,
            });
        }
    }
    out
}

/// The subscribe message instagram.com sends first.
pub(super) fn subscribe_payload(device: &str, seq: i64, snapshot_ms: i64, failures: u32) -> String {
    let sync = json!({ "user_agent": "WMI Web", "snapshot_at_ms": snapshot_ms, "prevalidated_graphql_doc_id": DELTA_DOC }).to_string();
    let cursor = json!({ "seq_id": seq }).to_string();
    let query = json!({
        "database": 223, "epoch_id": 0, "failure_count": failures, "last_applied_cursor": cursor,
        "sync_params": sync, "version": -3,
    })
    .to_string();
    json!({ "app_id": APP_ID, "device_id": device, "payload": query, "request_id": 4 + failures, "type": 2 }).to_string()
}

/// Each delta of a delta operation: (type name, thread_fbid, uq_seq_id).
pub(super) fn deltas(text: &str) -> Vec<(String, String, i64)> {
    let s = |d: &Value, k: &str| d.get(k).map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).unwrap_or_default();
    // The same envelope as the read and state deltas (read_sync.rs), a delta alone included.
    super::read_sync::delta_items(text)
        .iter()
        .map(|d| (s(&d, "__typename"), s(&d, "thread_fbid").trim_matches('"').to_string(), s(&d, "uq_seq_id").parse().unwrap_or(0)))
        .collect()
}

/// How long a gateway socket may stay silent (its pongs included) before it counts as dead.
const SILENCE: Duration = Duration::from_secs(90);

impl Ig {
    /// Keeps the sync socket open while the account is connected; reconnects after a drop.
    pub(crate) async fn live_sync(&self) {
        // The lab's way to measure the inbox polling alone (examples/ig_manage_check.rs).
        if std::env::var_os("MOSAIK_IG_NO_LIVE").is_some() {
            return;
        }
        let mut wait = 5u64;
        let mut failures = 0u32;
        let mut net = self.net_watch();
        loop {
            if self.lock().session.is_none() {
                self.lock().live = false;
                return;
            }
            let started = now_ms();
            // The phone changed networks: this socket may be dead without knowing it.
            let (r, moved) = tokio::select! {
                r = self.live_sync_once(failures) => (r, false),
                _ = net.changed() => (Err(err("the phone changed networks")), true),
            };
            match r {
                Ok(()) => log::info!("instagram sync socket: closed"),
                Err(e) => log::warn!("instagram sync socket: {e}"),
            }
            self.lock().live = false;
            let lasted = moved || now_ms() - started > 120_000;
            failures = if lasted { 0 } else { (failures + 1).min(20) };
            wait = if lasted { 5 } else { (wait * 2).min(600) };
            let pause = if moved { Duration::from_secs(1) } else { crate::client_id::jitter(Duration::from_secs(wait), 0.2) };
            if crate::client_id::wait_or_network(&mut net, pause).await {
                (wait, failures) = (5, 0);
            }
        }
    }

    async fn live_sync_once(&self, failures: u32) -> R<()> {
        // The sequence number of a fresh inbox read (what came before it is read already).
        let (seq, at) = {
            let mut i = self.lock();
            let (seq, at) = i.iris_seq;
            i.iris_seq = (0, 0);
            (seq, at)
        };
        let (seq, at) = if seq > 0 {
            (seq, at)
        } else {
            self.poll_once().await?;
            let s = self.lock().iris_seq;
            if s.0 <= 0 {
                return Err(err("the inbox gave no sequence number"));
            }
            s
        };
        let (actor, device) = {
            let i = self.lock();
            let s = i.session.as_ref().ok_or_else(|| err("not connected"))?;
            (s.actor.clone(), s.device.clone())
        };
        if actor.is_empty() {
            return Err(err("no messaging ID for the sync socket"));
        }
        let mut ws = self.connect_dgw("lightspeed", &actor, &device, "").await?;
        ws.send(WsMessage::binary(frame(T_OPEN, 0, b"{}"))).await.map_err(err)?;
        let sub = subscribe_payload(&device, seq, at, failures);
        ws.send(WsMessage::binary(raw_data(0, Some(0), sub.as_bytes()))).await.map_err(err)?;
        let mut seq = seq;
        let mut ping = tokio::time::interval(Duration::from_secs(25));
        ping.tick().await;
        // Nothing received (not even a pong) for this long: the socket is dead. Checked on
        // each ping, since a read timeout restarted by every ping would never fire.
        let mut last_rx = tokio::time::Instant::now();
        loop {
            tokio::select! {
                _ = ping.tick() => {
                    if self.lock().session.is_none() {
                        let _ = ws.close().await;
                        return Ok(());
                    }
                    if last_rx.elapsed() > SILENCE {
                        return Err(err("no answer from the gateway"));
                    }
                    ws.send(WsMessage::binary(vec![T_PING])).await.map_err(err)?;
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
                    let mut at = 0usize;
                    while at < buf.len() {
                        let kind = buf[at];
                        if kind == T_PING || kind == T_PONG {
                            if kind == T_PING {
                                ws.send(WsMessage::binary(vec![T_PONG])).await.map_err(err)?;
                            }
                            at += 1;
                            continue;
                        }
                        if buf.len() < at + 6 {
                            break;
                        }
                        let stream = u16::from_le_bytes([buf[at + 1], buf[at + 2]]);
                        let len = buf[at + 3] as usize | (buf[at + 4] as usize) << 8 | (buf[at + 5] as usize) << 16;
                        let end = (at + 6 + len).min(buf.len());
                        let body = &buf[at + 6..end];
                        at = end;
                        match kind {
                            T_OPEN => {
                                let v = json_in(body).unwrap_or(Value::Null);
                                if v["code"].as_i64() != Some(200) {
                                    return Err(err(format!("stream refused ({})", v["code"])));
                                }
                            }
                            T_DATA if body.len() >= 2 => {
                                if body[1] & 0x80 != 0 {
                                    ws.send(WsMessage::binary(frame(T_ACK, stream, &[body[0], body[1] & 0x7f]))).await.map_err(err)?;
                                }
                                let Some(v) = json_in(&body[2..]) else { continue };
                                let Some(p) = v.get("payload").and_then(Value::as_str) else { continue };
                                use base64::Engine as _;
                                let Ok(p) = base64::engine::general_purpose::STANDARD.decode(p) else { continue };
                                self.on_sync_ops(operations(&p), &mut seq).await?;
                            }
                            T_ACK => {}
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    async fn on_sync_ops(&self, ops: Vec<Op>, seq: &mut i64) -> R<()> {
        let mut threads = BTreeSet::new();
        let mut unknown = false;
        for op in ops {
            match op {
                Op::Subscribed { subscribed, latest } => {
                    log::info!("instagram sync socket: subscribed ({} behind)", (latest - subscribed).max(0));
                    self.lock().live = true;
                    if latest > subscribed {
                        unknown = true;
                    }
                }
                Op::Delta(text) => {
                    // Muted or pinned on another device: at once (chat_state.rs).
                    self.apply_state_deltas(&text);
                    // Read on another device, someone's "Seen", "Mark as unread": at once.
                    let mut reads = BTreeSet::new();
                    for (thread, what) in super::read_sync::read_deltas(&text) {
                        if let Some(room) = self.room_of_thread_id(&thread) {
                            self.apply_read_delta(&room, what);
                        }
                        reads.insert(thread);
                    }
                    for (kind, thread, uq) in deltas(&text) {
                        *seq = (*seq).max(uq);
                        log::info!("instagram sync socket: {kind}");
                        if thread.is_empty() || thread == "null" {
                            continue;
                        }
                        // A read, a mute or a pin alone changes no message: a known thread isn't
                        // read again for it (it was applied above). One of a thread not known
                        // here could not be applied: the inbox is read again for it.
                        let state_only = (reads.contains(&thread) && matches!(kind.as_str(), "SlideUQPPMarkRead" | "SlideUQPPReadReceipt" | "SlideUQPPIGMarkThreadUnread"))
                            || matches!(kind.as_str(), "SlideUQPPChangeMuteSettings" | "SlideUQPPPinnedThread");
                        match self.room_of_thread_id(&thread) {
                            Some(_) if state_only => {}
                            Some(room) => {
                                threads.insert(room);
                            }
                            None => unknown = true,
                        }
                    }
                }
                Op::Noop => {}
                Op::Resnapshot(m) => return Err(err(format!("resnapshot asked: {m}"))),
                Op::Failure(m) => return Err(err(format!("sync failure: {m}"))),
            }
        }
        // The chats are read one after the other, a little apart, as the inbox read does: a
        // socket that replays a backlog doesn't turn into a burst of thread reads.
        let reads: Vec<(String, String)> = threads
            .into_iter()
            .filter_map(|room| {
                let (_, _, portal) = self.inbox.portal(&room)?;
                Some((room, portal.split('|').next().unwrap_or(&portal).to_string()))
            })
            .collect();
        if !reads.is_empty() {
            let me = self.clone();
            tokio::spawn(async move {
                for (n, (room, key)) in reads.into_iter().enumerate() {
                    if n > 0 {
                        tokio::time::sleep(crate::client_id::jitter(std::time::Duration::from_millis(375), 0.3)).await;
                    }
                    if let Err(e) = me.fetch_thread(&room, &key, 20).await {
                        log::warn!("instagram sync socket: thread read: {e}");
                    }
                }
            });
        }
        // One inbox read for all the batches that name a chat not known yet, a second apart.
        if unknown && !std::mem::replace(&mut self.lock().poll_queued, true) {
            let me = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(crate::client_id::jitter(std::time::Duration::from_secs(1), 0.3)).await;
                me.lock().poll_queued = false;
                if let Err(e) = me.poll_once().await {
                    log::warn!("instagram sync socket: inbox read: {e}");
                }
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscribe_answer_is_read() {
        // {"request_id":4,"payload":"CgIGABILCgkI3wEQ01wY01waAA=="} as the gateway answers it.
        use base64::Engine as _;
        let p = base64::engine::general_purpose::STANDARD.decode("CgIGABILCgkI3wEQ01wY01waAA==").unwrap();
        assert_eq!(operations(&p), vec![Op::Subscribed { subscribed: 11859, latest: 11859 }]);
    }

    #[test]
    fn delta_operation_is_read() {
        let text = r#"[{"data":{"slide_delta_processor":[{"__typename":"SlideUQPPNewMessage","uq_seq_id":"12","thread_fbid":"340282366841710301244276017723107508377"}]}}]"#;
        let mut delta = vec![0x08, 0x01, 0x12];
        crate::ig::rt::varint(text.len() as u64, &mut delta);
        delta.extend_from_slice(text.as_bytes());
        let mut op = vec![0x1a];
        crate::ig::rt::varint(delta.len() as u64, &mut op);
        op.extend_from_slice(&delta);
        let mut resp = vec![0x12];
        crate::ig::rt::varint(op.len() as u64, &mut resp);
        resp.extend_from_slice(&op);
        let ops = operations(&resp);
        let Op::Delta(t) = &ops[0] else { panic!("{ops:?}") };
        assert_eq!(deltas(t), vec![("SlideUQPPNewMessage".to_string(), "340282366841710301244276017723107508377".to_string(), 12)]);
    }

    #[test]
    fn subscribe_matches_the_browser() {
        let s: Value = serde_json::from_str(&subscribe_payload("dev", 11859, 1795591104431, 0)).unwrap();
        assert_eq!(s["request_id"], 4);
        assert_eq!(s["type"], 2);
        let q: Value = serde_json::from_str(s["payload"].as_str().unwrap()).unwrap();
        assert_eq!(q["database"], 223);
        assert_eq!(q["last_applied_cursor"], "{\"seq_id\":11859}");
        assert_eq!(q["version"], -3);
    }
}
