//! Discord calls in DMs and group DMs: ringing and answering on the main gateway, then the
//! voice connection of dc_voice.rs, with DAVE's MLS group (the `davey` crate, MIT, built on
//! OpenMLS) and Opus (the `opus-pure` crate, BSD-3) behind the app's 16 kHz `call_audio`.
//!
//! The gateway's side: op 4 joins (or leaves) the DM's call, POST …/call/ring rings the
//! others; CALL_CREATE / CALL_UPDATE / CALL_DELETE say who rings and when the call ends;
//! VOICE_STATE_UPDATE gives our voice session (and says who is in the call), and
//! VOICE_SERVER_UPDATE the voice server and its token.
//!
//! The voice server's side (DAVE, daveprotocol.com): on the session description (op 4) a DAVE
//! session is made and our key package sent (op 26). The server sends the external sender
//! (25), proposals (27: we commit them, 28), commits (29) and welcomes (30) each with a
//! transition ID; a prepared transition is announced ready (23) and switched to on execute (22).
//! A commit or welcome that can't be used is reported (31) and the session starts over.
//!
//! A server's voice channel is joined the same way (op 4 with the server's ID, no ringing):
//! its call has the server set, and its voice server comes with the server's ID.
//!
//! Written blind from the protocol's documentation: not tried against Discord yet.

use std::collections::{HashMap, HashSet, VecDeque};
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio_websockets::Message as WsMessage;

use super::{Dc, R, err};
use crate::dc_voice::{self, Event, Handshake, VoiceServer};

/// Calls' IDs for the app: "dc:" and the DM's channel.
const PREFIX: &str = "dc:";
const NET: &str = "discord";
/// 20 ms at 16 kHz, the app's audio rate (Opus codes it as is; RTP still counts 48 kHz).
const FRAME: usize = 320;
const RATE: i32 = 16_000;
/// At most this much of someone's sound waits to be played (300 ms).
const MAX_QUEUE: usize = 4_800;
/// An outgoing call nobody answers is hung up after this.
const RING_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) fn is_call(id: &str) -> bool {
    id.starts_with(PREFIX)
}

fn app_id(channel: &str) -> String {
    format!("{PREFIX}{channel}")
}

fn channel_of(id: &str) -> &str {
    id.strip_prefix(PREFIX).unwrap_or(id)
}

struct Call {
    account: u32,
    channel: String,
    /// A server's voice channel: the server (None for a DM's call).
    guild: Option<String>,
    name: String,
    outgoing: bool,
    state: &'static str,
    /// We asked to be in the call (op 4 sent).
    joined: bool,
    session_id: Option<String>,
    server: Option<VoiceServer>,
    /// The voice connection runs (its stop switch).
    stop: Option<watch::Sender<bool>>,
    /// The voice server gave the session (media can flow).
    voice_ready: bool,
    /// Others in the call now, and whether anyone was (for "they left").
    others: HashSet<String>,
    had_others: bool,
    muted: bool,
    mic: Option<mpsc::Sender<Vec<i16>>>,
    pending_mic: Vec<i16>,
    speaker: Option<mpsc::Receiver<Vec<i16>>>,
    out: VecDeque<i16>,
    /// The DAVE privacy code (shown on the call screen, as the official apps do).
    code: String,
    /// How the private space lets it show (decided as it rings).
    show: crate::private_space::CallShow,
}

fn calls() -> std::sync::MutexGuard<'static, HashMap<String, Call>> {
    static CALLS: OnceLock<Mutex<HashMap<String, Call>>> = OnceLock::new();
    CALLS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// The account slot a call is on.
pub(crate) fn call_account(id: &str) -> Option<u32> {
    calls().get(id).map(|c| c.account)
}

