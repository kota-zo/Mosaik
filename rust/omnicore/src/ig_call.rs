//! Instagram 1:1 calls, as instagram.com's call page makes them: Meta's "multiway" signalling
//! (`msgr/mw.rs`) on the `gateway.instagram.com/ws/rpsignaling` socket (bare MW messages, auth
//! type 6:0), and WebRTC audio to Meta's call server (SFU) with `rtc_audio.rs`.
//!
//! Ported from our Instagram call implementation (omnichat `core/igcall`, verified both ways
//! on 20 Nov. 2026; see its docs/instagram-calls.md):
//! - placing: InstagramEnterCallMutation on /call/api/graphql/ gives the room ("ROOM:…"), then
//!   JOIN with our offer and usersToCall {peer}; the SFU answers in the JOIN response;
//! - answering a RING: JOIN without usersToCall; the first endpoint to JOIN takes the call
//!   (the others get DISMISS "answered on another device");
//! - the SFU then adds the other's tracks with SERVER_MEDIA_UPDATE (a full offer, or a delta
//!   SDP rebuilt by `msgr/sdp.rs`), applied locally (its answer is never sent back);
//! - every server request is answered (CONFERENCE_STATE, NOTIFY, DATA_MESSAGE…);
//! - ends: DISMISS, HANGUP, the peer's state (declined, no answer…), media failure, timeouts.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_websockets::Message as WsMessage;

use super::{Ig, NET, R, err};
use crate::msgr::dgw;
use crate::private_space::CallShow;
use crate::msgr::mw::{self, Message, Ring};
use crate::msgr::rpsig::{self, Signaling};
use crate::msgr::sdp;
use crate::msgr::thrift::{Struct, Value as Value2};
use crate::rtc_audio::{self, FRAME, Media, MediaEvent};

const PREFIX: &str = "ig:";
const DOC_ENTER_CALL: (&str, &str) = ("InstagramEnterCallMutation", "28121577240779920");
/// instagram.com's DGW app ID (also the realtime socket's).
const DGW_APP: &str = crate::client_id::IG_WEB_APP_ID;
const JOIN_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(25);
const RING_OUT_TIMEOUT: Duration = Duration::from_secs(60);
const RING_IN_TIMEOUT: Duration = Duration::from_secs(90);
const MAX_OUT: usize = 16_000;
/// instagram.com's edge-chat MQTT (IGDOverLSMqttChannel): rings come on /pubsub.
const MQTT_HOST: &str = "edge-chat.instagram.com";
const MQTT_PUBSUB: &str = "/pubsub";
const MQTT_KEEPALIVE: u16 = 15;
const MQTT_MAX: usize = 4 << 20;

pub(crate) fn is_call(id: &str) -> bool {
    id.starts_with(PREFIX)
}

fn app_id(conference: &str) -> String {
    format!("{PREFIX}{conference}")
}

struct Call {
    account: u32,
    /// How the private space lets it show (decided as it rings).
    show: CallShow,
    session: mw::Session,
    name: String,
    outgoing: bool,
    state: &'static str,
    /// The other person's messaging ID, and the chat's long thread ID (for the enter-call mutation).
    peer: String,
    thread: String,
    track: String,
    media: Option<Arc<Media>>,
    answered: bool,
    joined: bool,
    peer_up: bool,
    media_up: bool,
    muted: bool,
    /// The SFU's answer didn't come with the JOIN: it comes in a SERVER_MEDIA_UPDATE, and
    /// offers arriving before it wait.
    awaiting_answer: bool,
    /// It rang over edge-chat MQTT: its requests go back that way (as instagram.com does).
    via_mqtt: bool,
    deferred: Vec<Message>,
    pending_mic: Vec<i16>,
    out: VecDeque<i16>,
}

fn calls() -> std::sync::MutexGuard<'static, HashMap<String, Call>> {
    static CALLS: OnceLock<Mutex<HashMap<String, Call>>> = OnceLock::new();
    CALLS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Each account's signalling socket (by slot).
fn sigs() -> std::sync::MutexGuard<'static, HashMap<u32, Signaling>> {
    static S: OnceLock<Mutex<HashMap<u32, Signaling>>> = OnceLock::new();
    S.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Each account's edge-chat MQTT signalling (by slot), while connected.
fn mqtt_sigs() -> std::sync::MutexGuard<'static, HashMap<u32, Signaling>> {
    static S: OnceLock<Mutex<HashMap<u32, Signaling>>> = OnceLock::new();
    S.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Requests waiting for their response (by transaction ID).
fn pending() -> std::sync::MutexGuard<'static, HashMap<String, oneshot::Sender<Message>>> {
    static P: OnceLock<Mutex<HashMap<String, oneshot::Sender<Message>>>> = OnceLock::new();
    P.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Calls that ended (conference + server info): late messages of theirs don't touch the next
/// call of the same chat (a chat's calls share its conference name).
fn ended() -> std::sync::MutexGuard<'static, HashSet<String>> {
    static E: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    E.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

fn done_key(conference: &str, server_info: &str) -> String {
    format!("{conference}|{server_info}")
}

pub(crate) fn call_account(id: &str) -> Option<u32> {
    calls().get(id).map(|c| c.account)
}

