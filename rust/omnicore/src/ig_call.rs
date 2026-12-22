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
/// How long hanging up waits for a JOIN on its way (a HANGUP before its answer is refused).
const JOIN_SETTLE: Duration = Duration::from_secs(4);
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
    /// The chat the call is with (its room ID, empty when there is none here).
    room: String,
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
    /// It rang over MQTT (instagram.com's edge-chat, or the app login's realtime): its requests
    /// go back that way (as instagram.com does).
    via_mqtt: bool,
    deferred: Vec<Message>,
    pending_mic: Vec<i16>,
    out: VecDeque<i16>,
    /// A video call: our video track's ID, whether our camera sends, and the others'
    /// pictures waiting for the app.
    video: bool,
    video_track: String,
    camera: bool,
    video_in: VecDeque<rtc_audio::VideoFrame>,
}

/// Pictures the app's decoder may be behind before the older ones are dropped.
const VIDEO_BEHIND: usize = 3;

fn calls() -> std::sync::MutexGuard<'static, HashMap<String, Call>> {
    static CALLS: OnceLock<Mutex<HashMap<String, Call>>> = OnceLock::new();
    CALLS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Each account's signalling socket (by slot).
fn sigs() -> std::sync::MutexGuard<'static, HashMap<u32, Signaling>> {
    static S: OnceLock<Mutex<HashMap<u32, Signaling>>> = OnceLock::new();
    S.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Each account's MQTT signalling (by slot), while connected: edge-chat's for a web login, the
/// realtime's for the app login.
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

/// Whether this call sends our camera (a video call with the camera on).
pub(crate) fn call_sends_video(id: &str) -> bool {
    calls().get(id).is_some_and(|c| c.video && c.camera && c.state != "ended")
}

/// The codec of a video call's pictures, both ways ("" for a voice call).
pub(crate) fn call_video_codec(id: &str) -> String {
    if calls().get(id).is_some_and(|c| c.video) { "h264".into() } else { String::new() }
}

/// Asks the others for a keyframe (the app's decoder lost the picture).
pub(crate) fn call_video_keyframe(id: &str) {
    if let Some(m) = calls().get(id).and_then(|c| c.media.clone()) {
        m.ask_keyframe();
    }
}

/// The others' next picture for the decoder (Annex-B), None when there is none yet. A decoder
/// that fell behind does not play the picture late: the pictures before the newest keyframe
/// waiting are dropped (and one is asked for when none is waiting).
pub(crate) fn call_video_receive(id: &str) -> Option<Vec<u8>> {
    let mut c = calls();
    let s = c.get_mut(id)?;
    let m = s.media.clone()?;
    {
        let mut rx = m.video_in.lock().unwrap_or_else(|e| e.into_inner());
        while let Ok(f) = rx.try_recv() {
            s.video_in.push_back(f);
        }
    }
    if s.video_in.len() > VIDEO_BEHIND {
        match s.video_in.iter().rposition(|f| f.keyframe) {
            Some(k) if k > 0 => {
                s.video_in.drain(..k);
            }
            Some(_) => {}
            None => m.ask_keyframe(),
        }
    }
    s.video_in.pop_front().map(|f| f.data)
}