/// 16 kHz mono PCM in (the microphone), the same amount out (the others, mixed).
pub(crate) fn call_audio(id: &str, mic: &[u8]) -> Option<Vec<u8>> {
    let mut c = calls();
    let s = c.get_mut(id)?;
    if s.state == "ended" {
        return None;
    }
    let samples: Vec<i16> = mic.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    let wanted = if samples.is_empty() { FRAME } else { samples.len() };
    if let Some(tx) = &s.mic {
        if s.muted {
            s.pending_mic.extend(std::iter::repeat_n(0, samples.len()));
        } else {
            s.pending_mic.extend_from_slice(&samples);
        }
        while s.pending_mic.len() >= FRAME {
            let frame: Vec<i16> = s.pending_mic.drain(..FRAME).collect();
            let _ = tx.try_send(frame);
        }
    }
    if let Some(rx) = &mut s.speaker {
        while let Ok(f) = rx.try_recv() {
            s.out.extend(f);
        }
        while s.out.len() > MAX_QUEUE {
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

impl Dc {
    /// Sends a message on the main gateway (op 4 and the like).
    fn gateway_send(&self, v: Value) -> R<()> {
        let tx = self.gw.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let tx = tx.ok_or_else(|| err("Discord isn't connected right now"))?;
        tx.send(v.to_string()).map_err(|_| err("Discord isn't connected right now"))
    }

    fn call_changed(&self, id: &str, reason: &str) {
        let (data, show) = {
            let c = calls();
            let Some(c) = c.get(id) else { return };
            let data = json!({
                "id": id, "network": NET, "state": c.state, "name": c.name, "video": false, "outgoing": c.outgoing,
                "reason": reason, "emojis": c.code, "audio": true,
            });
            (data, c.show)
        };
        self.inbox.emit_call(NET, show, data);
    }

    fn set_call_state(&self, id: &str, state: &'static str, reason: &str) {
        {
            let mut c = calls();
            let Some(c) = c.get_mut(id) else { return };
            if c.state == state || c.state == "ended" {
                return;
            }
            c.state = state;
        }
        log::info!("discord call: {state}");
        self.call_changed(id, reason);
    }

    fn chat_name(&self, channel: &str) -> String {
        self.room_of_channel(channel)
            .and_then(|room| self.inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [&room], |r| r.get::<_, String>(0)).ok())
            .unwrap_or_default()
    }

    fn new_call(&self, channel: &str, outgoing: bool, state: &'static str) -> String {
        let id = app_id(channel);
        let name = self.chat_name(channel);
        let show = self.inbox.private.call_show(&self.room_of_channel(channel).unwrap_or_default());
        calls().insert(
            id.clone(),
            Call {
                account: self.slot,
                channel: channel.to_string(),
                guild: None,
                name,
                outgoing,
                state,
                joined: false,
                session_id: None,
                server: None,
                stop: None,
                voice_ready: false,
                others: HashSet::new(),
                had_others: false,
                muted: false,
                mic: None,
                pending_mic: Vec::new(),
                speaker: None,
                out: VecDeque::new(),
                code: String::new(),
                show,
            },
        );
        id
    }

    /// Joins a server's voice channel (no ringing: it is there for whoever comes).
    pub async fn join_voice_channel(&self, guild: &str, channel: &str, name: &str) -> R<String> {
        let id = app_id(channel);
        if calls().get(&id).is_some_and(|c| c.state != "ended") {
            return Ok(id);
        }
        self.new_call(channel, true, "connecting");
        if let Some(c) = calls().get_mut(&id) {
            c.guild = Some(guild.to_string());
            c.name = name.to_string();
        }
        if let Err(e) = self.gateway_send(dc_voice::voice_state_update_in(Some(guild), Some(channel), false, false)) {
            calls().remove(&id);
            return Err(e);
        }
        if let Some(c) = calls().get_mut(&id) {
            c.joined = true;
        }
        self.call_changed(&id, "");
        Ok(id)
    }

    /// Calls the DM (or group DM): joins its call and rings the others.
    pub async fn start_call(&self, channel: &str) -> R<String> {
        let id = self.new_call(channel, true, "ringing");
        if let Err(e) = self.gateway_send(dc_voice::voice_state_update(Some(channel), false, false)) {
            calls().remove(&id);
            return Err(e);
        }
        if let Some(c) = calls().get_mut(&id) {
            c.joined = true;
        }
        self.call_changed(&id, "");
        let (path, body) = dc_voice::ring(channel);
        if let Err(e) = self.call(wreq::Method::POST, &path, Some(body)).await {
            log::warn!("discord: the ring failed: {e:?}");
        }
        // Nobody answers: hung up, as the official apps do.
        let (dc, id2) = (self.clone(), id.clone());
        tokio::spawn(async move {
            tokio::time::sleep(RING_TIMEOUT).await;
            let unanswered = calls().get(&id2).is_some_and(|c| !c.had_others && c.state != "ended");
            if unanswered {
                dc.end_call(&id2, "missed");
            }
        });
        Ok(id)
    }

    pub async fn answer_call(&self, id: &str) -> R<()> {
        let channel = channel_of(id).to_string();
        let joinable = calls().get(id).is_some_and(|c| c.state == "ringing" && !c.outgoing);
        if !joinable {
            return Err(err("this call isn't ringing any more"));
        }
        self.gateway_send(dc_voice::voice_state_update(Some(&channel), false, false))?;
        if let Some(c) = calls().get_mut(id) {
            c.joined = true;
        }
        self.set_call_state(id, "connecting", "");
        self.try_start_voice(id);
        Ok(())
    }

    /// Declines a ringing call (our ring stops), or leaves the call.
    pub async fn decline_call(&self, id: &str) -> R<()> {
        let (ringing_in, joined) = calls().get(id).map(|c| (c.state == "ringing" && !c.outgoing, c.joined)).unwrap_or((false, false));
        if ringing_in && !joined {
            let me = self.me().unwrap_or_default();
            let (path, body) = dc_voice::stop_ringing(channel_of(id), &me);
            if let Err(e) = self.call(wreq::Method::POST, &path, Some(body)).await {
                log::warn!("discord: stop ringing failed: {e:?}");
            }
        }
        self.end_call(id, if ringing_in { "declined" } else { "hangup" });
        Ok(())
    }

    pub fn set_call_muted(&self, id: &str, muted: bool) {
        let (joined, guild) = {
            let mut c = calls();
            let Some(c) = c.get_mut(id) else { return };
            c.muted = muted;
            (c.joined, c.guild.clone())
        };
        if joined {
            let _ = self.gateway_send(dc_voice::voice_state_update_in(guild.as_deref(), Some(channel_of(id)), muted, false));
        }
    }

    /// Ends a call here: leaves it on Discord if we were in it, stops the voice connection.
    fn end_call(&self, id: &str, reason: &str) {
        let (joined, stop, guild) = {
            let mut c = calls();
            let Some(c) = c.get_mut(id) else { return };
            if c.state == "ended" {
                return;
            }
            (c.joined, c.stop.take(), c.guild.clone())
        };
        if let Some(s) = stop {
            let _ = s.send(true);
        }
        if joined {
            let _ = self.gateway_send(dc_voice::voice_state_update_in(guild.as_deref(), None, false, false));
        }
        {
            let mut c = calls();
            if let Some(c) = c.get_mut(id) {
                c.state = "ended";
                c.joined = false;
                c.mic = None;
                c.speaker = None;
            }
        }
        log::info!("discord call: ended ({reason})");
        self.call_changed(id, reason);
        calls().remove(id);
    }

    /// The main gateway's call events: DMs' calls, and the server voice channel joined here.
    pub(crate) fn on_call_event(&self, t: &str, d: &Value) {
        if let Some(guild) = d["guild_id"].as_str().filter(|g| !g.is_empty()) {
            self.on_server_voice_event(t, d, guild);
            return;
        }
        let me = self.me().unwrap_or_default();
        match t {
            "CALL_CREATE" | "CALL_UPDATE" => {
                let Some(info) = dc_voice::call_info(d) else { return };
                let id = app_id(&info.channel);
                let rings_me = info.ringing.iter().any(|u| *u == me);
                let known = calls().get(&id).map(|c| (c.outgoing, c.state, c.joined));
                match known {
                    None if rings_me => {
                        self.new_call(&info.channel, false, "ringing");
                        log::info!("discord call: incoming");
                        self.call_changed(&id, "");
                    }
                    // Our ring stopped without us answering: answered elsewhere, or missed.
                    Some((false, "ringing", false)) if !rings_me && t == "CALL_UPDATE" => self.end_call(&id, "missed"),
                    // Nobody rings any more and nobody came: declined.
                    Some((true, "ringing", _)) if info.ringing.is_empty() && t == "CALL_UPDATE" => {
                        let (dc, id2) = (self.clone(), id.clone());
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(4)).await;
                            if calls().get(&id2).is_some_and(|c| !c.had_others && c.state == "ringing") {
                                dc.end_call(&id2, "declined");
                            }
                        });
                    }
                    _ => {}
                }
            }
            "CALL_DELETE" => {
                if let Some(ch) = d["channel_id"].as_str() {
                    self.end_call(&app_id(ch), "hangup");
                }
            }
            "VOICE_STATE_UPDATE" => {
                let user = d["user_id"].as_str().unwrap_or_default().to_string();
                let in_channel = d["channel_id"].as_str().map(String::from);
                if user == me {
                    let Some(ch) = in_channel else { return };
                    let id = app_id(&ch);
                    if let Some(c) = calls().get_mut(&id) {
                        c.session_id = dc_voice::own_session(d, &me);
                    }
                    self.try_start_voice(&id);
                    return;
                }
                // Someone else: in which of our calls they are now.
                let ids: Vec<String> = calls().keys().cloned().collect();
                for id in ids {
                    let here = in_channel.as_deref() == Some(channel_of(&id));
                    let (left_all, connect) = {
                        let mut c = calls();
                        let Some(c) = c.get_mut(&id) else { continue };
                        if here {
                            c.others.insert(user.clone());
                            c.had_others = true;
                        } else if !c.others.remove(&user) {
                            continue;
                        }
                        (c.had_others && c.others.is_empty() && c.joined, here && c.joined && c.voice_ready)
                    };
                    if left_all {
                        self.end_call(&id, "hangup");
                    } else if connect {
                        self.set_call_state(&id, "connected", "");
                    }
                }
            }
            "VOICE_SERVER_UPDATE" => {
                let Some(server) = dc_voice::voice_server(d) else { return };
                let id = app_id(&server.server_id);
                if let Some(c) = calls().get_mut(&id) {
                    c.server = Some(server);
                } else {
                    return;
                }
                self.try_start_voice(&id);
            }
            _ => {}
        }
    }

    /// A server's voice events, for the voice channel joined here (if any).
    fn on_server_voice_event(&self, t: &str, d: &Value, guild: &str) {
        let me = self.me().unwrap_or_default();
        let joined_here = || calls().iter().find(|(_, c)| c.guild.as_deref() == Some(guild)).map(|(id, _)| id.clone());
        match t {
            "VOICE_STATE_UPDATE" => {
                let user = d["user_id"].as_str().unwrap_or_default().to_string();
                let in_channel = d["channel_id"].as_str().map(String::from);
                let Some(id) = joined_here() else { return };
                if user == me {
                    match in_channel {
                        Some(ch) if ch == channel_of(&id) => {
                            if let Some(c) = calls().get_mut(&id) {
                                c.session_id = dc_voice::own_session(d, &me);
                            }
                            self.try_start_voice(&id);
                        }
                        // Moved out (elsewhere, or disconnected by a moderator).
                        _ => self.end_call(&id, "hangup"),
                    }
                    return;
                }
                let here = in_channel.as_deref() == Some(channel_of(&id));
                let connect = {
                    let mut c = calls();
                    let Some(c) = c.get_mut(&id) else { return };
                    if here {
                        c.others.insert(user);
                        c.had_others = true;
                    } else {
                        c.others.remove(&user);
                    }
                    c.voice_ready && c.state != "connected"
                };
                if connect {
                    self.set_call_state(&id, "connected", "");
                }
            }
            "VOICE_SERVER_UPDATE" => {
                let Some(server) = dc_voice::voice_server(d) else { return };
                let Some(id) = joined_here() else { return };
                if let Some(c) = calls().get_mut(&id) {
                    c.server = Some(server);
                }
                self.try_start_voice(&id);
            }
            _ => {}
        }
    }

    /// Opens the voice connection once we're in the call and both its parts are in.
    fn try_start_voice(&self, id: &str) {
        let me = self.me().unwrap_or_default();
        let (server, session, channel, mic_rx, speaker_tx, stop_rx) = {
            let mut c = calls();
            let Some(c) = c.get_mut(id) else { return };
            if !c.joined || c.stop.is_some() {
                return;
            }
            let (Some(server), Some(session)) = (c.server.take(), c.session_id.clone()) else { return };
            let (stop_tx, stop_rx) = watch::channel(false);
            let (mic_tx, mic_rx) = mpsc::channel(25);
            let (speaker_tx, speaker_rx) = mpsc::channel(50);
            c.stop = Some(stop_tx);
            c.mic = Some(mic_tx);
            c.speaker = Some(speaker_rx);
            (server, session, c.channel.clone(), mic_rx, speaker_tx, stop_rx)
        };
        let (dc, id) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            let r = voice(&dc, &id, &me, &channel, server, session, stop_rx, mic_rx, speaker_tx).await;
            let still = calls().get(&id).is_some_and(|c| c.state != "ended");
            if still {
                match r {
                    Ok(()) => dc.end_call(&id, "hangup"),
                    Err(e) => {
                        log::warn!("discord voice: {e}");
                        dc.end_call(&id, &e);
                    }
                }
            }
        });
    }

    /// The voice server says media can flow: connected once someone else is in the call.
    fn voice_up(&self, id: &str) {
        let connect = {
            let mut c = calls();
            let Some(c) = c.get_mut(id) else { return };
            c.voice_ready = true;
            // A voice channel is joined once its voice server takes us, alone or not.
            !c.others.is_empty() || !c.outgoing || c.guild.is_some()
        };
        if connect {
            self.set_call_state(id, "connected", "");
        }
    }

    fn voice_peers(&self, id: &str, users: &[String], joined: bool) {
        let connect = {
            let mut c = calls();
            let Some(c) = c.get_mut(id) else { return };
            for u in users {
                if joined {
                    c.others.insert(u.clone());
                    c.had_others = true;
                } else {
                    c.others.remove(u);
                }
            }
            joined && c.voice_ready
        };
        if connect {
            self.set_call_state(id, "connected", "");
        }
    }

    fn set_privacy_code(&self, id: &str, code: &str) {
        let changed = {
            let mut c = calls();
            let Some(c) = c.get_mut(id) else { return };
            if c.code == code {
                false
            } else {
                c.code = code.to_string();
                true
            }
        };
        if changed {
            self.call_changed(id, "");
        }
    }
}