/// 16 kHz mono PCM in (the microphone), the same amount out (the other side).
pub(crate) fn call_audio(id: &str, mic: &[u8]) -> Option<Vec<u8>> {
    let mut c = calls();
    let s = c.get_mut(id)?;
    if s.state == "ended" {
        return None;
    }
    let samples: Vec<i16> = mic.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    let wanted = if samples.is_empty() { FRAME } else { samples.len() };
    if let Some(m) = s.media.clone() {
        if s.muted {
            s.pending_mic.extend(std::iter::repeat_n(0, samples.len()));
        } else {
            s.pending_mic.extend_from_slice(&samples);
        }
        while s.pending_mic.len() >= FRAME {
            let frame: Vec<i16> = s.pending_mic.drain(..FRAME).collect();
            let _ = m.mic.try_send(frame);
        }
        let mut rx = m.speaker.lock().unwrap_or_else(|e| e.into_inner());
        while let Ok(f) = rx.try_recv() {
            s.out.extend(f);
        }
        while s.out.len() > MAX_OUT {
            s.out.pop_front();
        }
    }
    let n = wanted.min(s.out.len());
    let mut out = Vec::with_capacity(wanted * 2);
    for v in s.out.drain(..n) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.resize(wanted * 2, 0);
    Some(out)
}

impl Ig {
    /// Our messaging ID (MW's user IDs), the socket's user and the calls' actor.
    fn call_ids(&self) -> Option<(String, String, String, String)> {
        let i = self.lock();
        let s = i.session.as_ref()?;
        let me = s.me.clone();
        let me = if me.is_empty() { self.inbox.setting(&self.skey("fbid")).unwrap_or_default() } else { me };
        Some((crate::instagram::join_cookies(&s.cookies), s.user_agent.clone(), if s.actor.is_empty() { s.user_id.clone() } else { s.actor.clone() }, me))
    }

    /// Keeps the signalling socket open while the account is connected.
    pub(crate) fn start_call_signaling(&self) {
        let me = self.clone();
        tokio::spawn(async move {
            // One device ID for both connections, as instagram.com's tab (its ChannelClientID is
            // the rpsignaling x-dgw-deviceid and the MQTT "d").
            let device = crate::instagram::uuid4();
            me.start_call_mqtt(device.clone());
            let mut wait = Duration::from_secs(5);
            let mut net = me.net_watch();
            loop {
                if me.lock().session.is_none() {
                    sigs().remove(&me.slot);
                    return;
                }
                let Some((cookies, ua, user, _)) = me.call_ids() else { return };
                let ep = rpsig::instagram(DGW_APP);
                match rpsig::open(&ep, &cookies, &ua, &user, &device, None).await {
                    Ok((sig, mut rx)) => {
                        log::info!("instagram call: signalling connected");
                        wait = Duration::from_secs(5);
                        sigs().insert(me.slot, sig.clone());
                        loop {
                            tokio::select! {
                                m = rx.recv() => match m {
                                    Some(m) => me.on_call_signal(&sig, m),
                                    None => break,
                                },
                                _ = tokio::time::sleep(Duration::from_secs(10)) => {
                                    if me.lock().session.is_none() {
                                        sig.close();
                                        break;
                                    }
                                }
                                // The phone changed networks: a new socket.
                                _ = net.changed() => {
                                    sig.close();
                                    break;
                                }
                            }
                        }
                        sigs().remove(&me.slot);
                    }
                    Err(e) => log::warn!("instagram call: signalling not connected: {e}"),
                }
                if crate::client_id::wait_or_network(&mut net, crate::client_id::jitter(wait, 0.2)).await {
                    wait = Duration::from_secs(5);
                } else {
                    wait = (wait * 2).min(Duration::from_secs(300));
                }
            }
        });
    }

    fn sig(&self) -> R<Signaling> {
        sigs().get(&self.slot).cloned().or_else(|| mqtt_sigs().get(&self.slot).cloned())
            .ok_or_else(|| err("Instagram's call connection isn't up yet: try again in a moment"))
    }

    /// The signalling a call's requests take: MQTT for a call that rang there, else the socket.
    fn sig_for(&self, id: &str) -> R<Signaling> {
        if calls().get(id).is_some_and(|c| c.via_mqtt)
            && let Some(s) = mqtt_sigs().get(&self.slot).cloned() {
                return Ok(s);
            }
        self.sig()
    }

    /// Keeps edge-chat MQTT open beside the signalling socket, subscribed to /pubsub: that is
    /// where Instagram delivers the rings of incoming calls to a web client.
    fn start_call_mqtt(&self, device: String) {
        let me = self.clone();
        tokio::spawn(async move {
            let mut wait = Duration::from_secs(5);
            let mut net = me.net_watch();
            loop {
                if me.lock().session.is_none() {
                    mqtt_sigs().remove(&me.slot);
                    return;
                }
                let started = std::time::Instant::now();
                // The phone changed networks: this socket may be dead without knowing it.
                let (r, moved) = tokio::select! {
                    r = me.call_mqtt_once(&device) => (r, false),
                    _ = net.changed() => (Err(err("the phone changed networks")), true),
                };
                if let Err(e) = r {
                    log::warn!("instagram call: edge-chat MQTT: {e}");
                }
                mqtt_sigs().remove(&me.slot);
                if moved || started.elapsed() > Duration::from_secs(120) {
                    wait = Duration::from_secs(5);
                }
                let pause = if moved { Duration::from_secs(1) } else { crate::client_id::jitter(wait, 0.2) };
                if crate::client_id::wait_or_network(&mut net, pause).await {
                    wait = Duration::from_secs(5);
                } else if !moved {
                    wait = (wait * 2).min(Duration::from_secs(300));
                }
            }
        });
    }

