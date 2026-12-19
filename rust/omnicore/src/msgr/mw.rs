//! Meta's "multiway" (MW) call signalling, as messenger.com speaks it on the DGW
//! `rpsignaling` socket (`rpsig.rs`).
//!
//! A message is two compact-Thrift structs back to back: `RtcMessageHeader`, then
//! `RtcMessageBody`, a union whose one field says the kind (a JOIN request, a RING…). With the
//! "unified stream" (`x-dgw-app-useUnifiedStream=true`, what messenger.com and facebook.com
//! use) each message travels inside an `Rtcdgwservice` envelope: `Request {1: payload,
//! 2: serviceType (1 MWS), 4: compressedPayload}` out, `Response {1: payload, 2: serviceType,
//! 3: error, 5: compressedPayload}` in.
//!
//! Field numbers are the web client's (`MultiwayCommonSerializers`, `RtcdgwserviceSerializers`).
//! The model and the builders follow our Instagram call implementation (omnichat's
//! `core/igcall`), whose encoder reproduced instagram.com's bytes.

use super::thrift::{Struct, T_BINARY, T_I32, T_STRUCT, Value};

// MessageType (RtcMessageHeader.type).
pub const JOIN: i64 = 0;
pub const SERVER_MEDIA_UPDATE: i64 = 1;
pub const HANGUP: i64 = 2;
pub const ICE_CANDIDATE: i64 = 3;
pub const RING: i64 = 4;
pub const DISMISS: i64 = 5;
pub const CONFERENCE_STATE: i64 = 6;
pub const SUBSCRIPTION: i64 = 8;
pub const CLIENT_MEDIA_UPDATE: i64 = 9;
pub const DATA_MESSAGE: i64 = 10;
pub const PING: i64 = 18;
pub const NOTIFY: i64 = 21;
pub const CLIENT_EVENT: i64 = 23;

pub fn type_name(t: i64) -> String {
    match t {
        JOIN => "JOIN",
        SERVER_MEDIA_UPDATE => "SERVER_MEDIA_UPDATE",
        HANGUP => "HANGUP",
        ICE_CANDIDATE => "ICE_CANDIDATE",
        RING => "RING",
        DISMISS => "DISMISS",
        CONFERENCE_STATE => "CONFERENCE_STATE",
        7 => "ADD_PARTICIPANTS",
        SUBSCRIPTION => "SUBSCRIPTION",
        CLIENT_MEDIA_UPDATE => "CLIENT_MEDIA_UPDATE",
        DATA_MESSAGE => "DATA_MESSAGE",
        11 => "REMOVE_PARTICIPANTS",
        PING => "PING",
        20 => "UPDATE",
        NOTIFY => "NOTIFY",
        22 => "CONNECT",
        CLIENT_EVENT => "CLIENT_EVENT",
        _ => return format!("TYPE_{t}"),
    }
    .to_string()
}

// RtcMessageHeader fields.
pub const H_TYPE: i16 = 1;
pub const H_CONFERENCE_NAME: i16 = 2;
pub const H_TRANSACTION_ID: i16 = 3;
pub const H_RETRY_COUNT: i16 = 4;
pub const H_SERVER_INFO_DATA: i16 = 5;
pub const H_STATUS_CODE: i16 = 6;
pub const H_SEQUENCE_NUMBER: i16 = 8;
pub const H_CLIENT_SESSION_ID: i16 = 9;
pub const H_STATUS_MESSAGE: i16 = 10;
pub const H_SUB_CODE: i16 = 11;
pub const H_CONFERENCE_TYPE: i16 = 13;
pub const H_RECEIVER_USER_ID: i16 = 17;
pub const H_CLIENT_STACK: i16 = 18;
pub const H_SENDER: i16 = 20;
pub const H_MESSAGE_TAGS: i16 = 22;