/// Gives the call one of our camera's pictures (a full queue drops it rather than adding
/// delay). True when the next one should be a keyframe, as the app's encoder reads it.
pub(crate) fn call_video_send(id: &str, au: Vec<u8>) -> bool {
    let Some(m) = calls().get(id).filter(|c| c.video && c.camera).and_then(|c| c.media.clone()) else { return false };
    if let Some(tx) = &m.video_out {
        let _ = tx.try_send(au);
    }
    m.take_want_key()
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
    /// Whether the account runs as the Android app (no web session): its calls go over the
    /// app's signalling stream (ig/native/calls.rs).
    fn app_calls(&self) -> bool {
        self.native_mode() && self.lock().session.is_none()
    }

    /// Whether the account is connected, as the website or as the app.
    fn call_live(&self) -> bool {
        let native = self.native_mode();
        let i = self.lock();
        i.session.is_some() || (native && i.native.is_some())
    }

    /// The local id a caller is known by: the app's chats name people by their Instagram id,
    /// calls by their Facebook id (kept from the inbox, ig/native_sync.rs). As is on the web.
    fn call_local_peer(&self, caller: &str) -> String {
        if !self.app_calls() {
            return caller.to_string();
        }
        self.inbox
            .db()
            .query_row(
                "SELECT json_extract(extra, '$.igid') FROM profile WHERE user_id LIKE ? AND json_extract(extra, '$.fbid')=? LIMIT 1",
                rusqlite::params![format!("@{NET}_%"), caller],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| caller.to_string())
    }

    /// Our messaging ID (MW's user IDs), the socket's user and the calls' actor.
    fn call_ids(&self) -> Option<(String, String, String, String)> {
        if self.app_calls() {
            let me = self.own_id_kept("native.fbid").unwrap_or_default();
            let pk = self.inbox.setting(&self.skey("user_id")).unwrap_or_default();
            return (!me.is_empty()).then(|| (String::new(), String::new(), pk, me));
        }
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
            if me.app_calls() {
                me.app_call_signaling().await;
                return;
            }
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

    /// The app's signalling stream, kept open while the account is connected as the app; opened
    /// again after a drop (at once on a new network, else after a growing wait).
    async fn app_call_signaling(&self) {
        let mut wait = Duration::from_secs(5);
        let mut net = self.net_watch();
        loop {
            if !self.call_live() {
                sigs().remove(&self.slot);
                return;
            }
            let Some(n) = self.native() else { return };
            let fbid = match self.own_id_kept("native.fbid") {
                Some(f) => Ok(f),
                None => n.own_fbid().await.inspect(|f| self.keep_own_id("native.fbid", f)),
            };
            match fbid {
                Ok(fbid) => match n.open_call_stream(&fbid).await {
                    Ok((sig, mut rx)) => {
                        log::info!("instagram call: signalling connected (app)");
                        wait = Duration::from_secs(5);
                        sigs().insert(self.slot, sig.clone());
                        loop {
                            tokio::select! {
                                m = rx.recv() => match m {
                                    Some(m) => self.on_call_signal(&sig, m),
                                    None => break,
                                },
                                _ = tokio::time::sleep(Duration::from_secs(10)) => {
                                    if !self.call_live() {
                                        sig.close();
                                        break;
                                    }
                                }
                                _ = net.changed() => {
                                    sig.close();
                                    break;
                                }
                            }
                        }
                        sigs().remove(&self.slot);
                    }
                    Err(e) => log::warn!("instagram call: signalling not connected (app): {e}"),
                },
                Err(e) => log::warn!("instagram call: no Facebook id for the calls: {e}"),
            }
            if crate::client_id::wait_or_network(&mut net, crate::client_id::jitter(wait, 0.2)).await {
                wait = Duration::from_secs(5);
            } else {
                wait = (wait * 2).min(Duration::from_secs(300));
            }
        }
    }

    fn sig(&self) -> R<Signaling> {
        sigs().get(&self.slot).cloned().or_else(|| mqtt_sigs().get(&self.slot).cloned())
            .ok_or_else(|| err("Instagram's call connection isn't up yet: try again in a moment"))
    }

    /// The signalling a call's requests take: MQTT for a call that rang there, else the socket.
    /// The app login rings on both at once, whichever comes first: its requests take the
    /// stream, as the app's do, and MQTT only while the stream is down.
    fn sig_for(&self, id: &str) -> R<Signaling> {
        if self.app_calls() {
            return self.sig();
        }
        if calls().get(id).is_some_and(|c| c.via_mqtt)
            && let Some(s) = mqtt_sigs().get(&self.slot).cloned() {
                return Ok(s);
            }
        self.sig()
    }

    /// The app login's realtime connection as a call signalling (ig/native/realtime.rs), while
    /// it is up: calls that ring there answer back on it.
    pub(crate) fn set_app_call_mqtt(&self, sig: Option<Signaling>) {
        match sig {
            Some(s) => mqtt_sigs().insert(self.slot, s),
            None => mqtt_sigs().remove(&self.slot),
        };
    }

    /// A publish of the app login's realtime on /pubsub or /t_rtc_multi. Instagram rings the
    /// app's MQTT there (the same call messages as instagram.com's edge-chat /pubsub), every
    /// few seconds until a device answers, and sometimes not on the signalling stream at all:
    /// a call message goes to the calls as if the stream had brought it. False when the
    /// publish carries none.
    pub(crate) fn on_app_rtc_publish(&self, payload: &[u8]) -> bool {
        let Some(sig) = mqtt_sigs().get(&self.slot).cloned() else { return false };
        match decode_pubsub(payload).map(|b| Message::parse(&b)) {
            Some(Ok(m)) => {
                log::info!("instagram call: ← {} (app MQTT)", m.summary());
                self.on_call_signal(&sig, m);
                true
            }
            Some(Err(e)) => {
                log::info!("instagram call: app MQTT call message not read: {e}");
                false
            }
            None => false,
        }
    }

    /// Whether one of this account's calls is ringing or going on.
    pub(crate) fn call_in_progress(&self) -> bool {
        calls().values().any(|c| c.account == self.slot && c.state != "ended")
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
            (json!({ "id": id, "network": NET, "room": c.room, "state": c.state, "name": c.name, "video": c.video, "outgoing": c.outgoing, "reason": reason, "audio": true }), c.show)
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
        // The same ring again: Instagram repeats it every 5 s until a device answers, on the call
        // stream and on the realtime at once. Acknowledged, never a second call: neither for one
        // ringing here (it isn't "in another call") nor for one that already ended here (a hang-up
        // the server refused would otherwise ring it again and have it answered twice).
        let again = calls().get(id).is_some();
        let busy = !again && calls().iter().any(|(k, c)| k.as_str() != id && c.state != "ended");
        let status = if busy { mw::DEVICE_IN_ANOTHER_CALL } else { mw::DEVICE_OK };
        let _ = sig.send(&session.response(m, mw::B_RING_RESPONSE, Some(mw::ring_response(status))));
        if busy || again {
            return;
        }
        let local = self.call_local_peer(&ring.caller);
        let name = Some(ring.caller_name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.call_peer_name(&local));
        let thread = self.thread_of_peer(&local);
        let room = self.inbox.dm_room_of(NET, &self.me().unwrap_or_default(), &[], &local);
        let show = self.inbox.private.call_show(&room);
        let mut call = with_video(new_call(self.slot, session, name, false, ring.caller.clone(), thread, (show, room)), ring.video);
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
        if !offer.is_empty() {
            log::info!("instagram call: server offer media {}", sdp_summary(&offer));
        }
        if !offer.is_empty()
            && let Some(md) = &media {
                md.offer(&offer);
            }
        let (tracks, me) = {
            let c = calls();
            let Some(c) = c.get(id) else { return };
            (our_tracks(c), c.session.self_id.clone())
        };
        self.respond(sig, id, &m, mw::B_SERVER_MEDIA_UPDATE_RESPONSE, Some(mw::smu_response(to, &tracks, &me)));
    }

    fn maybe_connected(&self, id: &str) {
        let up = calls().get(id).is_some_and(|c| c.media_up && (!c.outgoing || c.peer_up));
        if up {
            self.set_call_state(id, "connected");
        }
    }

    /// Our JOIN, with the offer; the SFU's answer applied.
    /// Joins the call (and has `users_to_call` rung); its ID, which changes when the server's
    /// answer names the room a call placed without one goes on in.
    async fn join(&self, id: &str, users_to_call: Vec<String>, trigger: &str) -> R<String> {
        let (track, video) = calls().get(id).map(|c| (c.track.clone(), c.video.then(|| c.video_track.clone()))).ok_or_else(|| err("the call ended"))?;
        let (offer, media, mut events) = rtc_audio::start("instagram", &track, video.as_deref()).await.map_err(err)?;
        let media = Arc::new(media);
        let (peer, thread, server_info) = {
            let mut c = calls();
            let c = c.get_mut(id).ok_or_else(|| err("the call ended"))?;
            c.media = Some(media.clone());
            (c.peer.clone(), c.thread.clone(), c.session.server_info.clone())
        };
        // Media events: up → MEDIA_CONNECTED told to the server; down → the call ends. The
        // call is found by its track: a call placed without a room changes ID once it has one.
        let (me, track2) = (self.clone(), track.clone());
        tokio::spawn(async move {
            while let Some(e) = events.recv().await {
                let Some(id2) = calls().iter().find(|(_, c)| c.track == track2).map(|(k, _)| k.clone()) else { return };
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
        let tracks = calls().get(id).map(our_tracks).unwrap_or_default();
        let body = mw::join_request(&offer, &tracks, &users_to_call, &joining);
        let resp = self.call_request(id, mw::JOIN, mw::B_JOIN_REQUEST, body, JOIN_TIMEOUT).await?;
        let status = resp.header.int(mw::H_STATUS_CODE);
        let placed = calls().get(id).is_some_and(|c| c.session.conference.is_empty());
        if placed {
            // What the answer to a JOIN without a room looks like (fields and sizes only).
            log::info!("instagram call: JOIN answer header {}", sdp::shape(&resp.header));
            log::info!("instagram call: JOIN answer body {}", sdp::shape(&resp.body));
        }
        if status != 200 {
            return Err(err(format!("Instagram refused the call ({status}/{})", resp.header.int(mw::H_SUB_CODE))));
        }
        // A call placed without a room: the answer names it, and the call goes by it.
        let id = if placed {
            let conference = resp.conference();
            if conference.is_empty() {
                return Err(err("Instagram gave no call room"));
            }
            log::info!("instagram call: room given ({})", conference.split(':').next().unwrap_or(""));
            let new_id = app_id(&conference);
            let mut c = calls();
            let mut call = c.remove(id).ok_or_else(|| err("the call ended"))?;
            call.session.conference = conference;
            c.insert(new_id.clone(), call);
            new_id
        } else {
            id.to_string()
        };
        let id = id.as_str();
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
        log::info!("instagram call: answer media {}", sdp_summary(&answer));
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
        Ok(id.to_string())
    }

    /// Calls the other person of a 1:1 chat.
    pub async fn start_call(&self, portal: &str, room: &str, video: bool) -> R<String> {
        if self.app_calls() {
            return self.start_app_call(room, video).await;
        }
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
        let mut c = with_video(new_call(self.slot, mw::Session::new(&conference, "", &me), name, true, peer.clone(), thread, (show, room.to_string())), video);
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

    /// Calls the other person of a 1:1 chat with the Android app's login. The app asks for no
    /// room: its call engine sends the JOIN without a conference name, naming whom to call
    /// (by Facebook id), and the server's answer names the room the call goes on in.
    async fn start_app_call(&self, room: &str, video: bool) -> R<String> {
        if calls().values().any(|c| c.state != "ended") {
            return Err(err("a call is already in progress"));
        }
        let (_, _, _, me) = self.call_ids().ok_or_else(|| err("Instagram is not connected"))?;
        if me.is_empty() {
            return Err(err("Instagram calls aren't ready yet"));
        }
        self.sig()?;
        let prefix = format!("@{NET}_");
        // (Outside the query: `me()` reads the database too.)
        let own = crate::inbox::Inbox::user_id(NET, &self.me().unwrap_or_default());
        let (pk, fbid): (String, String) = self
            .inbox
            .db()
            .query_row(
                "SELECT m.user_id, coalesce(json_extract(p.extra, '$.fbid'), '') FROM member m LEFT JOIN profile p ON p.user_id = m.user_id
                 WHERE m.room_id=? AND m.user_id LIKE ? AND m.user_id <> ? LIMIT 1",
                rusqlite::params![room, format!("{prefix}%"), own],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .map(|(u, f)| (u.trim_start_matches(&prefix).split(':').next().unwrap_or_default().to_string(), f))
            .map_err(|_| err("this chat's other person isn't known yet"))?;
        if fbid.is_empty() {
            return Err(err("this person can't be called yet (their chat hasn't been read again since the update)"));
        }
        let thread = self.thread_of_peer(&pk);
        let name = self.call_peer_name(&pk);
        let show = self.inbox.private.call_show(room);
        let pending = app_id(&format!("pending:{}", crate::instagram::uuid4()));
        let mut c = with_video(new_call(self.slot, mw::Session::new("", "", &me), name, true, fbid.clone(), thread, (show, room.to_string())), video);
        c.answered = true;
        calls().insert(pending.clone(), c);
        // The app is on screen when it places a call: the realtime says so before the JOIN
        // (a device in the background had its JOIN left unanswered).
        if self.app_foreground_now() {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        let id = match self.join(&pending, vec![fbid], "ig_lobby_start_call").await {
            Ok(id) => id,
            Err(e) => {
                calls().remove(&pending);
                return Err(e);
            }
        };
        self.call_changed(&id, "");
        let (me2, id2) = (self.clone(), id.clone());
        tokio::spawn(async move {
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
            // The lobby page runs the enter-call mutation first (best effort); the app does not.
            if !thread.is_empty()
                && !me.app_calls()
                && let Some((_, _, actor, _)) = me.call_ids() {
                    let input = json!({ "input": { "ig_thread_id": thread, "peer_id": peer, "server_info_data": server_info, "actor_id": actor, "client_mutation_id": "1" } });
                    if let Err(e) = me.graphql_full_at(DOC_ENTER_CALL, input, "/call/api/graphql/", "/call/").await {
                        log::info!("instagram call: enter-call before answering: {e}");
                    }
                }
            // As for a call placed: the app is on screen when it answers.
            if me.app_calls() {
                me.app_foreground_now();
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
        // Answered but still joining: Instagram refuses a HANGUP from a device that isn't in the
        // call yet (401/6014) and goes on ringing. The JOIN's answer first, for a moment.
        let until = tokio::time::Instant::now() + JOIN_SETTLE;
        while calls().get(id).is_some_and(|c| c.answered && !c.outgoing && !c.joined && c.state != "ended") && tokio::time::Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        self.send_hangup(id, reason).await;
        self.end_call(id, if reason == mw::HANGUP_IGNORE_CALL { "declined" } else { "hangup" }, false);
        Ok(())
    }

    /// Our camera on or off in a video call: off, our picture stops (and the server hears so
    /// at its next media update); a voice call can't turn to video yet.
    pub fn set_call_camera(&self, id: &str, on: bool) -> R<()> {
        let mut c = calls();
        let c = c.get_mut(id).ok_or_else(|| err("this call has ended"))?;
        if !c.video {
            return Err(err("an Instagram voice call can't turn to video yet"));
        }
        c.camera = on;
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

/// An SDP's media sections in short (kind, port, direction, codecs): no addresses or keys.
fn sdp_summary(sdp: &str) -> String {
    sdp.split("\nm=")
        .skip(1)
        .map(|m| {
            let first = m.lines().next().unwrap_or("");
            let kind_port: Vec<&str> = first.split(' ').take(2).collect();
            let dir = m.lines().find(|l| matches!(l.trim(), "a=sendrecv" | "a=recvonly" | "a=sendonly" | "a=inactive")).unwrap_or("").trim().trim_start_matches("a=");
            let codecs: Vec<&str> = m.lines().filter_map(|l| l.strip_prefix("a=rtpmap:")).filter_map(|l| l.split(' ').nth(1)).collect();
            format!("[{} {} {} {}]", kind_port.join(" "), dir, codecs.join(","), m.lines().any(|l| l.starts_with("a=simulcast")).then_some("simulcast").unwrap_or(""))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Our tracks, as the JOIN and the media update answers describe them: the microphone (off
/// when muted), and the camera in a video call.
fn our_tracks(c: &Call) -> Vec<mw::Track> {
    let mut t = vec![mw::Track::audio(&c.track, !c.muted)];
    if c.video {
        t.push(mw::Track::video(&c.video_track, c.camera));
    }
    t
}

/// Makes a call a video call: a video track of ours, the camera on.
fn with_video(mut c: Call, video: bool) -> Call {
    if video {
        c.video = true;
        c.video_track = crate::instagram::uuid4();
        c.camera = true;
    }
    c
}

fn new_call(account: u32, session: mw::Session, name: String, outgoing: bool, peer: String, thread: String, (show, room): (CallShow, String)) -> Call {
    Call {
        account,
        show,
        room,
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
        video: false,
        video_track: String::new(),
        camera: false,
        video_in: VecDeque::new(),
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

/// The base64 of a JSON "binaryPayload", decoded. The JSON may sit as a string inside another
/// JSON (the app's /pubsub wraps its events so): its quotes and slashes then come escaped.
fn binary_payload(js: &[u8]) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let text = String::from_utf8_lossy(js);
    let quotes = |c: char| c == '\\' || c == '"' || c.is_whitespace();
    let mut from = 0;
    while let Some(at) = text[from..].find("binaryPayload") {
        from += at + "binaryPayload".len();
        let Some(rest) = text[from..].trim_start_matches(quotes).strip_prefix(':') else { continue };
        let rest = rest.trim_start_matches(quotes);
        let b64: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || "+/=_-\\".contains(*c))
            .filter(|c| *c != '\\')
            .collect();
        let e = base64::engine::general_purpose::STANDARD.decode(&b64)
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&b64))
            .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(&b64))
            .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&b64));
        if let Ok(e) = e
            && !e.is_empty()
        {
            return Some(e);
        }
    }
    None
}

#[cfg(test)]
mod mqtt_tests {

    /// Connects the test account as the Android app and shows it active only while its chat
    /// with `IG_LIVE_CALL` (a username) is "open": closed for 40 s, open for 60 s, closed for
    /// 60 s, printing each phase and what the realtime publishes. Prints no names. Run with:
    ///   IG_LIVE_DIR=... IG_LIVE_CALL=test_account cargo test --lib ig::call::mqtt_tests::live_app_presence -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "changes the account's presence on the live Instagram servers"]
    async fn live_app_presence() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        struct Err2;
        impl log::Log for Err2 {
            fn enabled(&self, _: &log::Metadata) -> bool {
                true
            }
            fn log(&self, r: &log::Record) {
                let a = r.args().to_string();
                if a.contains("shown active") || a.contains("realtime: connected") {
                    eprintln!("[{}] {}", r.level(), a);
                }
            }
            fn flush(&self) {}
        }
        let _ = log::set_logger(&Err2).map(|()| log::set_max_level(log::LevelFilter::Info));
        let (Ok(dir), Ok(who)) = (std::env::var("IG_LIVE_DIR"), std::env::var("IG_LIVE_CALL")) else { return println!("(set IG_LIVE_DIR and IG_LIVE_CALL)") };
        let inbox = Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, 0);
        ig.set_native_mode(true);
        println!("ghost online: {:?}", ig.inbox.setting("ghost"));
        crate::inbox::set_viewing_room("");
        if let Err(e) = ig.connect(None).await {
            return println!("CONNECT error: {e}");
        }
        let room: Option<String> = ig
            .inbox
            .db()
            .query_row(
                "SELECT r.room_id FROM room r JOIN member m ON m.room_id=r.room_id JOIN profile p ON p.user_id=m.user_id
                 WHERE r.network=? AND r.is_dm=1 AND json_extract(p.extra,'$.username')=? LIMIT 1",
                rusqlite::params![NET, who],
                |r| r.get(0),
            )
            .ok();
        let Some(room) = room else {
            ig.disconnect();
            return println!("no 1:1 chat with that person here");
        };
        let t0 = tokio::time::Instant::now();
        println!("PHASE 1 ({} s): chat closed, should NOT show active", t0.elapsed().as_secs());
        tokio::time::sleep(Duration::from_secs(40)).await;
        crate::inbox::set_viewing_room(&room);
        println!("PHASE 2 ({} s): chat open, should show active", t0.elapsed().as_secs());
        tokio::time::sleep(Duration::from_secs(60)).await;
        crate::inbox::set_viewing_room("");
        println!("PHASE 3 ({} s): chat closed again, should stop showing active", t0.elapsed().as_secs());
        tokio::time::sleep(Duration::from_secs(60)).await;
        println!("END ({} s)", t0.elapsed().as_secs());
        ig.disconnect();
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    /// Connects the test account as the Android app and calls `IG_LIVE_CALL` (a username,
    /// test_account for our checks) from their 1:1 chat; prints the call's states for up to 45
    /// s (silence sent once connected, 15 s), then hangs up. Prints no names or ids. Run with:
    ///   IG_LIVE_DIR=... IG_LIVE_CALL=test_account cargo test --lib ig::call::mqtt_tests::live_app_place_call -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "places a call on the live Instagram servers"]
    async fn live_app_place_call() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        struct Err2;
        impl log::Log for Err2 {
            fn enabled(&self, m: &log::Metadata) -> bool {
                let t = m.target();
                t.contains("call") || t.contains("rtc") || t.contains("rpsig") || t.contains("sdp")
            }
            fn log(&self, r: &log::Record) {
                let a = r.args().to_string();
                if self.enabled(r.metadata()) || a.contains("call") {
                    eprintln!("[{}] {} {}", r.level(), r.target(), a.chars().take(400).collect::<String>());
                }
            }
            fn flush(&self) {}
        }
        let _ = log::set_logger(&Err2).map(|()| log::set_max_level(log::LevelFilter::Debug));
        let (Ok(dir), Ok(who)) = (std::env::var("IG_LIVE_DIR"), std::env::var("IG_LIVE_CALL")) else { return println!("(set IG_LIVE_DIR and IG_LIVE_CALL)") };
        let inbox = Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, 0);
        ig.set_native_mode(true);
        if let Err(e) = ig.connect(None).await {
            return println!("CONNECT error: {e}");
        }
        let up = tokio::time::Instant::now() + Duration::from_secs(30);
        while !sigs().contains_key(&ig.slot) && tokio::time::Instant::now() < up {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        let room: Option<String> = ig
            .inbox
            .db()
            .query_row(
                "SELECT r.room_id FROM room r JOIN member m ON m.room_id=r.room_id JOIN profile p ON p.user_id=m.user_id
                 WHERE r.network=? AND r.is_dm=1 AND json_extract(p.extra,'$.username')=? LIMIT 1",
                rusqlite::params![NET, who],
                |r| r.get(0),
            )
            .ok();
        let Some(room) = room else {
            ig.disconnect();
            return println!("no 1:1 chat with that person here");
        };
        println!("stream up {}, calling", sigs().contains_key(&ig.slot));
        let video = std::env::var("IG_LIVE_VIDEO").as_deref() == Ok("1");
        let id = match ig.start_call("", &room, video).await {
            Ok(id) => {
                println!("PLACED: room given {}", !id.contains("pending:"));
                id
            }
            Err(e) => {
                ig.disconnect();
                return println!("CALL error: {e}");
            }
        };
        let silence = vec![0u8; FRAME * 2];
        let mut last = "";
        let mut connected_at = None;
        let end = tokio::time::Instant::now() + Duration::from_secs(if video { 60 } else { 45 });
        while tokio::time::Instant::now() < end {
            let _ = call_audio(&id, &silence);
            let state = calls().get(&id).map(|c| c.state).unwrap_or("gone");
            if state != last {
                println!("state: {state}");
                last = state;
            }
            if state == "connected" && connected_at.is_none() {
                connected_at = Some(tokio::time::Instant::now());
                if video {
                    video_pump(&id, 25).await;
                    break;
                }
            }
            if state == "ended" || state == "gone" || connected_at.is_some_and(|t| t.elapsed() > Duration::from_secs(15)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let _ = ig.decline_call(&id).await;
        println!("hung up");
        tokio::time::sleep(Duration::from_secs(2)).await;
        ig.disconnect();
    }

    /// Connects the test account as the Android app, waits up to `IG_LIVE_WAIT_S` seconds
    /// (default 300) for a call to ring on the app's stream, and prints whether the caller's
    /// name and chat were found. With `IG_LIVE_ANSWER=1` it answers (sending silence), prints
    /// the call's states for 20 s, then hangs up. Prints no names. Run with:
    ///   IG_LIVE_DIR=... IG_LIVE_ANSWER=1 cargo test --lib ig::call::mqtt_tests::live_app_call -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "takes a call on the live Instagram servers"]
    async fn live_app_call() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else { return println!("(set IG_LIVE_DIR)") };
        let wait: u64 = std::env::var("IG_LIVE_WAIT_S").ok().and_then(|s| s.parse().ok()).unwrap_or(300);
        let answer = std::env::var("IG_LIVE_ANSWER").as_deref() == Ok("1");
        // The call engine's log lines (message kinds and states, no text) on stderr.
        struct Err2;
        impl log::Log for Err2 {
            fn enabled(&self, m: &log::Metadata) -> bool {
                let t = m.target();
                t.contains("call") || t.contains("rtc") || t.contains("rpsig") || t.contains("mw") || t.contains("sdp")
            }
            fn log(&self, r: &log::Record) {
                let a = r.args().to_string();
                if self.enabled(r.metadata()) || a.contains("call") {
                    eprintln!("[{}] {} {}", r.level(), r.target(), a.chars().take(300).collect::<String>());
                }
            }
            fn flush(&self) {}
        }
        let _ = log::set_logger(&Err2).map(|()| log::set_max_level(log::LevelFilter::Debug));
        let inbox = Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox, 0);
        ig.set_native_mode(true);
        if let Err(e) = ig.connect(None).await {
            return println!("CONNECT error: {e}");
        }
        let until = tokio::time::Instant::now() + Duration::from_secs(wait);
        let mut said_up = false;
        let id = loop {
            if tokio::time::Instant::now() > until {
                ig.disconnect();
                return println!("no call in {wait} s");
            }
            if !said_up && sigs().contains_key(&ig.slot) {
                said_up = true;
                println!("call stream up: call the account now");
            }
            let ringing = calls().iter().find(|(_, c)| c.account == ig.slot && c.state == "ringing").map(|(k, c)| (k.clone(), !c.name.is_empty(), !c.thread.is_empty()));
            if let Some((id, named, thread)) = ringing {
                println!("RINGING: caller named {named}, chat found {thread}");
                break id;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        };
        if answer {
            match ig.answer_call(&id).await {
                Ok(()) => println!("answer: sent"),
                Err(e) => println!("ANSWER error: {e}"),
            }
            let silence = vec![0u8; FRAME * 2];
            let mut last = "";
            let video = calls().get(&id).is_some_and(|c| c.video);
            println!("video call: {video}");
            let end = tokio::time::Instant::now() + Duration::from_secs(if video { 40 } else { 20 });
            while tokio::time::Instant::now() < end {
                let _ = call_audio(&id, &silence);
                let state = calls().get(&id).map(|c| c.state).unwrap_or("gone");
                if state != last {
                    println!("state: {state}");
                    last = state;
                }
                if state == "ended" || state == "gone" {
                    break;
                }
                if state == "connected" && video {
                    video_pump(&id, 25).await;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let _ = ig.decline_call(&id).await;
            println!("hung up");
        } else {
            let end = tokio::time::Instant::now() + Duration::from_secs(60);
            while tokio::time::Instant::now() < end && calls().get(&id).is_some_and(|c| c.state == "ringing") {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            println!("after ringing: {}", calls().get(&id).map(|c| c.state).unwrap_or("gone"));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        ig.disconnect();
    }

    use super::*;

    /// A video call's pictures for `secs` seconds: a plain green picture of ours (H.264, 15
    /// fps, as the app's encoder would give it) while our camera sends, and a count of the
    /// others' pictures and keyframes. Prints counts only.
    async fn video_pump(id: &str, secs: u64) {
        use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, Profile, RateControlMode, UsageType};
        use openh264::formats::{RgbaSliceU8, YUVBuffer};
        let (w, h) = (320usize, 240usize);
        let green: Vec<u8> = std::iter::repeat_n([40u8, 170, 90, 255], w * h).flatten().collect();
        let yuv = YUVBuffer::from_rgb_source(RgbaSliceU8::new(&green, (w, h)));
        let cfg = EncoderConfig::new()
            .bitrate(BitRate::from_bps(300_000))
            .max_frame_rate(FrameRate::from_hz(15.0))
            .usage_type(UsageType::CameraVideoRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .profile(Profile::Baseline);
        let mut enc = Encoder::with_api_config(openh264::OpenH264API::from_source(), cfg).unwrap();
        let silence = vec![0u8; FRAME * 2];
        let (mut sent, mut got, mut keys, mut asked) = (0, 0, 0, 0);
        let mut next_pic = tokio::time::Instant::now();
        let end = tokio::time::Instant::now() + Duration::from_secs(secs);
        while tokio::time::Instant::now() < end && calls().get(id).is_some_and(|c| c.state != "ended") {
            let _ = call_audio(id, &silence);
            if tokio::time::Instant::now() >= next_pic {
                next_pic += Duration::from_millis(66);
                if call_sends_video(id) && let Ok(bits) = enc.encode(&yuv) {
                    let au = bits.to_vec();
                    if !au.is_empty() {
                        sent += 1;
                        if call_video_send(id, au) {
                            asked += 1;
                            enc.force_intra_frame();
                        }
                    }
                }
            }
            while let Some(f) = call_video_receive(id) {
                got += 1;
                if f.windows(5).any(|x| x[..4] == [0, 0, 0, 1] && matches!(x[4] & 0x1f, 5 | 7)) {
                    keys += 1;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        println!("VIDEO: codec {:?}, {sent} pictures sent ({asked} keyframes asked), {got} received ({keys} with a keyframe)", call_video_codec(id));
    }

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
        // The JSON as a string inside another JSON (quotes and slashes escaped), in a Thrift
        // {1: topic, 2: JSON} as the app's /pubsub carries its events.
        let b64 = base64::engine::general_purpose::STANDARD.encode(&raw).replace('/', "\\/");
        let outer = format!("{{\"event\":\"patch\",\"data\":[{{\"op\":\"add\",\"value\":\"{{\\\"binaryPayload\\\":\\\"{b64}\\\"}}\"}}]}}");
        let s = Struct::new().set(1, Value2::str("/rtc")).set(2, Value2::str(&outer)).encode();
        assert_eq!(decode_pubsub(&s).unwrap(), raw);
    }

    #[test]
    fn app_mqtt_call_publishes() {
        let m = mw::Session::new("ROOM:123", "info", "1").request(mw::RING, mw::B_RING_RESPONSE, None);
        let raw = m.encode();
        // instagram.com's edge-chat form is unchanged: /t_rtc_multi, packet ID, 0, the message.
        let web = rpsig::mqtt_rtc_publish(rpsig::MQTT_RTC_TOPIC, 7, &raw, false);
        let mut buf = web.clone();
        let got = mqtt_split(&mut buf).unwrap();
        assert_eq!(got[0].0, 0x32);
        let body = &got[0].1;
        let tl = u16::from_be_bytes([body[0], body[1]]) as usize;
        assert_eq!(&body[2..2 + tl], rpsig::MQTT_RTC_TOPIC.as_bytes());
        assert_eq!(&body[2 + tl..4 + tl], &7u16.to_be_bytes());
        assert_eq!(&body[4 + tl..], &[&[0u8][..], &raw].concat()[..]);
        // The app's MQTToT names the topic by its number and takes the payload compressed;
        // what comes back on /pubsub in that form is read as the same message.
        let app = rpsig::mqtt_rtc_publish(crate::ig::native::mqtt::topic::RTC_MULTI, 8, &raw, true);
        let mut buf = app.clone();
        let got = mqtt_split(&mut buf).unwrap();
        let body = &got[0].1;
        let tl = u16::from_be_bytes([body[0], body[1]]) as usize;
        assert_eq!(&body[2..2 + tl], b"98");
        let payload = &body[4 + tl..];
        assert_eq!(payload[0], 0x78);
        assert_eq!(decode_pubsub(payload).unwrap(), raw);
        assert_eq!(Message::parse(&decode_pubsub(payload).unwrap()).unwrap().conference(), "ROOM:123");
    }
}