    async fn call_mqtt_once(&self, device: &str) -> R<()> {
        let (cookies, ua, user, _) = self.call_ids().ok_or_else(|| err("not connected"))?;
        let mut r = [0u8; 8];
        getrandom::getrandom(&mut r).map_err(err)?;
        let sid = u64::from_le_bytes(r) % ((1u64 << 53) - 1) + 1;
        // Ghost mode: not "chat on" (the web client's availability for chat).
        let ghost = self.inbox.setting("ghost").and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v["online"].as_bool()).unwrap_or(false);
        let username = json!({
            "a": ua, "asi": null, "aid": DGW_APP.parse::<i64>().unwrap_or_default(), "aids": null, "chat_on": !ghost,
            "cp": 3, "ct": "cookie_auth", "d": device, "dc": "", "ecp": 10, "fg": false, "gas": null, "mqtt_sid": "",
            "no_auto_fg": true, "p": null, "pack": [], "php_override": "", "pm": [], "s": sid, "st": [], "u": user,
        })
        .to_string();
        let mut ws = dgw::connect(MQTT_HOST, &format!("/chat?sid={sid}&cid={device}"), "https://www.instagram.com", &cookies, &ua).await.map_err(err)?;
        ws.send(WsMessage::binary(mqtt_connect(&username))).await.map_err(err)?;
        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let sig = Signaling::mqtt(tx, "instagram");
        let mut buf: Vec<u8> = Vec::new();
        let mut connected = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut ping = tokio::time::interval(Duration::from_secs(10));
        ping.tick().await;
        loop {
            tokio::select! {
                m = ws.next() => {
                    let Some(m) = m else { return Err(err("closed")) };
                    let m = m.map_err(err)?;
                    if m.is_close() {
                        return Err(err("closed by the server"));
                    }
                    buf.extend_from_slice(&m.as_payload()[..]);
                    for (typ, body) in mqtt_split(&mut buf).map_err(err)? {
                        match typ >> 4 {
                            2 => {
                                if body.len() < 2 || body[1] != 0 {
                                    return Err(err(format!("connection refused (code {})", body.get(1).copied().unwrap_or(255))));
                                }
                                connected = true;
                                ws.send(WsMessage::binary(mqtt_subscribe(1, MQTT_PUBSUB))).await.map_err(err)?;
                                mqtt_sigs().insert(self.slot, sig.clone());
                                log::info!("instagram call: edge-chat MQTT connected");
                            }
                            3 => {
                                if body.len() < 2 {
                                    continue;
                                }
                                let tl = u16::from_be_bytes([body[0], body[1]]) as usize;
                                if body.len() < 2 + tl {
                                    continue;
                                }
                                let topic = String::from_utf8_lossy(&body[2..2 + tl]).into_owned();
                                let mut rest = &body[2 + tl..];
                                if (typ >> 1) & 3 > 0 && rest.len() >= 2 {
                                    ws.send(WsMessage::binary(rpsig::mqtt_packet(0x40, &rest[..2]))).await.map_err(err)?;
                                    rest = &rest[2..];
                                }
                                if topic != MQTT_PUBSUB && topic != rpsig::MQTT_RTC_TOPIC {
                                    continue;
                                }
                                match decode_pubsub(rest).map(|b| Message::parse(&b)) {
                                    Some(Ok(m)) => {
                                        log::info!("instagram call: ← {} (MQTT {topic})", m.summary());
                                        self.on_call_signal(&sig, m);
                                    }
                                    Some(Err(e)) => log::info!("instagram call: MQTT {topic} message not read: {e}"),
                                    None => log::debug!("instagram call: MQTT {topic} publish of {} bytes without a call message", rest.len()),
                                }
                            }
                            _ => {}
                        }
                    }
                }
                out = rx.recv() => match out {
                    Some(p) if !p.is_empty() => ws.send(WsMessage::binary(p)).await.map_err(err)?,
                    _ => return Ok(()),
                },
                _ = ping.tick() => {
                    if !connected && tokio::time::Instant::now() > deadline {
                        return Err(err("no CONNACK"));
                    }
                    if connected {
                        ws.send(WsMessage::binary(vec![0xc0, 0])).await.map_err(err)?;
                    }
                    if self.lock().session.is_none() {
                        return Ok(());
                    }
                }
            }
        }
    }

    fn call_changed(&self, id: &str, reason: &str) {
        let (data, show) = {
            let c = calls();
            let Some(c) = c.get(id) else { return };
            (json!({ "id": id, "network": NET, "state": c.state, "name": c.name, "video": false, "outgoing": c.outgoing, "reason": reason, "audio": true }), c.show)
        };
        self.inbox.emit_call(NET, show, data);
    }

    fn set_call_state(&self, id: &str, state: &'static str) {
        {
            let mut c = calls();
            let Some(c) = c.get_mut(id) else { return };
            if c.state == state || c.state == "ended" {
                return;
            }
            c.state = state;
        }
        log::info!("instagram call: {state}");
        self.call_changed(id, "");
    }

    /// A request of ours, and its response.
    async fn call_request(&self, id: &str, kind: i64, body_id: i16, body: Struct, timeout: Duration) -> R<Message> {
        let sig = self.sig_for(id)?;
        let m = {
            let mut c = calls();
            let call = c.get_mut(id).ok_or_else(|| err("the call ended"))?;
            call.session.request(kind, body_id, Some(body))
        };
        let (tx, rx) = oneshot::channel();
        pending().insert(m.transaction(), tx);
        sig.send(&m).map_err(err)?;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(r)) => Ok(r),
            _ => {
                pending().remove(&m.transaction());
                Err(err(format!("Instagram didn't answer the call's {}", mw::type_name(kind))))
            }
        }
    }

    fn respond(&self, sig: &Signaling, id: &str, req: &Message, body_id: i16, body: Option<Struct>) {
        let m = {
            let mut c = calls();
            match c.get_mut(id) {
                Some(call) => call.session.response(req, body_id, body),
                None => return,
            }
        };
        let _ = sig.send(&m);
    }

    fn ack(&self, sig: &Signaling, id: &str, req: &Message) {
        let me = self.call_ids().map(|x| x.3).unwrap_or_default();
        let m = {
            let mut c = calls();
            match c.get_mut(id) {
                Some(call) => call.session.ack(req),
                None => mw::Session::new(&req.conference(), &req.server_info(), &me).ack(req),
            }
        };
        let _ = sig.send(&m);
    }

    /// One message of the signalling socket.
    fn on_call_signal(&self, sig: &Signaling, m: Message) {
        if m.is_response() {
            if let Some(tx) = pending().remove(&m.transaction()) {
                let _ = tx.send(m);
            }
            return;
        }
        let id = app_id(&m.conference());
        let late = ended().contains(&done_key(&m.conference(), &m.server_info()));
        let known = calls().get(&id).is_some_and(|c| c.session.server_info.is_empty() || c.session.server_info == m.server_info() || m.server_info().is_empty());
        if m.kind() == mw::RING && !late && !known {
            self.on_ring(sig, &id, &m);
            return;
        }
        if late || !known {
            if m.kind() == mw::RING {
                let me = self.call_ids().map(|x| x.3).unwrap_or_default();
                let _ = sig.send(&mw::Session::new(&m.conference(), &m.server_info(), &me).response(&m, mw::B_RING_RESPONSE, Some(mw::ring_response(mw::DEVICE_OK))));
            } else {
                self.ack(sig, &id, &m);
            }
            return;
        }
        match m.kind() {
            mw::RING => self.respond(sig, &id, &m, mw::B_RING_RESPONSE, Some(mw::ring_response(mw::DEVICE_OK))),
            mw::DISMISS => {
                self.ack(sig, &id, &m);
                let reason = m.body.sub(mw::B_DISMISS_REQUEST).map_or(0, |d| d.int(1));
                let joined = calls().get(&id).is_some_and(|c| c.joined);
                if reason == 1 && joined {
                    return; // "answered on another device" reaching the device that answered
                }
                let connected = calls().get(&id).is_some_and(|c| c.state == "connected");
                self.end_call(&id, if reason == 0 && connected { "hangup" } else { mw::dismiss_reason(reason) }, false);
            }
            mw::HANGUP => {
                self.ack(sig, &id, &m);
                self.end_call(&id, "hangup", false);
            }
            mw::SERVER_MEDIA_UPDATE => self.on_media_update(sig, &id, m),
            mw::CONFERENCE_STATE => self.on_conference_state(sig, &id, &m),
            mw::UPDATE => {
                let u = m.body.sub(mw::B_UPDATE_REQUEST).cloned().unwrap_or_default();
                self.respond(sig, &id, &m, mw::B_UPDATE_RESPONSE, Some(Struct::new().set(2, Value2::str(&u.string(2))).set(3, Value2::I32(u.int(3) as i32))));
            }
            _ => self.ack(sig, &id, &m),
        }
    }

    fn on_ring(&self, sig: &Signaling, id: &str, m: &Message) {
        let ring = match Ring::parse(m) {
            Ok(r) => r,
            Err(e) => {
                log::warn!("instagram call: {e}");
                return;
            }
        };
        let me = self.call_ids().map(|x| x.3).unwrap_or_default();
        let mut session = mw::Session::new(&ring.conference, &ring.server_info, &me);
        if ring.conference_type != 0 {
            session.conference_type = ring.conference_type;
        }
        let busy = calls().values().any(|c| c.state != "ended");
        let status = if busy { mw::DEVICE_IN_ANOTHER_CALL } else { mw::DEVICE_OK };
        let _ = sig.send(&session.response(m, mw::B_RING_RESPONSE, Some(mw::ring_response(status))));
        if busy {
            return;
        }
        let name = Some(ring.caller_name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.call_peer_name(&ring.caller));
        let thread = self.thread_of_peer(&ring.caller);
        let room = self.inbox.dm_room_of(NET, &self.me().unwrap_or_default(), &[], &ring.caller);
        let show = self.inbox.private.call_show(&room);
        let mut call = new_call(self.slot, session, name, false, ring.caller.clone(), thread, show);
        call.via_mqtt = sig.is_mqtt();
        calls().insert(id.to_string(), call);
        log::info!("instagram call: incoming");
        self.call_changed(id, "");
        let (me2, id2) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(RING_IN_TIMEOUT).await;
            if calls().get(&id2).is_some_and(|c| c.state == "ringing") {
                me2.end_call(&id2, "missed", false);
            }
        });
    }

    fn call_peer_name(&self, peer: &str) -> String {
        let uid = crate::inbox::Inbox::user_id(NET, peer);
        self.inbox.db().query_row("SELECT displayname FROM profile WHERE user_id=?", [&uid], |r| r.get::<_, String>(0)).unwrap_or_default()
    }

    /// The long thread ID of the 1:1 chat with someone (by messaging ID).
    fn thread_of_peer(&self, peer: &str) -> String {
        let uid = crate::inbox::Inbox::user_id(NET, peer);
        let portal: String = self
            .inbox
            .db()
            .query_row(
                "SELECT r.portal_id FROM room r JOIN member m ON m.room_id=r.room_id WHERE r.network=? AND r.is_dm=1 AND m.user_id=? LIMIT 1",
                rusqlite::params![NET, uid],
                |r| r.get(0),
            )
            .unwrap_or_default();
        Self::thread_long(&portal).to_string()
    }

    fn on_conference_state(&self, sig: &Signaling, id: &str, m: &Message) {
        self.ack(sig, id, m);
        let Some(r) = m.body.sub(mw::B_CONFERENCE_STATE_REQUEST) else { return };
        let (me, peer) = {
            let c = calls();
            let Some(c) = c.get(id) else { return };
            (c.session.self_id.clone(), c.peer.clone())
        };
        let mut state = -1;
        for (k, v) in r.entries(2) {
            let user = k.as_bytes().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default();
            if user.is_empty() || user == me || (!peer.is_empty() && user != peer) {
                continue;
            }
            state = v.as_struct().map_or(-1, |s| s.int(1));
        }
        match state {
            9 => {
                if let Some(c) = calls().get_mut(id) {
                    c.peer_up = true;
                }
                self.maybe_connected(id);
            }
            1 | 5 => {
                let (connected, outgoing) = calls().get(id).map(|c| (c.state == "connected", c.outgoing)).unwrap_or((false, false));
                if connected || outgoing {
                    self.end_call(id, "hangup", false);
                }
            }
            2 => self.end_call(id, "no answer", false),
            3 => self.end_call(id, "declined", false),
            4 => self.end_call(id, "unreachable", false),
            11 => self.end_call(id, "busy", false),
            _ => {}
        }
    }

    fn on_media_update(&self, sig: &Signaling, id: &str, m: Message) {
        let Some(r) = m.body.sub(mw::B_SERVER_MEDIA_UPDATE_REQUEST).cloned() else {
            self.ack(sig, id, &m);
            return;
        };
        let to = r.int(2);
        let mut offer = sdp::plain(r.sub(4));
        if offer.is_empty() {
            offer = sdp::plain(r.sub(14));
        }
        let mut answer = sdp::plain(r.sub(6));
        if answer.is_empty() {
            answer = sdp::plain(r.sub(9));
        }
        let delta = offer.is_empty() && answer.is_empty() && r.has(16);
        let (media, awaiting) = {
            let c = calls();
            let Some(c) = c.get(id) else { return };
            (c.media.clone(), c.awaiting_answer)
        };
        let mut awaiting = awaiting;
        if !answer.is_empty() && awaiting {
            if let Some(md) = &media {
                md.answer(&answer);
            }
            let deferred = {
                let mut c = calls();
                let Some(c) = c.get_mut(id) else { return };
                c.awaiting_answer = false;
                std::mem::take(&mut c.deferred)
            };
            awaiting = false;
            for d in deferred {
                self.on_media_update(sig, id, d);
            }
        }
        if (!offer.is_empty() || delta) && awaiting {
            if let Some(c) = calls().get_mut(id) {
                c.deferred.push(m);
            }
            return;
        }
        if delta
            && let Some(md) = &media {
                let remote = md.remote_sdp.lock().unwrap_or_else(|e| e.into_inner()).clone();
                match r.sub(16).map(|u| sdp::offer_from_delta(&remote, u)) {
                    Some(Ok(full)) => offer = full,
                    Some(Err(e)) => log::warn!("instagram call: delta SDP: {e}"),
                    None => {}
                }
            }
        if !offer.is_empty()
            && let Some(md) = &media {
                md.offer(&offer);
            }
        let (track, on, me) = {
            let c = calls();
            let Some(c) = c.get(id) else { return };
            (c.track.clone(), !c.muted, c.session.self_id.clone())
        };
        self.respond(sig, id, &m, mw::B_SERVER_MEDIA_UPDATE_RESPONSE, Some(mw::smu_response(to, &track, on, &me)));
    }

    fn maybe_connected(&self, id: &str) {
        let up = calls().get(id).is_some_and(|c| c.media_up && (!c.outgoing || c.peer_up));
        if up {
            self.set_call_state(id, "connected");
        }
    }

    /// Our JOIN, with the offer; the SFU's answer applied.
    async fn join(&self, id: &str, users_to_call: Vec<String>, trigger: &str) -> R<()> {
        let track = calls().get(id).map(|c| c.track.clone()).ok_or_else(|| err("the call ended"))?;
        let (offer, media, mut events) = rtc_audio::start("instagram", &track).await.map_err(err)?;
        let media = Arc::new(media);
        let (peer, thread, server_info) = {
            let mut c = calls();
            let c = c.get_mut(id).ok_or_else(|| err("the call ended"))?;
            c.media = Some(media.clone());
            (c.peer.clone(), c.thread.clone(), c.session.server_info.clone())
        };
        // Media events: up → MEDIA_CONNECTED told to the server; down → the call ends.
        let (me, id2) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            while let Some(e) = events.recv().await {
                match e {
                    MediaEvent::Connected => {
                        if let Some(c) = calls().get_mut(&id2) {
                            c.media_up = true;
                        }
                        let _ = me.call_request(&id2, mw::CLIENT_EVENT, mw::B_CLIENT_EVENT_REQUEST, mw::client_event_request(mw::CLIENT_EVENT_MEDIA_CONNECTED), Duration::from_secs(10)).await;
                        me.maybe_connected(&id2);
                    }
                    MediaEvent::Failed(why) => {
                        me.end_call(&id2, &why, true);
                        return;
                    }
                }
            }
        });
        let opt = |s: &str| if s.is_empty() { Value::Null } else { json!(s) };
        let joining = json!({
            "call_trigger": trigger, "group_thread_id": null, "ig_thread_id": opt(&thread), "link_url": null,
            "live_broadcast_id": null, "meeting_id": null, "peer_id": peer, "server_info_data": opt(&server_info),
        })
        .to_string();
        log::info!("instagram call: joining ({} to call)", users_to_call.len());
        let resp = self.call_request(id, mw::JOIN, mw::B_JOIN_REQUEST, mw::join_request(&offer, &track, &users_to_call, &joining), JOIN_TIMEOUT).await?;
        let status = resp.header.int(mw::H_STATUS_CODE);
        if status != 200 {
            return Err(err(format!("Instagram refused the call ({status}/{})", resp.header.int(mw::H_SUB_CODE))));
        }
        let jr = resp.body.sub(mw::B_JOIN_RESPONSE).cloned().unwrap_or_default();
        let answer = sdp::plain(jr.sub(1));
        {
            let mut c = calls();
            let c = c.get_mut(id).ok_or_else(|| err("the call ended"))?;
            c.joined = true;
            if c.session.server_info.is_empty() {
                c.session.server_info = resp.server_info();
            }
            c.awaiting_answer = answer.is_empty();
        }
        if answer.is_empty() {
            log::warn!("instagram call: JOIN accepted without a usable answer (compressed: {})", sdp::compressed(jr.sub(1)));
        } else {
            media.answer(&answer);
        }
        let reneg = sdp::plain(jr.sub(11));
        if !reneg.is_empty() && !answer.is_empty() {
            media.offer(&reneg);
        }
        let (me, id2) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            let _ = me.call_request(&id2, mw::SUBSCRIPTION, mw::B_SUBSCRIPTION_REQUEST, mw::dominant_speaker_subscription(), Duration::from_secs(10)).await;
        });
        let (me, id2) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(CONNECT_TIMEOUT).await;
            if calls().get(&id2).is_some_and(|c| !c.media_up && c.state != "ended") {
                me.end_call(&id2, "the call's media didn't connect", true);
            }
        });
        Ok(())
    }

    /// Calls the other person of a 1:1 chat.
    pub async fn start_call(&self, portal: &str, room: &str) -> R<String> {
        if calls().values().any(|c| c.state != "ended") {
            return Err(err("a call is already in progress"));
        }
        let (_, _, actor, me) = self.call_ids().ok_or_else(|| err("Instagram is not connected"))?;
        self.sig()?;
        let prefix = format!("@{NET}_");
        let peer: String = self
            .inbox
            .db()
            .query_row("SELECT user_id FROM member WHERE room_id=? AND user_id LIKE ? LIMIT 1", rusqlite::params![room, format!("{prefix}%")], |r| r.get::<_, String>(0))
            .map(|u| u.trim_start_matches(&prefix).split(':').next().unwrap_or_default().to_string())
            .map_err(|_| err("this chat's other person isn't known yet"))?;
        let thread = Self::thread_long(portal).to_string();
        let input = json!({ "input": { "ig_thread_id": thread, "peer_id": peer, "server_info_data": null, "actor_id": actor, "client_mutation_id": "1" } });
        let (d, errs) = self.graphql_full_at(DOC_ENTER_CALL, input, "/call/api/graphql/", "/call/").await?;
        let conference = d.pointer("/instagram_enter_call_mutation/room_id").and_then(Value::as_str).unwrap_or("").to_string();
        if !conference.contains(':') {
            return Err(err(if errs.is_empty() { "Instagram gave no call room".to_string() } else { format!("Instagram refused the call: {errs}") }));
        }
        let id = app_id(&conference);
        let name = self.call_peer_name(&peer);
        let show = self.inbox.private.call_show(room);
        let mut c = new_call(self.slot, mw::Session::new(&conference, "", &me), name, true, peer.clone(), thread, show);
        c.answered = true;
        calls().insert(id.clone(), c);
        self.call_changed(&id, "");
        let (me2, id2, peer2) = (self.clone(), id.clone(), peer);
        tokio::spawn(async move {
            if let Err(e) = me2.join(&id2, vec![peer2], "ig_lobby_start_call").await {
                log::warn!("instagram call: {e}");
                me2.end_call(&id2, &e.to_string(), true);
                return;
            }
            tokio::time::sleep(RING_OUT_TIMEOUT).await;
            if calls().get(&id2).is_some_and(|c| !c.peer_up && c.state != "ended") {
                me2.send_hangup(&id2, mw::HANGUP_NO_ANSWER).await;
                me2.end_call(&id2, "no answer", false);
            }
        });
        Ok(id)
    }

    pub async fn answer_call(&self, id: &str) -> R<()> {
        let (thread, peer, server_info) = {
            let mut c = calls();
            let c = c.get_mut(id).ok_or_else(|| err("this call ended"))?;
            if c.outgoing || c.answered || c.state != "ringing" {
                return Ok(());
            }
            c.answered = true;
            (c.thread.clone(), c.peer.clone(), c.session.server_info.clone())
        };
        self.set_call_state(id, "connecting");
        let me = self.clone();
        let id = id.to_string();
        tokio::spawn(async move {
            // The lobby page runs the enter-call mutation first (best effort).
            if !thread.is_empty()
                && let Some((_, _, actor, _)) = me.call_ids() {
                    let input = json!({ "input": { "ig_thread_id": thread, "peer_id": peer, "server_info_data": server_info, "actor_id": actor, "client_mutation_id": "1" } });
                    if let Err(e) = me.graphql_full_at(DOC_ENTER_CALL, input, "/call/api/graphql/", "/call/").await {
                        log::info!("instagram call: enter-call before answering: {e}");
                    }
                }
            if let Err(e) = me.join(&id, vec![], "ig_lobby_join_call").await {
                log::warn!("instagram call: {e}");
                me.end_call(&id, &e.to_string(), true);
            }
        });
        Ok(())
    }

    async fn send_hangup(&self, id: &str, reason: i32) {
        if let Err(e) = self.call_request(id, mw::HANGUP, mw::B_HANGUP_REQUEST, mw::hangup_request(reason), Duration::from_secs(4)).await {
            log::info!("instagram call: hangup not acknowledged: {e}");
        }
    }

    /// Declines a ringing call or hangs up.
    pub async fn decline_call(&self, id: &str) -> R<()> {
        let reason = match calls().get(id) {
            Some(c) if !c.answered && !c.outgoing => mw::HANGUP_IGNORE_CALL,
            Some(_) => mw::HANGUP_CALL,
            None => return Ok(()),
        };
        self.send_hangup(id, reason).await;
        self.end_call(id, if reason == mw::HANGUP_IGNORE_CALL { "declined" } else { "hangup" }, false);
        Ok(())
    }

    pub fn set_call_muted(&self, id: &str, muted: bool) {
        if let Some(c) = calls().get_mut(id) {
            c.muted = muted;
        }
    }

    fn end_call(&self, id: &str, reason: &str, tell_server: bool) {
        let (media, joined, key) = {
            let mut c = calls();
            let Some(c) = c.get_mut(id) else { return };
            if c.state == "ended" {
                return;
            }
            c.state = "ended";
            (c.media.take(), c.joined, done_key(&c.session.conference, &c.session.server_info))
        };
        if let Some(m) = media {
            m.stop();
        }
        ended().insert(key);
        if tell_server && joined {
            let (me, id2) = (self.clone(), id.to_string());
            tokio::spawn(async move {
                me.send_hangup(&id2, mw::HANGUP_CALL).await;
                calls().remove(&id2);
            });
        }
        log::info!("instagram call: ended ({reason})");
        self.call_changed(id, reason);
        if !(tell_server && joined) {
            calls().remove(id);
        }
    }
}