// RtcMessageBody union fields.
pub const B_JOIN_REQUEST: i16 = 1;
pub const B_JOIN_RESPONSE: i16 = 2;
pub const B_SERVER_MEDIA_UPDATE_REQUEST: i16 = 3;
pub const B_SERVER_MEDIA_UPDATE_RESPONSE: i16 = 4;
pub const B_HANGUP_REQUEST: i16 = 5;
pub const B_RING_REQUEST: i16 = 8;
pub const B_RING_RESPONSE: i16 = 9;
pub const B_DISMISS_REQUEST: i16 = 10;
pub const B_CONFERENCE_STATE_REQUEST: i16 = 11;
pub const B_CONFERENCE_STATE_RESPONSE: i16 = 12;
pub const B_DATA_MESSAGE_RESPONSE: i16 = 19;
pub const B_NOTIFY_REQUEST: i16 = 32;
pub const B_NOTIFY_RESPONSE: i16 = 33;
pub const B_CLIENT_EVENT_REQUEST: i16 = 36;

/// ConferenceType.ROOM ("ROOM:<id>" conferences), what the web client sends when it starts one.
pub const CONFERENCE_ROOM: i32 = 15;
/// ClientStack.ZENON, the web client's.
pub const CLIENT_STACK_ZENON: i32 = 5;
pub const STATUS_OK: i32 = 200;

// HangupReason.
pub const HANGUP_IGNORE_CALL: i32 = 0;
pub const HANGUP_CALL: i32 = 1;

// DeviceStatus, in a ring response.
pub const DEVICE_OK: i32 = 0;
pub const DEVICE_IN_ANOTHER_CALL: i32 = 10;

/// RtcdgwserviceTypes.Service.MWS.
pub const SERVICE_MWS: i32 = 1;

/// A participant's call state (ConferenceStateRequest.participantStates[].state) by name.
pub fn state_name(s: i64) -> &'static str {
    match s {
        1 => "DISCONNECTED",
        2 => "NO_ANSWER",
        3 => "REJECTED",
        4 => "UNREACHABLE",
        5 => "CONNECTION_DROPPED",
        6 => "CONTACTING",
        7 => "RINGING",
        8 => "CONNECTING",
        9 => "CONNECTED",
        11 => "IN_ANOTHER_CALL",
        _ => "OTHER",
    }
}

/// The end reason of a DISMISS (DismissRequest.reason), as the app shows it.
pub fn dismiss_reason(r: i64) -> &'static str {
    match r {
        1 => "answered on another device",
        2 => "in another call",
        3 => "connection dropped",
        4 => "declined on another device",
        6 => "declined",
        24 => "timed out",
        _ => "hangup",
    }
}

/// One MW message.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub header: Struct,
    pub body: Struct,
}

impl Message {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = self.header.encode();
        self.body.write(&mut b);
        b
    }

    pub fn parse(b: &[u8]) -> Result<Message, String> {
        let (header, rest) = Struct::decode(b).map_err(|e| format!("header: {e}"))?;
        if !matches!(header.get(H_TYPE), Some(Value::I32(_))) {
            return Err("header has no message type".into());
        }
        if rest.is_empty() {
            return Ok(Message { header, body: Struct::new() });
        }
        let (body, tail) = Struct::decode(rest).map_err(|e| format!("body: {e}"))?;
        if !tail.is_empty() {
            return Err(format!("{} trailing bytes", tail.len()));
        }
        Ok(Message { header, body })
    }

    pub fn kind(&self) -> i64 {
        self.header.int(H_TYPE)
    }

    pub fn conference(&self) -> String {
        self.header.string(H_CONFERENCE_NAME)
    }

    pub fn transaction(&self) -> String {
        self.header.string(H_TRANSACTION_ID)
    }

    pub fn server_info(&self) -> String {
        self.header.string(H_SERVER_INFO_DATA)
    }

    pub fn is_response(&self) -> bool {
        self.header.has(H_STATUS_CODE)
    }

    /// The first (only) field of the body union.
    pub fn body_field(&self) -> Option<(i16, &Struct)> {
        self.body.fields.first().and_then(|(id, v)| v.as_struct().map(|s| (*id, s)))
    }

    /// One line for the logs: no SDP, no IDs.
    pub fn summary(&self) -> String {
        let kind = if self.is_response() {
            format!("resp {}/{}", self.header.int(H_STATUS_CODE), self.header.int(H_SUB_CODE))
        } else {
            "req".into()
        };
        let body = self.body.fields.first().map_or(-1, |f| f.0 as i64);
        format!("{} {kind} retry={} body={body}", type_name(self.kind()), self.header.int(H_RETRY_COUNT))
    }
}