/// What the media tasks share with the voice WebSocket.
struct Media {
    /// The DAVE session (None: the call isn't end-to-end encrypted).
    dave: Mutex<Option<davey::DaveSession>>,
    /// The DAVE version the call uses now (0: none).
    dave_version: std::sync::atomic::AtomicU16,
    /// SSRC → Discord user, from the others' speaking messages.
    ssrcs: Mutex<HashMap<u32, u64>>,
    /// The others in the call (an unknown SSRC in a 1:1 call is the one other person's).
    others: Mutex<HashSet<u64>>,
    /// Each sender's decoded sound, waiting to be mixed.
    queues: Mutex<HashMap<u32, VecDeque<i16>>>,
}

fn snowflake_u64(s: &str) -> u64 {
    s.parse().unwrap_or(0)
}

#[allow(clippy::too_many_arguments)]
async fn voice(
    dc: &Dc,
    id: &str,
    me: &str,
    channel: &str,
    server: VoiceServer,
    session_id: String,
    mut stop: watch::Receiver<bool>,
    mic_rx: mpsc::Receiver<Vec<i16>>,
    speaker_tx: mpsc::Sender<Vec<i16>>,
) -> Result<(), String> {
    let mut ws = super::ws_connect(&server.url, &dc.browser().user_agent()).await.map_err(|e| format!("{e:?}"))?;
    let mut hs = Handshake {
        server_id: server.server_id.clone(),
        user_id: me.to_string(),
        session_id,
        token: server.token.clone(),
        max_dave: davey::DAVE_PROTOCOL_VERSION as u8,
        seq_ack: -1,
    };
    let send_json = |v: Value| WsMessage::text(v.to_string());
    ws.send(send_json(hs.identify(false))).await.map_err(|e| e.to_string())?;
    let (me_u, channel_u) = (snowflake_u64(me), snowflake_u64(channel));
    let media = Arc::new(Media {
        dave: Mutex::new(None),
        dave_version: std::sync::atomic::AtomicU16::new(0),
        ssrcs: Mutex::new(HashMap::new()),
        others: Mutex::new(HashSet::new()),
        queues: Mutex::new(HashMap::new()),
    });
    let mut beat = tokio::time::interval(Duration::from_secs(3600));
    beat.tick().await;
    let mut nonce: u64 = 0;
    let mut udp: Option<Arc<tokio::net::UdpSocket>> = None;
    let mut ready: Option<dc_voice::Ready> = None;
    let mut mic_rx = Some(mic_rx);
    let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let result = loop {
        // Messages to the voice server decided while handling one from it.
        let mut out: Vec<WsMessage> = Vec::new();
        tokio::select! {
            _ = stop.changed() => break Ok(()),
            _ = beat.tick() => {
                nonce += 1;
                out.push(send_json(hs.heartbeat(nonce)));
            }
            msg = ws.next() => {
                let msg = match msg {
                    Some(Ok(m)) => m,
                    Some(Err(e)) => break Err(e.to_string()),
                    None => break Err("the voice connection closed".into()),
                };
                if msg.is_close() {
                    let code = msg.as_close().map(|(c, _)| u16::from(c)).unwrap_or(0);
                    log::info!("discord voice: closed ({code})");
                    break match code {
                        4014 | 4022 | 1000 => Ok(()),
                        _ => Err(dc_voice::close_reason(code).0.to_string()),
                    };
                }
                if msg.is_binary() {
                    let payload = msg.as_payload().to_vec();
                    let Some((op, data)) = hs.on_binary(&payload) else { continue };
                    out.extend(dave_binary(&media, op, data, me_u, channel_u));
                    if let Some(code) = privacy_code(&media) {
                        dc.set_privacy_code(id, &code);
                    }
                } else if let Some(text) = msg.as_text() {
                    let ev = match hs.on_text(text) {
                        Ok(ev) => ev,
                        Err(e) => break Err(e),
                    };
                    match ev {
                        Event::Heartbeat(ms) => {
                            beat = tokio::time::interval(Duration::from_millis(ms.max(1000)));
                            beat.tick().await;
                        }
                        Event::Discover(r) => {
                            let sock = match discover(&r).await {
                                Ok(s) => s,
                                Err(e) => break Err(e),
                            };
                            out.push(send_json(Handshake::select_protocol(&sock.1, sock.2, r.mode)));
                            udp = Some(Arc::new(sock.0));
                            ready = Some(r);
                        }
                        Event::Session(s) => {
                            let (Some(sock), Some(r)) = (udp.clone(), ready.as_ref()) else { break Err("the voice server skipped a step".into()) };
                            log::info!("discord voice: session (DAVE {})", s.dave_version);
                            if s.dave_version > 0 {
                                match dave_start(&media, s.dave_version as u16, me_u, channel_u) {
                                    Ok(kp) => out.push(WsMessage::binary(dc_voice::binary(26, &kp))),
                                    Err(e) => break Err(e),
                                }
                            }
                            out.push(send_json(Handshake::speaking(r.ssrc, true)));
                            if let Some(mic) = mic_rx.take() {
                                tasks.push(tokio::spawn(send_audio(sock.clone(), dc_voice::RtpSender::new(r.ssrc, &s), media.clone(), mic, speaker_tx.clone())));
                                tasks.push(tokio::spawn(receive_audio(sock, s.mode, s.key, media.clone())));
                            }
                            dc.voice_up(id);
                        }
                        Event::Dave(op, d) => out.extend(dave_json(&media, op, &d, me_u, channel_u)),
                        Event::Joined(users) => {
                            media.others.lock().unwrap_or_else(|e| e.into_inner()).extend(users.iter().map(|u| snowflake_u64(u)));
                            dc.voice_peers(id, &users, true);
                        }
                        Event::Left(user) => {
                            media.others.lock().unwrap_or_else(|e| e.into_inner()).remove(&snowflake_u64(&user));
                            dc.voice_peers(id, &[user], false);
                        }
                        Event::Speaking(user, ssrc) => {
                            media.ssrcs.lock().unwrap_or_else(|e| e.into_inner()).insert(ssrc, snowflake_u64(&user));
                        }
                        _ => {}
                    }
                }
            }
        }
        for m in out {
            if let Err(e) = ws.send(m).await {
                log::warn!("discord voice: send failed: {e}");
            }
        }
    };
    for t in tasks {
        t.abort();
    }
    let _ = ws.close().await;
    result
}