fn new_call(account: u32, session: mw::Session, name: String, outgoing: bool, peer: String, thread: String, show: CallShow) -> Call {
    Call {
        account,
        show,
        session,
        name,
        outgoing,
        state: "ringing",
        peer,
        thread,
        track: crate::instagram::uuid4(),
        media: None,
        answered: false,
        joined: false,
        peer_up: false,
        media_up: false,
        muted: false,
        awaiting_answer: false,
        via_mqtt: false,
        deferred: Vec::new(),
        pending_mic: Vec::new(),
        out: VecDeque::new(),
    }
}

fn mqtt_string(b: &mut Vec<u8>, s: &str) {
    b.extend_from_slice(&(s.len() as u16).to_be_bytes());
    b.extend_from_slice(s.as_bytes());
}

/// CONNECT as the web client: MQIsdp level 3, user name and clean session, its client ID.
fn mqtt_connect(username: &str) -> Vec<u8> {
    let mut b = Vec::new();
    mqtt_string(&mut b, "MQIsdp");
    b.extend_from_slice(&[3, 0x82]);
    b.extend_from_slice(&MQTT_KEEPALIVE.to_be_bytes());
    mqtt_string(&mut b, "mqttwsclient");
    mqtt_string(&mut b, username);
    rpsig::mqtt_packet(0x10, &b)
}

