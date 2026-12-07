//! LinkedIn's realtime channel: one long `text/event-stream` GET whose `data:` lines each
//! carry one JSON object (connection, heartbeat, or a "decorated" event of a topic), read here
//! into what changed.

use serde_json::Value;

use super::types::{Conversation, Message, Participant, ReactionSummary, urn_of};

/// One `data:` line of the stream.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// The stream is open (its connection ID).
    Connected(String),
    Heartbeat,
    Event(Decorated),
    /// Another kind of object (logged, skipped).
    Other(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Decorated {
    pub topic: String,
    pub left_server_at: i64,
    pub id: String,
    /// The decoration's `result` (None: the event came without one).
    pub result: Option<Value>,
}

/// Reads one line of the stream; None for lines that aren't data (comments, `event:`,
/// `id:`, blank) or whose JSON can't be read.
pub fn parse_line(line: &str) -> Option<Frame> {
    let data = line.strip_prefix("data:")?.trim();
    if data.is_empty() {
        return None;
    }
    let v: Value = serde_json::from_str(data).ok()?;
    let (key, body) = v.as_object()?.iter().next()?;
    Some(match key.as_str() {
        "com.linkedin.realtimefrontend.ClientConnection" => Frame::Connected(body["id"].as_str().unwrap_or_default().to_string()),
        "com.linkedin.realtimefrontend.Heartbeat" => Frame::Heartbeat,
        "com.linkedin.realtimefrontend.DecoratedEvent" => {
            let data = &body["payload"]["data"];
            // The one "doDecorate…" key holds the entity.
            let result = data.as_object().and_then(|o| o.iter().find(|(k, _)| k.starts_with("doDecorate")).map(|(_, d)| d.get("result").cloned().unwrap_or(Value::Null)));
            Frame::Event(Decorated {
                topic: body["topic"].as_str().unwrap_or_default().to_string(),
                left_server_at: body["leftServerAt"].as_i64().unwrap_or(0),
                id: body["id"].as_str().map(str::to_string).unwrap_or_else(|| body["id"].to_string()),
                result: result.filter(|r| !r.is_null()),
            })
        }
        other => Frame::Other(other.to_string()),
    })
}

/// The topic's name: the third part of `urn:li-realtime:<name>:…`.
pub fn topic_name(topic: &str) -> &str {
    topic.split(':').nth(2).unwrap_or("")
}

/// What an event changes.
#[derive(Debug, Clone)]
pub enum Update {
    /// A new, edited, taken back or system message (the user's own from elsewhere too).
    Message(Box<Message>),
    /// A conversation's details changed.
    Conversation(Box<Conversation>),
    /// Something changed that the event doesn't carry: read the changes by sync token.
    Refetch,
    /// The conversation was deleted for the user.
    Deleted(String),
    Typing { conv: String, who: Participant },
    /// `who` read up to `message`.
    Seen { message: String, who: Participant, at: i64 },
    /// One reaction added or removed by `actor`.
    Reaction { message: String, actor: Participant, emoji: String, added: bool },
    Ignore,
}

/// The change an event of a messaging topic says (Ignore for other topics and for events
/// whose data can't be read).
pub fn route(ev: &Decorated) -> Update {
    let name = topic_name(&ev.topic);
    let name = name.strip_suffix("BroadcastTopic").map(|b| format!("{b}Topic")).unwrap_or_else(|| name.to_string());
    let r = ev.result.as_ref();
    let read = |v: &Value| serde_json::from_value::<Participant>(v.clone()).ok();
    match name.as_str() {
        "messagesTopic" => r.and_then(|r| serde_json::from_value::<Message>(r.clone()).ok()).filter(|m| !m.entity_urn.is_empty()).map(|m| Update::Message(Box::new(m))).unwrap_or(Update::Ignore),
        "conversationsTopic" => match r.and_then(|r| serde_json::from_value::<Conversation>(r.clone()).ok()).filter(|c| !c.entity_urn.is_empty()) {
            Some(c) => Update::Conversation(Box::new(c)),
            None => Update::Refetch,
        },
        "tabBadgeUpdateTopic" => Update::Refetch,
        "conversationDeletesTopic" => r.and_then(urn_of).map(Update::Deleted).unwrap_or(Update::Refetch),
        "typingIndicatorsTopic" => {
            let Some(r) = r else { return Update::Ignore };
            match (urn_of(&r["conversation"]), read(&r["typingParticipant"])) {
                (Some(conv), Some(who)) => Update::Typing { conv, who },
                _ => Update::Ignore,
            }
        }
        "messageSeenReceiptsTopic" => {
            let Some(r) = r else { return Update::Ignore };
            match (urn_of(&r["message"]), read(&r["seenByParticipant"])) {
                (Some(message), Some(who)) => Update::Seen { message, who, at: r["seenAt"].as_i64().unwrap_or(ev.left_server_at) },
                _ => Update::Ignore,
            }
        }
        "messageReactionSummariesTopic" => {
            let Some(r) = r else { return Update::Ignore };
            let summary: ReactionSummary = serde_json::from_value(r["reactionSummary"].clone()).unwrap_or_default();
            match (urn_of(&r["message"]), read(&r["actor"])) {
                (Some(message), Some(actor)) if !summary.emoji.is_empty() => {
                    Update::Reaction { message, actor, emoji: summary.emoji, added: r["reactionAdded"].as_bool().unwrap_or(true) }
                }
                _ => Update::Ignore,
            }
        }
        _ => Update::Ignore,
    }
}

/// Bytes of the stream cut into lines (a chunk may end mid-line, or mid-character).
#[derive(Default)]
pub struct Lines {
    buf: Vec<u8>,
}

impl Lines {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut out = vec![];
        while let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=i).collect();
            let s = String::from_utf8_lossy(&line);
            out.push(s.trim_end_matches(['\r', '\n']).to_string());
        }
        // A runaway line (no newline for 8 MB) is dropped rather than kept growing.
        if self.buf.len() > 8 << 20 {
            self.buf.clear();
        }
        out
    }
}