/// IP discovery: a UDP socket to the voice server, and the address it sees us from.
async fn discover(r: &dc_voice::Ready) -> Result<(tokio::net::UdpSocket, String, u16), String> {
    let sock = tokio::net::UdpSocket::bind("0.0.0.0:0").await.map_err(|e| e.to_string())?;
    sock.connect((r.ip.as_str(), r.port)).await.map_err(|e| e.to_string())?;
    let mut buf = [0u8; 128];
    for _ in 0..4 {
        sock.send(&dc_voice::discovery_request(r.ssrc)).await.map_err(|e| e.to_string())?;
        if let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(2), sock.recv(&mut buf)).await
            && let Some((ip, port)) = dc_voice::discovery_response(&buf[..n]) {
                return Ok((sock, ip, port));
            }
    }
    Err("the voice server didn't answer over UDP".into())
}

fn lock_dave(media: &Media) -> std::sync::MutexGuard<'_, Option<davey::DaveSession>> {
    media.dave.lock().unwrap_or_else(|e| e.into_inner())
}

/// A new DAVE session (or the current one started over): our key package to send.
fn dave_start(media: &Media, version: u16, me: u64, channel: u64) -> Result<Vec<u8>, String> {
    let v = NonZeroU16::new(version).ok_or("no DAVE version")?;
    let mut g = lock_dave(media);
    match g.as_mut() {
        Some(s) => s.reinit(v, me, channel, None).map_err(|e| format!("DAVE: {e}"))?,
        None => *g = Some(davey::DaveSession::new(v, me, channel, None).map_err(|e| format!("DAVE: {e}"))?),
    }
    media.dave_version.store(version, std::sync::atomic::Ordering::Release);
    g.as_mut().unwrap().create_key_package().map_err(|e| format!("DAVE: {e}"))
}