/// A random decimal uint32: the web client's transaction and client session IDs.
pub fn random_id() -> String {
    let mut b = [0u8; 4];
    let _ = getrandom::getrandom(&mut b);
    u32::from_le_bytes(b).to_string()
}

/// What the headers of one call carry.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub conference: String,
    pub server_info: String,
    pub client_session: String,
    /// Our user ID (header sender).
    pub self_id: String,
    pub conference_type: i32,
    pub seq: i64,
}

impl Session {
    pub fn new(conference: &str, server_info: &str, self_id: &str) -> Self {
        Session {
            conference: conference.into(),
            server_info: server_info.into(),
            client_session: random_id(),
            self_id: self_id.into(),
            conference_type: CONFERENCE_ROOM,
            seq: 0,
        }
    }

    fn header(&mut self, kind: i64, transaction: &str) -> Struct {
        let mut h = Struct::new()
            .set(H_TYPE, Value::I32(kind as i32))
            .set(H_CONFERENCE_NAME, Value::str(&self.conference))
            .set(H_TRANSACTION_ID, Value::str(transaction))
            .set(H_RETRY_COUNT, Value::I16(0));
        if !self.server_info.is_empty() {
            h.put(H_SERVER_INFO_DATA, Value::str(&self.server_info));
        }
        h.put(H_SEQUENCE_NUMBER, Value::I64(self.seq));
        self.seq += 1;
        if !self.client_session.is_empty() {
            h.put(H_CLIENT_SESSION_ID, Value::str(&self.client_session));
        }
        h.put(H_CONFERENCE_TYPE, Value::I32(self.conference_type));
        h.put(H_CLIENT_STACK, Value::I32(CLIENT_STACK_ZENON));
        if !self.self_id.is_empty() {
            h.put(H_SENDER, Value::Struct(Struct::new().set(1, Value::str(&self.self_id))));
        }
        h.set(H_MESSAGE_TAGS, Value::set(T_I32, vec![]))
    }

    /// A new request of `kind`, with body field `body_id` set to `body`.
    pub fn request(&mut self, kind: i64, body_id: i16, body: Option<Struct>) -> Message {
        let header = self.header(kind, &random_id());
        let mut b = Struct::new();
        if let Some(body) = body {
            b.put(body_id, Value::Struct(body));
        }
        Message { header, body: b }
    }

    /// The answer to `req`: same type, conference and transaction, status 200, the server's
    /// message tags echoed (as the web client does). Its status code sits in id order.
    pub fn response(&mut self, req: &Message, body_id: i16, body: Option<Struct>) -> Message {
        let mut h = self.header(req.kind(), &req.transaction());
        if self.conference.is_empty() {
            h.put(H_CONFERENCE_NAME, Value::str(&req.conference()));
        }
        if !h.has(H_SERVER_INFO_DATA) && !req.server_info().is_empty() {
            h.put(H_SERVER_INFO_DATA, Value::str(&req.server_info()));
        }
        h.put(H_STATUS_CODE, Value::I32(STATUS_OK));
        if let Some(tags @ Value::List { items, .. }) = req.header.get(H_MESSAGE_TAGS) {
            if !items.is_empty() {
                h.put(H_MESSAGE_TAGS, tags.clone());
            }
        }
        let mut b = Struct::new();
        if let Some(body) = body {
            b.put(body_id, Value::Struct(body));
        }
        Message { header: h, body: b }
    }

