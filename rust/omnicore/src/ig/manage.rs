//! Chats on Instagram as instagram.com manages them: typing sent, groups (create, rename,
//! people in and out, leave), blocking, deleting a conversation.
//!
//! Typing goes out on the gateway's "mqttbypass" socket (`/ws/mqttbypass`), the way the web
//! client publishes to Instagram's MQTT topics without an MQTT connection: one stream, opened
//! with a Thrift `ConnectRequest`, then one Thrift `PublishRequest` per typing change on the
//! topic `/ig_send_message`, carrying `{"action":"indicate_activity", …}`. The socket is opened
//! on the first typing change and closed after a few idle minutes.
//!
//! The rest are the web client's GraphQL mutations; they take the thread's new ID
//! (thread_fbid) and people's Instagram IDs.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_websockets::Message as WsMessage;

use super::rt::{T_ACK, T_DATA, T_OPEN, T_PING, T_PONG, frame, varint};
use super::{Ig, R, err};
use crate::instagram::{offline_id, uuid4};

pub const DOC_RENAME: (&str, &str) = ("IGDEditThreadNameDialogOffMsysMutation", "26508340268868683");
pub const DOC_ADD_USERS: (&str, &str) = ("IGDAddParticipantSubmitBarMutation", "27335198219492328");
pub const DOC_REMOVE_USER: (&str, &str) = ("IGDRemoveFromGroupDialogItemOffMsysMutation", "27974649738797533");
pub const DOC_LEAVE: (&str, &str) = ("useIGDLeaveChatMutation", "27243106098639056");
pub const DOC_CREATE_GROUP: (&str, &str) = ("useCreateOpenGroupThreadOffMsysMutation", "27529949946640544");
/// Blocking as a profile's "Block" does it (captured 2 Dec 2026 between the lab accounts): the
/// direct thread's own block dialog answers without blocking anyone for a web session.
pub const DOC_BLOCK: (&str, &str) = ("usePolarisBlockManyMutation", "39783737511270529");
pub const DOC_UNBLOCK: (&str, &str) = ("usePolarisUnblockMutation", "29921044084168153");
/// Who liked a comment: the website's older GraphQL endpoint (a GET on /graphql/query), as its
/// comment likes dialog reads it (captured 30 Nov 2026).
pub const DOC_COMMENT_LIKERS: &str = "17953756669066153";

/// The MQTT topic the web client publishes typing to.
const TYPING_TOPIC: &str = "/ig_send_message";
/// How long the typing socket stays open with nothing to send.
const TYPING_IDLE: Duration = Duration::from_secs(240);

// ---- Thrift compact, the few shapes the mqttbypass socket takes ----

fn t_string(field_delta: u8, s: &[u8], out: &mut Vec<u8>) {
    out.push((field_delta << 4) | 8);
    varint(s.len() as u64, out);
    out.extend_from_slice(s);
}

/// `RequestPayload { 1: ConnectRequest }` with the device ID and no topics, as the web sends it
/// (every required field present, the numbers 0 and the other strings empty).
pub(super) fn connect_request(device: &str) -> Vec<u8> {
    let mut b = vec![0x1c]; // field 1, struct
    b.extend_from_slice(&[0x16, 0x00]); // 1: sessionId = 0
    b.extend_from_slice(&[0x16, 0x00]); // 2: clientCapabilities = 0
    t_string(1, b"", &mut b); // 3: userAgent
    t_string(1, device.as_bytes(), &mut b); // 4: deviceId
    t_string(1, b"", &mut b); // 5: familyDeviceId
    b.extend_from_slice(&[0x1c, 0x19, 0x08, 0x00]); // 6: subscription { 1: topics = [] }
    b.push(0x00); // end of ConnectRequest
    b.push(0x00); // end of the union
    b
}

/// `RequestPayload { 2: PublishRequest { payload, mqttTopic } }`.
pub(super) fn publish_request(payload: &[u8], topic: &str) -> Vec<u8> {
    let mut b = vec![0x2c]; // field 2, struct
    t_string(1, payload, &mut b);
    t_string(1, topic.as_bytes(), &mut b);
    b.push(0x00);
    b.push(0x00);
    b
}

/// The JSON of a typing change in a thread (its thread_fbid).
pub(super) fn typing_payload(thread: &str, on: bool) -> String {
    // Key order as the web client writes it.
    format!(
        "{{\"action\":\"indicate_activity\",\"activity_status\":{},\"client_context\":\"\",\"thread_id\":{}}}",
        if on { 1 } else { 0 },
        Value::String(thread.to_string())
    )
}