fn privacy_code(media: &Media) -> Option<String> {
    lock_dave(media).as_ref().and_then(|s| s.voice_privacy_code().map(String::from))
}

fn ready_for(transition: u16) -> WsMessage {
    WsMessage::text(json!({ "op": 23, "d": { "transition_id": transition } }).to_string())
}

/// After a commit or welcome that couldn't be used: told to the server, and a new key package.
fn dave_recover(media: &Media, transition: u16, me: u64, channel: u64) -> Vec<WsMessage> {
    let mut out = vec![WsMessage::text(json!({ "op": 31, "d": { "transition_id": transition } }).to_string())];
    let version = media.dave_version.load(std::sync::atomic::Ordering::Acquire).max(1);
    if let Ok(kp) = dave_start(media, version, me, channel) {
        out.push(WsMessage::binary(dc_voice::binary(26, &kp)));
    }
    out
}

/// DAVE's JSON messages (21 prepare transition, 22 execute, 24 prepare epoch).
fn dave_json(media: &Media, op: u8, d: &Value, me: u64, channel: u64) -> Vec<WsMessage> {
    let transition = d["transition_id"].as_u64().unwrap_or(0) as u16;
    match op {
        21 => {
            let version = d["protocol_version"].as_u64().unwrap_or(0) as u16;
            if let Some(s) = lock_dave(media).as_mut()
                && let Err(e) = s.prepare_transition(transition, version) {
                    log::warn!("discord voice: DAVE transition: {e}");
                }
            if transition == 0 {
                media.dave_version.store(version, std::sync::atomic::Ordering::Release);
                vec![]
            } else {
                vec![ready_for(transition)]
            }
        }
        22 => {
            if let Some(s) = lock_dave(media).as_mut() {
                match s.execute_transition(transition) {
                    Ok(_) => media.dave_version.store(s.protocol_version().get(), std::sync::atomic::Ordering::Release),
                    Err(e) => log::warn!("discord voice: DAVE execute: {e}"),
                }
            }
            vec![]
        }
        24 => {
            // A new group (epoch 1): our key package again.
            let version = d["protocol_version"].as_u64().unwrap_or(0) as u16;
            if d["epoch"].as_u64() == Some(1) && version > 0 {
                match dave_start(media, version, me, channel) {
                    Ok(kp) => vec![WsMessage::binary(dc_voice::binary(26, &kp))],
                    Err(e) => {
                        log::warn!("discord voice: {e}");
                        vec![]
                    }
                }
            } else {
                vec![]
            }
        }
        _ => vec![],
    }
}