fn mqtt_subscribe(id: u16, topic: &str) -> Vec<u8> {
    let mut b = id.to_be_bytes().to_vec();
    mqtt_string(&mut b, topic);
    b.push(0);
    rpsig::mqtt_packet(0x82, &b)
}

/// The whole MQTT packets at the start of `buf` (type byte, body); an incomplete one stays.
fn mqtt_split(buf: &mut Vec<u8>) -> Result<Vec<(u8, Vec<u8>)>, String> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < buf.len() {
        let (mut n, mut mul, mut i) = (0usize, 1usize, at + 1);
        loop {
            let Some(&c) = buf.get(i) else {
                buf.drain(..at);
                return Ok(out);
            };
            n += (c & 0x7f) as usize * mul;
            mul *= 128;
            i += 1;
            if c & 0x80 == 0 {
                break;
            }
            if i - at > 5 {
                return Err("bad MQTT length".into());
            }
        }
        if n > MQTT_MAX {
            return Err("MQTT packet too large".into());
        }
        if buf.len() < i + n {
            break;
        }
        out.push((buf[at], buf[i..i + n].to_vec()));
        at = i + n;
    }
    buf.drain(..at);
    Ok(out)
}

/// The MW message of an MQTT call publish (instagram.com's IgSignalingListener): a Thrift
/// struct whose string holds {"binaryPayload": "<base64 MW>"}, possibly zlib-compressed; a
/// reply on /t_rtc_multi is an MQTT Thrift header then the MW message.
fn decode_pubsub(p: &[u8]) -> Option<Vec<u8>> {
    let zlib = p.len() > 2 && p[0] & 0x0f == 8 && (u16::from(p[0]) << 8 | u16::from(p[1])) % 31 == 0;
    let data = if zlib {
        use std::io::Read;
        let mut out = Vec::new();
        match flate2::read::ZlibDecoder::new(p).take(MQTT_MAX as u64).read_to_end(&mut out) {
            Ok(_) => out,
            Err(_) => p.to_vec(),
        }
    } else {
        p.to_vec()
    };
    if let Ok((s, tail)) = Struct::decode(&data) {
        if !tail.is_empty() && is_call_message(tail) {
            return Some(tail.to_vec());
        }
        for (_, v) in &s.fields {
            if let Some(mw) = v.as_bytes().and_then(binary_payload) {
                return Some(mw);
            }
        }
    }
    binary_payload(&data).or_else(|| is_call_message(&data).then_some(data))
}