    /// The usual answer to a request of the server: an empty 200 for most, the version echoed
    /// where the web client echoes it.
    pub fn ack(&mut self, req: &Message) -> Message {
        match req.body_field() {
            Some((B_CONFERENCE_STATE_REQUEST, b)) => {
                let version = b.int(1);
                self.response(req, B_CONFERENCE_STATE_RESPONSE, Some(Struct::new().set(1, Value::I64(version))))
            }
            Some((B_NOTIFY_REQUEST, b)) => {
                let topic = b.string(1);
                let version = b.int(3);
                self.response(req, B_NOTIFY_RESPONSE, Some(Struct::new().set(2, Value::str(&topic)).set(3, Value::I32(version as i32))))
            }
            _ if req.kind() == DATA_MESSAGE => self.response(req, B_DATA_MESSAGE_RESPONSE, Some(Struct::new().set(1, Value::empty_map()))),
            _ => self.response(req, 0, None),
        }
    }
}

pub const B_SUBSCRIPTION_REQUEST: i16 = 14;
pub const UPDATE: i64 = 20;
pub const B_UPDATE_REQUEST: i16 = 30;
pub const B_UPDATE_RESPONSE: i16 = 31;
pub const HANGUP_NO_ANSWER: i32 = 2;
pub const CLIENT_EVENT_MEDIA_CONNECTED: i32 = 1;
const SUBSCRIPTION_DOMINANT_SPEAKER: i32 = 2;
/// clientMediaMode: through Meta's media server.
pub const MEDIA_PATH_SFU: i32 = 1;

/// The web client's userCapabilities and deviceCapabilities (NEW_PARTICIPANT_STATES 3,
/// REQUIRE_FULL_SDP_IN_SMU 6, SDP_RENEGOTIATION 4, FULL_SDP_IN_SMU_OPTIMIZED 11, DELTA_SMU 13,
/// PRECONNECT 7, MULTIPLE_VIDEO_STREAMS 10).
const USER_CAPABILITIES: &str = r#"{"AddParticipantEnabled":false,"GROUP_COWATCH":true,"MultipleVideoStreamsAllowed":true,"MW_AV_ESCALATION":true,"canApproveCollaborationSpaceJoinRequests":true,"cowatch":true,"screen_sharing":true,"sctpSecondPc":false}"#;
const DEVICE_CAPABILITIES: [i32; 7] = [3, 6, 4, 11, 13, 7, 10];

/// One track's status for mediaStatusEx (label 0: the default audio track).
/// Track labels of a ClientTrackInfo (TrackLabel): DEFAULT_AUDIO, DEFAULT_VIDEO.
pub const LABEL_AUDIO: i32 = 0;
pub const LABEL_VIDEO: i32 = 1;

/// One of our tracks: its ID (its msid in our SDP), whether it is on, and its label.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub id: String,
    pub on: bool,
    pub label: i32,
}

impl Track {
    pub fn audio(id: &str, on: bool) -> Self {
        Self { id: id.into(), on, label: LABEL_AUDIO }
    }
    pub fn video(id: &str, on: bool) -> Self {
        Self { id: id.into(), on, label: LABEL_VIDEO }
    }
}

fn track_info(enabled: bool, owner: &str, label: i32) -> Struct {
    let mut t = Struct::new().set(1, Value::Bool(enabled));
    if !owner.is_empty() {
        t.put(4, Value::str(owner));
    }
    t.set(5, Value::I32(label)).set(6, Value::I32(0)).set(8, Value::I32(0))
}

fn status_ex(tracks: &[Track], owner: &str) -> Struct {
    let entries = tracks.iter().map(|t| (Value::str(&t.id), Value::Struct(track_info(t.on, owner, t.label)))).collect();
    Struct::new().set(1, Value::Map { key: T_BINARY, value: T_STRUCT, entries })
}