/// DAVE's binary messages (25 external sender, 27 proposals, 29 commit, 30 welcome).
fn dave_binary(media: &Media, op: u8, data: &[u8], me: u64, channel: u64) -> Vec<WsMessage> {
    let version = media.dave_version.load(std::sync::atomic::Ordering::Acquire);
    match op {
        25 => {
            if let Some(s) = lock_dave(media).as_mut()
                && let Err(e) = s.set_external_sender(data) {
                    log::warn!("discord voice: DAVE external sender: {e}");
                }
            vec![]
        }
        27 => {
            let Some((&kind, proposals)) = data.split_first() else { return vec![] };
            let kind = if kind == 1 { davey::ProposalsOperationType::REVOKE } else { davey::ProposalsOperationType::APPEND };
            let r = lock_dave(media).as_mut().map(|s| s.process_proposals(kind, proposals, None));
            match r {
                Some(Ok(Some(cw))) => {
                    let mut payload = cw.commit;
                    if let Some(w) = cw.welcome {
                        payload.extend(w);
                    }
                    vec![WsMessage::binary(dc_voice::binary(28, &payload))]
                }
                Some(Err(e)) => {
                    log::warn!("discord voice: DAVE proposals: {e}");
                    vec![]
                }
                _ => vec![],
            }
        }
        29 | 30 => {
            let Some((t, rest)) = data.split_first_chunk::<2>() else { return vec![] };
            let transition = u16::from_be_bytes(*t);
            let ok = {
                let mut g = lock_dave(media);
                let Some(s) = g.as_mut() else { return vec![] };
                let used = if op == 29 {
                    s.process_commit(rest).map_err(|e| e.to_string())
                } else {
                    s.process_welcome(rest, None).map(|()| true).map_err(|e| e.to_string())
                };
                match used {
                    Ok(true) => match s.prepare_transition(transition, version.max(1)) {
                        Ok(()) => Ok(true),
                        Err(e) => Err(e.to_string()),
                    },
                    Ok(false) => Ok(false),
                    Err(e) => Err(e),
                }
            };
            match ok {
                Ok(true) if transition != 0 => vec![ready_for(transition)],
                Ok(_) => vec![],
                Err(e) => {
                    log::warn!("discord voice: DAVE {}: {e}", if op == 29 { "commit" } else { "welcome" });
                    dave_recover(media, transition, me, channel)
                }
            }
        }
        _ => vec![],
    }
}