/// For the fuzz test.
#[cfg(test)]
pub(crate) fn fuzz_pubsub(p: &[u8]) -> bool {
    decode_pubsub(p).is_some() | binary_payload(p).is_some()
}

fn is_call_message(b: &[u8]) -> bool {
    Message::parse(b).is_ok_and(|m| m.conference().starts_with("ROOM:"))
}

/// The base64 of a JSON "binaryPayload", decoded.
fn binary_payload(js: &[u8]) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let text = std::str::from_utf8(js).ok()?;
    let at = text.find("\"binaryPayload\"")? + "\"binaryPayload\"".len();
    let rest = text[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let b64 = rest[..rest.find('"')?].replace("\\/", "/");
    let e = base64::engine::general_purpose::STANDARD.decode(&b64)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&b64))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(&b64))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&b64))
        .ok()?;
    (!e.is_empty()).then_some(e)
}

#[cfg(test)]
mod mqtt_tests {
    use super::*;

    #[test]
    fn packets_split_across_reads() {
        let a = mqtt_subscribe(1, MQTT_PUBSUB);
        let big = rpsig::mqtt_packet(0x30, &vec![7u8; 300]);
        let mut buf = [a.clone(), big.clone()].concat();
        let tail = buf.split_off(a.len() + 10);
        let got = mqtt_split(&mut buf).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, 0x82);
        buf.extend_from_slice(&tail);
        let got = mqtt_split(&mut buf).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1.len(), 300);
        assert!(buf.is_empty());
    }

    #[test]
    fn pubsub_forms() {
        use base64::Engine as _;
        let m = mw::Session::new("ROOM:123", "info", "1").request(mw::RING, mw::B_RING_RESPONSE, None);
        let raw = m.encode();
        // An empty MQTT header then the message (a /t_rtc_multi reply).
        assert_eq!(decode_pubsub(&[&[0u8][..], &raw].concat()).unwrap(), raw);
        // The /pubsub form: field 2 holds the JSON.
        let js = format!("{{\"binaryPayload\":\"{}\"}}", base64::engine::general_purpose::STANDARD.encode(&raw));
        let s = Struct::new().set(2, Value2::str(&js)).encode();
        assert_eq!(decode_pubsub(&s).unwrap(), raw);
        // Compressed.
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&s).unwrap();
        assert_eq!(decode_pubsub(&z.finish().unwrap()).unwrap(), raw);
        assert!(decode_pubsub(b"hello").is_none());
    }
}