/// Reconnection waits: 2 s doubling to 5 min, with jitter; back to the start once a stream
/// stayed up a minute.
pub fn reconnect_wait(failures: u32) -> std::time::Duration {
    let base = std::time::Duration::from_secs(2u64.saturating_mul(1u64 << failures.min(8))).min(std::time::Duration::from_secs(300));
    crate::client_id::jitter(base, 0.25)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(topic: &str, key: &str, result: Value) -> String {
        let mut inner = json!({ "_type": "com.linkedin.messenger.X" });
        inner[key] = json!({ "result": result });
        let data = json!({ "com.linkedin.realtimefrontend.DecoratedEvent": {
            "topic": format!("urn:li-realtime:{topic}:urn:li-realtime:myself"), "leftServerAt": 1764950000123i64, "id": "ev-1",
            "payload": { "data": inner }
        }});
        format!("data: {data}")
    }

    #[test]
    fn connection_and_heartbeat_lines() {
        assert_eq!(parse_line(r#"data: {"com.linkedin.realtimefrontend.ClientConnection":{"id":"6f1c-uuid"}}"#), Some(Frame::Connected("6f1c-uuid".into())));
        assert_eq!(parse_line(r#"data:{"com.linkedin.realtimefrontend.Heartbeat":{}}"#), Some(Frame::Heartbeat));
        assert_eq!(parse_line(":comment"), None);
        assert_eq!(parse_line("event: message"), None);
        assert_eq!(parse_line("data: "), None);
        assert_eq!(parse_line("data: {broken"), None);
        assert_eq!(parse_line(r#"data: {"com.linkedin.Else":{}}"#), Some(Frame::Other("com.linkedin.Else".into())));
    }

    #[test]
    fn a_new_message_is_routed_with_its_conversation() {
        let line = event("messagesTopic", "doDecorateMessageMessengerRealtimeDecoration", json!({
            "entityUrn": "urn:li:msg_message:(urn:li:fsd_profile:ME,2-XyZ==)", "deliveredAt": 1764950000000i64,
            "sender": { "entityUrn": "urn:li:msg_messagingParticipant:urn:li:fsd_profile:ACoAAada",
                        "participantType": { "member": { "firstName": { "text": "Ada" }, "lastName": { "text": "Lovelace" } } } },
            "body": { "text": "Hello", "attributes": [] }, "messageBodyRenderFormat": "DEFAULT",
            "conversation": { "entityUrn": "urn:li:msg_conversation:(urn:li:fsd_profile:ME,2-AbCd==)", "groupChat": false },
        }));
        let Some(Frame::Event(ev)) = parse_line(&line) else { panic!("not an event") };
        assert_eq!(topic_name(&ev.topic), "messagesTopic");
        assert_eq!(ev.left_server_at, 1764950000123);
        let Update::Message(m) = route(&ev) else { panic!("not a message") };
        assert_eq!(m.conv_urn(), "urn:li:msg_conversation:(urn:li:fsd_profile:ME,2-AbCd==)");
        assert_eq!(m.sender_id(), "ACoAAada");
        assert_eq!(m.sender.as_ref().unwrap().name(), "Ada Lovelace");
        assert_eq!(m.text(), "Hello");
    }

    #[test]
    fn a_broadcast_topic_reads_as_its_topic() {
        let line = event("messagesBroadcastTopic", "doDecorateMessageMessengerRealtimeDecoration", json!({ "entityUrn": "urn:li:msg_message:(a,b)", "conversationUrn": "c" }));
        let Some(Frame::Event(ev)) = parse_line(&line) else { panic!() };
        assert!(matches!(route(&ev), Update::Message(_)));
    }

    #[test]
    fn conversation_events_without_data_ask_for_a_sync() {
        let line = r#"data: {"com.linkedin.realtimefrontend.DecoratedEvent":{"topic":"urn:li-realtime:conversationsTopic:urn:li-realtime:myself","leftServerAt":1,"payload":{"data":{"_type":"x"}}}}"#;
        let Some(Frame::Event(ev)) = parse_line(line) else { panic!() };
        assert!(ev.result.is_none());
        assert!(matches!(route(&ev), Update::Refetch));
        let badge = r#"data: {"com.linkedin.realtimefrontend.DecoratedEvent":{"topic":"urn:li-realtime:tabBadgeUpdateTopic:urn:li-realtime:myself","payload":{}}}"#;
        let Some(Frame::Event(ev)) = parse_line(badge) else { panic!() };
        assert!(matches!(route(&ev), Update::Refetch));
        let conv = event("conversationsTopic", "doDecorateConversationMessengerRealtimeDecoration", json!({ "entityUrn": "urn:li:msg_conversation:(a,b)", "read": true, "notificationStatus": "MUTE" }));
        let Some(Frame::Event(ev)) = parse_line(&conv) else { panic!() };
        let Update::Conversation(c) = route(&ev) else { panic!() };
        assert_eq!(c.read, Some(true));
        assert_eq!(c.notification_status.as_deref(), Some("MUTE"));
    }

    #[test]
    fn typing_receipts_reactions_and_deletes() {
        let who = json!({ "entityUrn": "urn:li:msg_messagingParticipant:urn:li:fsd_profile:ACoAAbob" });
        let typing = event("typingIndicatorsTopic", "doDecorateTypingIndicatorMessengerRealtimeDecoration", json!({ "typingParticipant": who, "conversation": { "entityUrn": "urn:li:msg_conversation:(a,b)" } }));
        let Some(Frame::Event(ev)) = parse_line(&typing) else { panic!() };
        let Update::Typing { conv, who: p } = route(&ev) else { panic!() };
        assert_eq!((conv.as_str(), p.id().as_str()), ("urn:li:msg_conversation:(a,b)", "ACoAAbob"));

        let seen = event("messageSeenReceiptsTopic", "doDecorateSeenReceiptMessengerRealtimeDecoration", json!({ "seenAt": 5, "message": { "entityUrn": "urn:li:msg_message:(a,m)" }, "seenByParticipant": who }));
        let Some(Frame::Event(ev)) = parse_line(&seen) else { panic!() };
        let Update::Seen { message, at, .. } = route(&ev) else { panic!() };
        assert_eq!((message.as_str(), at), ("urn:li:msg_message:(a,m)", 5));

        let react = event("messageReactionSummariesTopic", "doDecorateRealtimeReactionSummaryMessengerRealtimeDecoration", json!({
            "reactionAdded": false, "actor": who, "message": { "entityUrn": "urn:li:msg_message:(a,m)" },
            "reactionSummary": { "emoji": "👍", "count": 1, "firstReactedAt": 3, "viewerReacted": false } }));
        let Some(Frame::Event(ev)) = parse_line(&react) else { panic!() };
        let Update::Reaction { emoji, added, .. } = route(&ev) else { panic!() };
        assert_eq!((emoji.as_str(), added), ("👍", false));

        let del = event("conversationDeletesTopic", "doDecorateConversationDeleteMessengerRealtimeDecoration", json!({ "entityUrn": "urn:li:msg_conversation:(a,b)" }));
        let Some(Frame::Event(ev)) = parse_line(&del) else { panic!() };
        assert!(matches!(route(&ev), Update::Deleted(u) if u == "urn:li:msg_conversation:(a,b)"));

        let other = event("replySuggestionTopicV2", "doDecorateX", json!({}));
        let Some(Frame::Event(ev)) = parse_line(&other) else { panic!() };
        assert!(matches!(route(&ev), Update::Ignore));
    }

    #[test]
    fn lines_are_cut_across_chunks() {
        let mut l = Lines::default();
        assert!(l.push(b"data: {\"a\"").is_empty());
        assert_eq!(l.push(b":1}\r\n\ndata: x\n"), vec!["data: {\"a\":1}".to_string(), String::new(), "data: x".to_string()]);
        // A character cut between two chunks.
        let e = "data: é\n".as_bytes();
        assert!(l.push(&e[..7]).is_empty());
        assert_eq!(l.push(&e[7..]), vec!["data: é".to_string()]);
    }

    #[test]
    fn reconnect_waits_grow_to_five_minutes() {
        assert!(reconnect_wait(0) <= std::time::Duration::from_millis(2_500));
        assert!(reconnect_wait(20) <= std::time::Duration::from_secs(375) && reconnect_wait(20) >= std::time::Duration::from_secs(225));
    }
}