/// Every 20 ms: our microphone out (Opus, DAVE, RTP), and the others' sound mixed for the app.
async fn send_audio(
    sock: Arc<tokio::net::UdpSocket>,
    mut rtp: dc_voice::RtpSender,
    media: Arc<Media>,
    mut mic: mpsc::Receiver<Vec<i16>>,
    speaker: mpsc::Sender<Vec<i16>>,
) {
    let mut enc = match opus_pure::OpusEncoder::new(RATE, 1, opus_pure::Application::Voip) {
        Ok(e) => e,
        Err(e) => {
            log::warn!("discord voice: no Opus encoder: {e}");
            return;
        }
    };
    enc.bitrate_bps = 32_000;
    let mut packet = vec![0u8; opus_pure::MAX_PACKET_BYTES];
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    let mut silent = 0u32;
    let mut sent = 0u64;
    loop {
        tick.tick().await;
        // Ours: one frame if the app gave one (else a few silence frames, then nothing).
        let frame = {
            let mut f = None;
            while let Ok(x) = mic.try_recv() {
                f = Some(x);
                if mic.len() < 3 {
                    break;
                }
            }
            f
        };
        let opus: Option<Vec<u8>> = match frame {
            Some(f) => {
                silent = 0;
                let pcm: Vec<f32> = f.iter().map(|&s| s as f32 / 32768.0).collect();
                match enc.encode(&pcm, FRAME, &mut packet) {
                    Ok(n) => Some(packet[..n].to_vec()),
                    Err(e) => {
                        log::warn!("discord voice: Opus: {e}");
                        None
                    }
                }
            }
            None if silent < 5 => {
                silent += 1;
                Some(dc_voice::OPUS_SILENCE.to_vec())
            }
            None => None,
        };
        if let Some(opus) = opus {
            let version = media.dave_version.load(std::sync::atomic::Ordering::Acquire);
            let body = if version == 0 || opus == dc_voice::OPUS_SILENCE {
                Some(opus)
            } else {
                // End to end: nothing goes out in clear while the keys aren't there yet.
                lock_dave(&media).as_mut().filter(|s| s.can_encrypt()).and_then(|s| s.encrypt_opus(&opus).ok().map(|c| c.into_owned()))
            };
            if let Some(p) = body.and_then(|b| rtp.opus(&b)) {
                let _ = sock.send(&p).await;
                sent += 1;
                if sent == 1 || sent.is_multiple_of(1500) {
                    log::info!("discord voice: {sent} packets sent");
                }
            }
        }
        // Theirs: 20 ms from each sender that has it, added together.
        let mixed = {
            let mut q = media.queues.lock().unwrap_or_else(|e| e.into_inner());
            let mut mix = vec![0i32; FRAME];
            let mut any = false;
            for buf in q.values_mut() {
                if buf.len() >= FRAME {
                    any = true;
                    for (m, s) in mix.iter_mut().zip(buf.drain(..FRAME)) {
                        *m += s as i32;
                    }
                }
            }
            any.then(|| mix.into_iter().map(|v| v.clamp(i16::MIN as i32, i16::MAX as i32) as i16).collect::<Vec<i16>>())
        };
        if let Some(m) = mixed {
            let _ = speaker.try_send(m);
        }
    }
}

/// Senders decoded at once in a call (Discord's voice channels hold far fewer speaking).
const MAX_SENDERS: usize = 32;

/// The sender heard longest ago, when [max] of them are already kept.
fn oldest_beyond<K: Copy + Eq + std::hash::Hash>(heard: &HashMap<K, std::time::Instant>, max: usize) -> Option<K> {
    (heard.len() >= max).then(|| heard.iter().min_by_key(|(_, t)| **t).map(|(k, _)| *k)).flatten()
}