/// A JOIN with our SDP offer (audio, and video in a video call), as instagram.com's call page
/// sends it. `joining` is the joining_context JSON.
pub fn join_request(offer: &str, tracks: &[Track], users_to_call: &[String], joining: &str) -> Struct {
    let app_msg = Struct::new()
        .set(1, Value::Struct(Struct::new().set(2, Value::str("joining_context"))))
        .set(3, Value::Struct(Struct::new().set(1, Value::Struct(Struct::new().set(1, Value::str("joining_context")).set(2, Value::str(joining))))));
    Struct::new()
        .set(1, Value::Struct(Struct::new().set(1, Value::str(offer))))
        .set(2, Value::set(T_I32, DEVICE_CAPABILITIES.iter().map(|c| Value::I32(*c)).collect()))
        .set(3, Value::set(T_BINARY, users_to_call.iter().map(|u| Value::str(u)).collect()))
        .set(4, Value::Map { key: T_BINARY, value: super::thrift::T_TRUE, entries: tracks.iter().map(|t| (Value::str(&t.id), Value::Bool(t.on))).collect() })
        .set(5, Value::str(USER_CAPABILITIES))
        .set(9, Value::list(T_STRUCT, vec![Value::Struct(app_msg)]))
        .set(13, Value::Struct(status_ex(tracks, "")))
        .set(17, Value::Struct(Struct::new().set(1, Value::I32(0)).set(2, Value::Bool(false)).set(3, Value::I32(0))))
        .set(19, Value::I32(MEDIA_PATH_SFU))
        .set(20, Value::Struct(Struct::new().set(1, Value::I32(0))))
}

/// The answer to a SERVER_MEDIA_UPDATE: its version, and our tracks' status.
pub fn smu_response(version: i64, tracks: &[Track], owner: &str) -> Struct {
    Struct::new().set(1, Value::I64(version)).set(3, Value::Struct(status_ex(tracks, owner)))
}

pub fn dominant_speaker_subscription() -> Struct {
    Struct::new().set(
        1,
        Value::list(
            T_STRUCT,
            vec![Value::Struct(Struct::new().set(1, Value::str("")).set(2, Value::Struct(Struct::new().set(1, Value::I32(0)))).set(3, Value::I32(SUBSCRIPTION_DOMINANT_SPEAKER)))],
        ),
    )
}

pub fn ring_response(status: i32) -> Struct {
    Struct::new().set(2, Value::I32(status))
}

pub fn hangup_request(reason: i32) -> Struct {
    Struct::new().set(1, Value::I32(reason)).set(2, Value::str(""))
}

pub fn client_event_request(event_type: i32) -> Struct {
    Struct::new().set(1, Value::list(T_STRUCT, vec![Value::Struct(Struct::new().set(1, Value::I32(event_type)))]))
}

/// An incoming RING.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ring {
    pub conference: String,
    pub server_info: String,
    pub conference_type: i32,
    /// The caller's user ID.
    pub caller: String,
    pub video: bool,
    /// ring_data's display_name.
    pub caller_name: String,
    /// The thread's other member, from the collision context or threadIdInfo.
    pub peer_id: String,
}

impl Ring {
    pub fn parse(m: &Message) -> Result<Ring, String> {
        let rr = m.body.sub(B_RING_REQUEST).ok_or("RING without a ring request")?;
        let mut r = Ring {
            conference: m.conference(),
            server_info: m.server_info(),
            conference_type: m.header.int(H_CONFERENCE_TYPE) as i32,
            caller: rr.string(1),
            // RingType PEER_VIDEO_CALL 1, GROUP_VIDEO_CALL 3, LIVE_STREAM 4, PEER_ESCALATED_AUDIO_CALL 6.
            video: matches!(rr.int(4), 1 | 3 | 4 | 6),
            ..Default::default()
        };
        for am in rr.items(8) {
            let Some(am) = am.as_struct() else { continue };
            let (topic, data) = app_message(am);
            let v: serde_json::Value = serde_json::from_slice(&data).unwrap_or_default();
            match topic.as_str() {
                "ring_data" => r.caller_name = v["display_name"].as_str().unwrap_or_default().to_string(),
                "collision_context_payload" => r.peer_id = json_id(&v["peer_id"]),
                _ => {}
            }
        }
        if r.peer_id.is_empty() {
            if let Some(t) = rr.sub(24) {
                r.peer_id = t.string(2);
            }
        }
        if r.conference.is_empty() {
            return Err("RING without a conference".into());
        }
        Ok(r)
    }
}