/// A data frame on [stream] with raw [payload]; [ack]: the seq to be acknowledged, if any.
pub(super) fn raw_data(stream: u16, ack: Option<u16>, payload: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(payload.len() + 2);
    match ack {
        Some(seq) => b.extend_from_slice(&[seq as u8, ((seq >> 8) as u8 & 0x7f) | 0x80]),
        None => b.extend_from_slice(&[0, 0]),
    }
    b.extend_from_slice(payload);
    frame(T_DATA, stream, &b)
}

/// Whether a block or unblock answer says the account is blocked now (None: not said).
pub(super) fn blocking_of(v: &Value, igid: &str) -> Option<bool> {
    let status = match v.get("xdt_block_many").and_then(Value::as_array) {
        Some(all) => all.iter().find(|x| x["id"].as_str() == Some(igid)).map(|x| &x["friendship_status"]),
        None => v.pointer("/xdt_unblock/friendship_status"),
    };
    status.and_then(|s| s.get("blocking")).and_then(Value::as_bool)
}

/// The people of a comment likers answer, in the shape of a post's likers, and the next cursor.
pub(super) fn comment_likers_page(v: &Value) -> (Vec<Value>, String) {
    let c = v.pointer("/comment/edge_liked_by").unwrap_or(&Value::Null);
    let s = |n: &Value, k: &str| n.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let people = c
        .get("edges")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| e.get("node"))
        .map(|n| {
            json!({
                "id": s(n, "id"), "username": s(n, "username"), "name": s(n, "full_name"), "pic": s(n, "profile_pic_url"),
                "verified": n.get("is_verified").and_then(Value::as_bool).unwrap_or(false),
                "following": n.get("followed_by_viewer").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect();
    let next = if c.pointer("/page_info/has_next_page").and_then(Value::as_bool) == Some(true) {
        c.pointer("/page_info/end_cursor").and_then(Value::as_str).unwrap_or("").to_string()
    } else {
        String::new()
    };
    (people, next)
}

impl Ig {
    // ---- Comment likers ----

    /// A GET on the website's /graphql/query (its older queries, by doc ID).
    pub(crate) async fn graphql_get(&self, doc_id: &str, variables: Value) -> R<Value> {
        let s = self.session()?;
        let rb = self.api_request(
            &s,
            self.http
                .get("https://www.instagram.com/graphql/query/")
                .query(&[("doc_id", doc_id.to_string()), ("variables", variables.to_string())]),
        );
        let resp = rb.send().await.map_err(err)?;
        let v = self.api_answer(resp).await?;
        if v.get("status").and_then(Value::as_str) == Some("fail") {
            return Err(err(format!("Instagram: {}", v.get("message").and_then(Value::as_str).unwrap_or("the query failed"))));
        }
        Ok(v.get("data").cloned().unwrap_or(v))
    }

    /// Who liked a comment, a page at a time: (people, next page's cursor or "").
    pub async fn comment_likers(&self, comment_id: &str, after: &str) -> R<(Vec<Value>, String)> {
        // Logged in as the app: its own list, given in one page.
        if let Some(n) = self.native_api() {
            return Ok((n.comment_likers(comment_id).await?, String::new()));
        }
        let mut vars = json!({ "comment_id": comment_id, "first": 48 });
        if !after.is_empty() {
            vars["after"] = json!(after);
        }
        let v = self.graphql_get(DOC_COMMENT_LIKERS, vars).await?;
        Ok(comment_likers_page(&v))
    }

    // ---- Typing ----

    /// Tells the thread's people that the user is typing (or stopped).
    pub async fn typing(&self, portal: &str, on: bool) -> R<()> {
        if self.native_mode() {
            return self.native_typing(portal, on).await;
        }
        let thread = self.thread_fbid(portal);
        let publish = publish_request(typing_payload(&thread, on).as_bytes(), TYPING_TOPIC);
        let tx = self.lock().typing_tx.clone().filter(|t| !t.is_closed());
        let tx = match tx {
            Some(t) => t,
            None => {
                let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
                let (ready_tx, ready_rx) = tokio::sync::oneshot::channel::<R<()>>();
                self.lock().typing_tx = Some(tx.clone());
                let me = self.clone();
                tokio::spawn(async move {
                    let r = me.typing_socket(rx, ready_tx).await;
                    if let Err(e) = r {
                        log::info!("instagram typing socket: {e}");
                    }
                    me.lock().typing_tx = None;
                });
                match tokio::time::timeout(Duration::from_secs(8), ready_rx).await {
                    Ok(Ok(Ok(()))) => {}
                    Ok(Ok(Err(e))) => return Err(e),
                    _ => return Err(err("the typing socket did not open")),
                }
                tx
            }
        };
        tx.send(publish).map_err(|_| err("the typing socket closed"))
    }

    /// The mqttbypass socket: opened, then each payload from [rx] sent on its stream; closed
    /// when idle or when the account disconnects.
    async fn typing_socket(&self, mut rx: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>, ready: tokio::sync::oneshot::Sender<R<()>>) -> R<()> {
        let (user, device) = {
            let i = self.lock();
            let s = i.session.as_ref().ok_or_else(|| err("not connected"))?;
            (s.user_id.clone(), s.device.clone())
        };
        let opened = async {
            let mut ws = self.connect_dgw("mqttbypass", &user, &device, &format!("&x-dgw-loggingid={}", uuid4())).await?;
            ws.send(WsMessage::binary(frame(T_OPEN, 0, b"{}"))).await.map_err(err)?;
            ws.send(WsMessage::binary(raw_data(0, Some(0), &connect_request(&device)))).await.map_err(err)?;
            // Wait for the stream to be accepted ({"code":200}).
            let until = tokio::time::Instant::now() + Duration::from_secs(6);
            loop {
                let msg = tokio::time::timeout_at(until, ws.next()).await.map_err(|_| err("no answer"))?.ok_or_else(|| err("closed"))?.map_err(err)?;
                if !msg.is_binary() {
                    continue;
                }
                let p: &[u8] = &msg.as_payload()[..];
                if p.first() == Some(&T_OPEN) {
                    let v = super::rt::json_in(&p[6.min(p.len())..]).unwrap_or(Value::Null);
                    if v["code"].as_i64() == Some(200) {
                        return Ok(ws);
                    }
                    return Err(err(format!("stream refused ({})", v["code"])));
                }
            }
        }
        .await;
        let mut ws = match opened {
            Ok(ws) => {
                let _ = ready.send(Ok(()));
                ws
            }
            Err(e) => {
                let _ = ready.send(Err(err(format!("typing socket: {e}"))));
                return Err(e);
            }
        };
        log::info!("instagram typing socket: open");
        let mut ping = tokio::time::interval(Duration::from_secs(25));
        ping.tick().await;
        let mut last = tokio::time::Instant::now();
        loop {
            tokio::select! {
                out = rx.recv() => {
                    let Some(payload) = out else { break };
                    ws.send(WsMessage::binary(raw_data(0, None, &payload))).await.map_err(err)?;
                    last = tokio::time::Instant::now();
                }
                _ = ping.tick() => {
                    if self.lock().session.is_none() || last.elapsed() > TYPING_IDLE {
                        break;
                    }
                    ws.send(WsMessage::binary(vec![T_PING])).await.map_err(err)?;
                }
                msg = ws.next() => {
                    let Some(msg) = msg else { break };
                    let msg = msg.map_err(err)?;
                    if msg.is_close() {
                        break;
                    }
                    let p: &[u8] = &msg.as_payload()[..];
                    match p.first() {
                        Some(&T_PING) => ws.send(WsMessage::binary(vec![T_PONG])).await.map_err(err)?,
                        Some(&T_DATA) if p.len() >= 8 && p[7] & 0x80 != 0 => {
                            let ack = frame(T_ACK, u16::from_le_bytes([p[1], p[2]]), &[p[6], p[7] & 0x7f]);
                            ws.send(WsMessage::binary(ack)).await.map_err(err)?;
                        }
                        _ => {}
                    }
                }
            }
        }
        self.lock().typing_tx = None;
        let _ = ws.close().await;
        log::info!("instagram typing socket: closed");
        Ok(())
    }

    // ---- Groups ----

    /// Renames a group.
    pub async fn rename_thread(&self, portal: &str, title: &str) -> R<()> {
        if let Some(n) = self.native_api() {
            return n.update_title(Self::thread_long(portal), title).await;
        }
        self.graphql(DOC_RENAME, json!({ "thread_fbid": self.thread_fbid(portal), "new_title": title })).await.map(|_| ())
    }

    /// Adds people (their Instagram IDs) to a group.
    pub async fn add_users(&self, portal: &str, igids: &[String]) -> R<()> {
        if let Some(n) = self.native_api() {
            return n.add_users(Self::thread_long(portal), igids).await;
        }
        self.graphql(
            DOC_ADD_USERS,
            json!({
                "thread_fbid": self.thread_fbid(portal), "user_igids": igids,
                "__relay_internal__pv__IGDPinnedThreadsRenderEnabledGKrelayprovider": true,
                "__relay_internal__pv__IGDMaxUnreadMessagesCountrelayprovider": 5,
                "__relay_internal__pv__IGDThreadListActionsEnabledGKrelayprovider": true,
            }),
        )
        .await
        .map(|_| ())
    }

    /// Removes someone (their Instagram ID) from a group.
    pub async fn remove_user(&self, portal: &str, igid: &str) -> R<()> {
        if let Some(n) = self.native_api() {
            return n.remove_user(Self::thread_long(portal), igid).await;
        }
        self.graphql(DOC_REMOVE_USER, json!({ "thread_fbid": self.thread_fbid(portal), "user_igid": igid })).await.map(|_| ())
    }

    /// Leaves a group.
    pub async fn leave_thread(&self, portal: &str) -> R<()> {
        if let Some(n) = self.native_api() {
            return n.leave_thread(Self::thread_long(portal)).await;
        }
        let v = self.graphql(DOC_LEAVE, json!({ "thread_fbid": self.thread_fbid(portal) })).await?;
        if v.get("xig_ig_direct_leave_thread").is_none_or(Value::is_null) {
            return Err(err("Instagram did not take you out of the group"));
        }
        Ok(())
    }

    /// Deletes the conversation from the account (Instagram's "Delete chat": hidden until a new
    /// message comes).
    pub async fn hide_thread(&self, portal: &str) -> R<()> {
        if let Some(n) = self.native_api() {
            return n.hide_thread(Self::thread_long(portal)).await;
        }
        self.graphql(super::DOC_DELETE_THREAD, json!({ "thread_fbid": self.thread_fbid(portal), "should_move_future_requests_to_spam": false }))
            .await
            .map(|_| ())
    }

    /// Creates a group with people (their messaging IDs, as chats list them) and gives it
    /// [title] when there is one. Returns the new thread's ID (its thread_fbid).
    pub async fn create_group(&self, fbids: &[String], title: &str) -> R<String> {
        let v = self
            .graphql(DOC_CREATE_GROUP, json!({ "recipient_eimu_fbids": fbids, "offline_threading_id": offline_id(), "entry_point": null }))
            .await?;
        let t = v.get("xig_ig_direct_create_thread").cloned().unwrap_or(Value::Null);
        let id = t
            .pointer("/as_ig_direct_thread/thread_fbid")
            .or_else(|| t.get("id"))
            .and_then(|x| x.as_str().map(String::from).or_else(|| x.as_i64().map(|n| n.to_string())))
            .filter(|s| !s.is_empty())
            .ok_or_else(|| err("Instagram did not create the group"))?;
        if !title.trim().is_empty() {
            if let Err(e) = self.graphql(DOC_RENAME, json!({ "thread_fbid": id, "new_title": title.trim() })).await {
                log::warn!("instagram new group: not renamed: {e}");
            }
        }
        Ok(id)
    }

    /// Creates a group on the app's API with people (their Instagram IDs), named [title] when
    /// there is one, and returns its chat here (made from the creation's answer, which carries
    /// the thread's ids and people).
    pub async fn native_create_group(&self, igids: &[String], title: &str) -> R<String> {
        let n = self.native_api().ok_or_else(|| err("Instagram is not connected"))?;
        let t = n.create_group(igids, title).await?;
        if !t.is_group {
            return Err(err("Instagram gave back a 1:1 chat, not a group"));
        }
        self.store_native_thread(&t, false).ok_or_else(|| err("Instagram did not create the group"))
    }

    /// The chat of a thread just created (its thread_fbid), once the inbox lists it.
    pub async fn room_of_new_thread(&self, thread: &str) -> R<String> {
        for _ in 0..4 {
            // The group exists: a failed read of the inbox is only tried again.
            if let Err(e) = self.poll_once().await {
                log::warn!("instagram new group: inbox not read: {e}");
            }
            if let Some(room) = self.room_of_thread_id(thread) {
                return Ok(room);
            }
            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
        Err(err("The group is created. It will show in your chats in a moment."))
    }

    // ---- Blocking ----

    /// Blocks or unblocks an account (its Instagram ID).
    pub async fn set_blocked(&self, igid: &str, block: bool) -> R<()> {
        // As the app: `friendships/block|unblock/{pk}/` (ig/native/profile.rs).
        if let Some(n) = self.native_api() {
            let f = n.set_blocked(igid, block).await?;
            let mut now = f.get("blocking").and_then(Value::as_bool);
            if now.is_none() {
                // The answer doesn't say: read as it is now.
                now = n.friendship(igid).await.ok().and_then(|f| f.get("blocking").and_then(Value::as_bool));
            }
            if now != Some(block) {
                return Err(err(if block { "Instagram did not block this account" } else { "Instagram did not unblock this account" }));
            }
            return Ok(());
        }
        let (doc, vars) = if block {
            (DOC_BLOCK, json!({ "is_auto_block_enabled": null, "surface": null, "target_user_ids": [igid] }))
        } else {
            (DOC_UNBLOCK, json!({ "target_user_id": igid }))
        };
        let (v, errors) = self.graphql_full_at(doc, vars, "/graphql/query", "/").await?;
        if blocking_of(&v, igid) != Some(block) {
            let what = if block { "Instagram did not block this account" } else { "Instagram did not unblock this account" };
            return Err(err(if errors.is_empty() { what.to_string() } else { format!("{what} ({errors})") }));
        }
        Ok(())
    }

    /// The Instagram ID of the other person of a 1:1 chat (kept with their profile).
    pub(crate) fn dm_igid(&self, room: &str) -> Option<String> {
        // The account's own ID: the web session's, else the one saved (an account run as the
        // app has no web session; its chats name their people by pk).
        let me = self.session().ok().map(|s| s.me).or_else(|| self.me()).map(|me| crate::inbox::Inbox::user_id(super::NET, &me)).unwrap_or_default();
        self.inbox
            .db()
            .query_row(
                "SELECT json_extract(p.extra, '$.igid') FROM member m JOIN profile p ON p.user_id=m.user_id WHERE m.room_id=?1 AND m.user_id<>?2 AND json_extract(p.extra, '$.igid')<>'' LIMIT 1",
                rusqlite::params![room, me],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
            .filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thrift_payloads() {
        let c = connect_request("dev");
        assert_eq!(c, vec![0x1c, 0x16, 0, 0x16, 0, 0x18, 0, 0x18, 3, b'd', b'e', b'v', 0x18, 0, 0x1c, 0x19, 0x08, 0, 0, 0]);
        let p = publish_request(b"{}", "/t");
        assert_eq!(p, vec![0x2c, 0x18, 2, b'{', b'}', 0x18, 2, b'/', b't', 0, 0]);
        assert_eq!(typing_payload("42", true), r#"{"action":"indicate_activity","activity_status":1,"client_context":"","thread_id":"42"}"#);
        let f = raw_data(0, Some(0), b"x");
        assert_eq!(f, vec![T_DATA, 0, 0, 3, 0, 0, 0, 0x80, b'x']);
        let f = raw_data(0, None, b"x");
        assert_eq!(&f[6..8], &[0, 0]);
    }

    #[test]
    fn block_answers_are_read() {
        // As usePolarisBlockManyMutation and usePolarisUnblockMutation answer.
        let b = json!({"xdt_block_many": [{"friendship_status": {"blocking": true}, "id": "5"}]});
        assert_eq!(blocking_of(&b, "5"), Some(true));
        assert_eq!(blocking_of(&b, "6"), None);
        let u = json!({"xdt_unblock": {"friendship_status": {"blocking": false}, "id": "5"}});
        assert_eq!(blocking_of(&u, "5"), Some(false));
        assert_eq!(blocking_of(&json!({"xdt_unblock": null}), "5"), None);
    }

    #[test]
    fn comment_likers_are_read() {
        let v = json!({"comment": {"id": "1", "edge_liked_by": {"count": 2, "page_info": {"has_next_page": true, "end_cursor": "QV"},
            "edges": [{"node": {"id": "9", "username": "u", "full_name": "U", "profile_pic_url": "p", "is_verified": true, "followed_by_viewer": false}}]}}});
        let (people, next) = comment_likers_page(&v);
        assert_eq!(next, "QV");
        assert_eq!(people[0]["username"], "u");
        assert_eq!(people[0]["verified"], true);
        let (_, next) = comment_likers_page(&json!({"comment": {"edge_liked_by": {"page_info": {"has_next_page": false, "end_cursor": "x"}, "edges": []}}}));
        assert_eq!(next, "");
    }
}