/// The others' packets: transport decryption, DAVE, Opus, into each sender's queue.
async fn receive_audio(sock: Arc<tokio::net::UdpSocket>, mode: dc_voice::Mode, key: [u8; 32], media: Arc<Media>) {
    let mut buf = vec![0u8; 2048];
    let mut decoders: HashMap<u32, opus_pure::OpusDecoder> = HashMap::new();
    // When each sender was last heard: past MAX_SENDERS, the one heard longest ago goes (its
    // decoder and its queue), so a flood of new SSRCs can't grow either without end.
    let mut heard: HashMap<u32, std::time::Instant> = HashMap::new();
    let mut pcm = vec![0f32; FRAME * 6];
    let mut got = 0u64;
    loop {
        let n = match sock.recv(&mut buf).await {
            Ok(n) => n,
            Err(e) => {
                log::warn!("discord voice: UDP: {e}");
                return;
            }
        };
        let p = &buf[..n];
        if dc_voice::is_rtcp(p) {
            continue;
        }
        let Some(rtp) = dc_voice::open_rtp(mode, &key, p) else { continue };
        if rtp.payload_type != dc_voice::OPUS_PAYLOAD_TYPE {
            continue;
        }
        let opus = if rtp.payload == dc_voice::OPUS_SILENCE || media.dave_version.load(std::sync::atomic::Ordering::Acquire) == 0 {
            rtp.payload
        } else {
            let user = media.ssrcs.lock().unwrap_or_else(|e| e.into_inner()).get(&rtp.ssrc).copied().or_else(|| {
                let o = media.others.lock().unwrap_or_else(|e| e.into_inner());
                if o.len() == 1 { o.iter().next().copied() } else { None }
            });
            let Some(user) = user else { continue };
            match lock_dave(&media).as_mut().map(|s| s.decrypt(user, davey::MediaType::AUDIO, &rtp.payload)) {
                Some(Ok(f)) => f,
                _ => continue,
            }
        };
        if !decoders.contains_key(&rtp.ssrc)
            && let Some(old) = oldest_beyond(&heard, MAX_SENDERS)
        {
            decoders.remove(&old);
            heard.remove(&old);
            media.queues.lock().unwrap_or_else(|e| e.into_inner()).remove(&old);
        }
        heard.insert(rtp.ssrc, std::time::Instant::now());
        let dec = match decoders.entry(rtp.ssrc) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(v) => match opus_pure::OpusDecoder::new(RATE, 1) {
                Ok(d) => v.insert(d),
                Err(_) => continue,
            },
        };
        let Ok(samples) = dec.decode(&opus, pcm.len(), &mut pcm) else { continue };
        got += 1;
        if got == 1 || got.is_multiple_of(1500) {
            log::info!("discord voice: {got} packets received");
        }
        let mut q = media.queues.lock().unwrap_or_else(|e| e.into_inner());
        let buf = q.entry(rtp.ssrc).or_default();
        buf.extend(pcm[..samples].iter().map(|&s| (s.clamp(-1.0, 1.0) * 32767.0) as i16));
        while buf.len() > MAX_QUEUE {
            buf.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sender_heard_longest_ago_goes_first() {
        let now = std::time::Instant::now();
        let mut heard = HashMap::new();
        heard.insert(1u32, now);
        heard.insert(2u32, now - std::time::Duration::from_secs(5));
        assert_eq!(oldest_beyond(&heard, 3), None);
        assert_eq!(oldest_beyond(&heard, 2), Some(2));
    }

    #[test]
    fn opus_at_16_khz_both_ways() {
        let mut enc = opus_pure::OpusEncoder::new(RATE, 1, opus_pure::Application::Voip).unwrap();
        let mut dec = opus_pure::OpusDecoder::new(RATE, 1).unwrap();
        let tone: Vec<f32> = (0..FRAME * 10).map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.5).collect();
        let mut packet = vec![0u8; opus_pure::MAX_PACKET_BYTES];
        let mut pcm = vec![0f32; FRAME * 6];
        let mut energy = 0f32;
        for f in tone.chunks(FRAME) {
            let n = enc.encode(f, FRAME, &mut packet).unwrap();
            assert!(n > 1 && n < 400);
            let got = dec.decode(&packet[..n], pcm.len(), &mut pcm).unwrap();
            assert_eq!(got, FRAME);
            energy += pcm[..got].iter().map(|s| s * s).sum::<f32>();
        }
        assert!(energy > 10.0, "the tone comes back ({energy})");
    }

    #[test]
    fn speaking_names_the_ssrc() {
        let mut hs = Handshake { server_id: "1".into(), user_id: "2".into(), session_id: "s".into(), token: "t".into(), max_dave: 1, seq_ack: -1 };
        assert_eq!(hs.on_text(r#"{"op":5,"d":{"user_id":"42","ssrc":7,"speaking":1}}"#).unwrap(), Event::Speaking("42".into(), 7));
    }

    #[test]
    fn dave_session_starts_with_a_key_package() {
        let media = Media {
            dave: Mutex::new(None),
            dave_version: std::sync::atomic::AtomicU16::new(0),
            ssrcs: Mutex::new(HashMap::new()),
            others: Mutex::new(HashSet::new()),
            queues: Mutex::new(HashMap::new()),
        };
        let kp = dave_start(&media, 1, 123, 456).unwrap();
        assert!(kp.len() > 100);
        // Again (a new epoch): a fresh one.
        assert_ne!(dave_start(&media, 1, 123, 456).unwrap(), kp);
        assert!(call_audio("dc:none", &[0; 640]).is_none());
    }
}