fn json_id(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// The topic and data of an app message: `{1: DataHeader {2: topic}, 3: {1: generic {1: topic, 2: data}}}`.
fn app_message(am: &Struct) -> (String, Vec<u8>) {
    let gm = am.sub(3).and_then(|s| s.sub(1));
    let mut topic = gm.map(|g| g.string(1)).unwrap_or_default();
    if topic.is_empty() {
        topic = am.sub(1).map(|h| h.string(2)).unwrap_or_default();
    }
    (topic, gm.map(|g| g.bytes(2).to_vec()).unwrap_or_default())
}

/// A message put in the unified stream's request envelope.
pub fn wrap(m: &Message) -> Vec<u8> {
    Struct::new().set(1, Value::Bin(m.encode())).set(2, Value::I32(SERVICE_MWS)).encode()
}

/// The MW message of a data frame: inside a unified stream response, or bare (a header's
/// first field is the type, an i32; a response's is the payload, a binary).
pub fn unwrap(b: &[u8]) -> Result<Message, String> {
    let (s, rest) = Struct::decode(b)?;
    match s.fields.first() {
        Some((1, Value::I32(_))) => Message::parse(b),
        _ if !rest.is_empty() => Err(format!("{} bytes after the envelope", rest.len())),
        _ => {
            if let Some(e) = s.sub(3) {
                let text = e.fields.iter().find_map(|(_, v)| v.as_bytes().map(|b| String::from_utf8_lossy(b).into_owned()));
                return Err(format!("server error: {}", text.unwrap_or_else(|| "unknown".into())));
            }
            if let Some(c) = s.sub(5) {
                // {1: data, 2: version}, versions as SDPs' (the app's call engine shares them).
                let data = c.fields.iter().find_map(|(_, v)| v.as_bytes()).unwrap_or(&[]);
                return match super::sdp::decompress(c.int(2), data) {
                    Some(p) => Message::parse(&p),
                    None => Err(format!("compressed payload (version {}, {} bytes) not read", c.int(2), data.len())),
                };
            }
            match s.get(1) {
                Some(Value::Bin(p)) => Message::parse(p),
                _ => Err("envelope without a payload".into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_join_names_both_tracks_with_their_labels() {
        let tracks = [Track::audio("a1", true), Track::video("v1", false)];
        let j = join_request("v=0", &tracks, &["9".into()], "{}");
        let status: Vec<(String, bool)> = j.entries(4).iter().map(|(k, v)| (String::from_utf8_lossy(k.as_bytes().unwrap()).into_owned(), matches!(v, Value::Bool(true)))).collect();
        assert_eq!(status, [("a1".to_string(), true), ("v1".to_string(), false)]);
        let ex = j.sub(13).unwrap().entries(1);
        let labels: Vec<i64> = ex.iter().map(|(_, v)| match v { Value::Struct(t) => t.int(5), _ => -1 }).collect();
        assert_eq!(labels, [LABEL_AUDIO as i64, LABEL_VIDEO as i64]);
        let smu = smu_response(3, &tracks, "42");
        assert_eq!(smu.int(1), 3);
        assert_eq!(smu.sub(3).unwrap().entries(1).len(), 2);
    }

    fn notify_request() -> Message {
        Message {
            header: Struct::new()
                .set(H_TYPE, Value::I32(NOTIFY as i32))
                .set(H_CONFERENCE_NAME, Value::str("ROOM:1"))
                .set(H_TRANSACTION_ID, Value::str("99"))
                .set(H_MESSAGE_TAGS, Value::set(T_I32, vec![Value::I32(1009)])),
            body: Struct::new().set(B_NOTIFY_REQUEST, Value::Struct(Struct::new().set(1, Value::str("emoji_reactions")).set(3, Value::I64(4)))),
        }
    }

    #[test]
    fn response_header_order_and_echo() {
        let mut s = Session { conference: "ROOM:1".into(), server_info: "sid".into(), client_session: "7".into(), self_id: "42".into(), conference_type: CONFERENCE_ROOM, seq: 0 };
        let req = notify_request();
        let resp = s.ack(&req);
        let ids: Vec<i16> = resp.header.fields.iter().map(|f| f.0).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5, 6, 8, 9, 13, 18, 20, 22]);
        assert_eq!(resp.transaction(), "99");
        assert_eq!(resp.header.int(H_STATUS_CODE), 200);
        assert_eq!(resp.header.items(H_MESSAGE_TAGS), [Value::I32(1009)]);
        let (id, body) = resp.body_field().unwrap();
        assert_eq!((id, body.string(2), body.int(3)), (B_NOTIFY_RESPONSE, "emoji_reactions".into(), 4));
        // The sequence number counts our messages.
        assert_eq!(s.ack(&req).header.int(H_SEQUENCE_NUMBER), 1);
        // Without server info data the status code still lands in order.
        s.server_info.clear();
        let ids: Vec<i16> = s.response(&req, 0, None).header.fields.iter().map(|f| f.0).collect();
        assert_eq!(ids, [1, 2, 3, 4, 6, 8, 9, 13, 18, 20, 22]);
    }

    #[test]
    fn ring_response_bytes() {
        let mut s = Session::new("ROOM:5", "", "");
        s.client_session.clear();
        let ring = Message { header: Struct::new().set(H_TYPE, Value::I32(RING as i32)).set(H_CONFERENCE_NAME, Value::str("ROOM:5")).set(H_TRANSACTION_ID, Value::str("3")), body: Struct::new() };
        let m = s.response(&ring, B_RING_RESPONSE, Some(ring_response(DEVICE_OK)));
        let b = m.encode();
        // The body is {9: {2: 0}}.
        assert!(b.ends_with(&[0x9c, 0x25, 0x00, 0x00, 0x00]));
        assert_eq!(Message::parse(&b).unwrap(), m);
        // Header: type 4, "ROOM:5", txn "3", retry 0, status 200, seq 0, type 15, stack 5, no tags.
        assert_eq!(
            &b[..b.len() - 5],
            [0x15, 0x08, 0x18, 0x06, b'R', b'O', b'O', b'M', b':', b'5', 0x18, 0x01, b'3', 0x14, 0x00, 0x25, 0x90, 0x03, 0x26, 0x00, 0x55, 0x1e, 0x55, 0x0a, 0x4a, 0x05, 0x00]
        );
    }

    #[test]
    fn hangup_request_shape() {
        let mut s = Session::new("ROOM:9", "info", "100");
        let m = s.request(HANGUP, B_HANGUP_REQUEST, Some(hangup_request(HANGUP_IGNORE_CALL)));
        let back = Message::parse(&m.encode()).unwrap();
        assert_eq!(back.kind(), HANGUP);
        assert!(!back.is_response());
        assert_eq!(back.server_info(), "info");
        assert_eq!(back.header.sub(H_SENDER).unwrap().string(1), "100");
        let (id, body) = back.body_field().unwrap();
        assert_eq!((id, body.int(1), body.string(2)), (B_HANGUP_REQUEST, 0, String::new()));
        assert!(back.transaction().parse::<u32>().is_ok());
        assert!(back.header.string(H_CLIENT_SESSION_ID).parse::<u32>().is_ok());
    }

    fn app_msg(topic: &str, data: &str) -> Value {
        Value::Struct(Struct::new().set(1, Value::Struct(Struct::new().set(2, Value::str(topic)))).set(
            3,
            Value::Struct(Struct::new().set(1, Value::Struct(Struct::new().set(1, Value::str(topic)).set(2, Value::str(data))))),
        ))
    }

    #[test]
    fn ring_is_parsed() {
        let rr = Struct::new()
            .set(1, Value::str("100"))
            .set(2, Value::set(T_BINARY, vec![Value::str("200")]))
            .set(4, Value::I32(1))
            .set(8, Value::list(T_STRUCT, vec![app_msg("ring_data", r#"{"display_name":"Lab B","display_uri":"x"}"#), app_msg("collision_context_payload", r#"{"peer_id":100}"#)]));
        let m = Message {
            header: Struct::new()
                .set(H_TYPE, Value::I32(RING as i32))
                .set(H_CONFERENCE_NAME, Value::str("ROOM:77"))
                .set(H_TRANSACTION_ID, Value::str("5"))
                .set(H_SERVER_INFO_DATA, Value::str("sid"))
                .set(H_CONFERENCE_TYPE, Value::I32(15)),
            body: Struct::new().set(B_RING_REQUEST, Value::Struct(rr)),
        };
        let r = Ring::parse(&Message::parse(&m.encode()).unwrap()).unwrap();
        assert_eq!(r, Ring { conference: "ROOM:77".into(), server_info: "sid".into(), conference_type: 15, caller: "100".into(), video: true, caller_name: "Lab B".into(), peer_id: "100".into() });
        assert!(Ring::parse(&notify_request()).is_err());
    }

    #[test]
    fn unified_envelope() {
        let m = notify_request();
        let w = wrap(&m);
        // Request {1: payload, 2: serviceType MWS}.
        let (env, _) = Struct::decode(&w).unwrap();
        assert_eq!(env.int(2), 1);
        assert_eq!(env.bytes(1), &m.encode()[..]);
        // A response envelope has the same payload field; a bare message is read as is.
        assert_eq!(unwrap(&w).unwrap(), m);
        assert_eq!(unwrap(&m.encode()).unwrap(), m);
        let err = Struct::new().set(2, Value::I32(1)).set(3, Value::Struct(Struct::new().set(1, Value::str("nope")))).encode();
        assert_eq!(unwrap(&err).unwrap_err(), "server error: nope");
        let zipped = Struct::new().set(2, Value::I32(1)).set(5, Value::Struct(Struct::new().set(1, Value::Bin(vec![1])).set(2, Value::I64(102)))).encode();
        assert!(unwrap(&zipped).unwrap_err().contains("102"));
    }

    /// Every MW message of a private capture (an Instagram web call: the same MW protocol)
    /// decodes and encodes back to the same bytes. Run with MSGR_MW_CAPTURE=<cap.jsonl>.
    #[test]
    fn capture_round_trip() {
        use base64::Engine as _;
        let Ok(path) = std::env::var("MSGR_MW_CAPTURE") else { return };
        let text = std::fs::read_to_string(path).unwrap();
        let (mut n, mut kinds) = (0, std::collections::BTreeMap::new());
        for line in text.lines() {
            let o: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
            if !matches!(o["k"].as_str(), Some("ws.sent" | "ws.recv" | "ws.in" | "ws.out")) || o["op"] != 2 {
                continue;
            }
            let d = o["d"].as_str().or(o["data"].as_str()).unwrap_or_default();
            let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(d) else { continue };
            for f in super::super::dgw::frames(&raw) {
                let Some((_, _, p)) = f.data() else { continue };
                if !p.windows(5).take(40).any(|w| w == b"ROOM:") {
                    continue;
                }
                let m = unwrap(p).unwrap_or_else(|e| panic!("message {n}: {e}"));
                if p.first() == Some(&0x15) {
                    assert_eq!(m.encode(), p, "message {n} ({}) re-encodes differently", m.summary());
                }
                if m.kind() == RING && !m.is_response() {
                    let r = Ring::parse(&m).unwrap_or_else(|e| panic!("message {n}: {e}"));
                    assert!(!r.caller.is_empty() && !r.server_info.is_empty(), "message {n}: RING fields missing");
                    *kinds.entry("RING parsed, with a caller name".to_string()).or_insert(0) += !r.caller_name.is_empty() as i32;
                }
                *kinds.entry(type_name(m.kind())).or_insert(0) += 1;
                n += 1;
            }
        }
        eprintln!("{n} MW messages round-tripped: {kinds:?}");
        assert!(n > 0);
    }
}
