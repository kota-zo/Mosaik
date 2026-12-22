//! WhatsApp voice and video calls, on whatsapp-rust's call support: rings, answers, declines,
//! places calls, and moves the sound (16 kHz mono PCM, any frame size) and the video (H.264
//! Annex-B access units, 15 frames a second) between the app and the call. Video goes on and
//! off during a call as WhatsApp's apps do it: our camera stops and resumes, an audio call is
//! upgraded to video, and the peer's request to switch to video is answered.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde_json::json;
use whatsapp_rust::async_channel;
use whatsapp_rust::wacore_binary::JidExt as _;
use wacore::types::call::{CallAction, IncomingCall, MissedCall, MissedReason};
use whatsapp_rust::prelude::{Client, Jid};
use whatsapp_rust::voip::{
    CallEvent, CallHandle, KeyframeUrgency, VideoFrame, VideoSink, VideoSource, VideoState, VideoUpgradeToken,
};
use wacore::voip_control::{MediaRtcpFeedback, MediaRtcpReportBlock};

use super::{NET, Wa, err};
use crate::engine::EngineError;
use crate::inbox::Inbox;
use crate::private_space::CallShow;
use crate::video_rate::{self, RateControl};

struct ChanVideoSource(async_channel::Receiver<Vec<u8>>);
impl VideoSource for ChanVideoSource {
    fn frames(&self) -> async_channel::Receiver<Vec<u8>> {
        self.0.clone()
    }
}

struct ChanVideoSink(async_channel::Sender<VideoFrame>);
impl VideoSink for ChanVideoSink {
    fn playout(&self) -> async_channel::Sender<VideoFrame> {
        self.0.clone()
    }
}

/// whatsapp-rust takes the microphone in 60 ms frames.
const FRAME: usize = 960;
/// The most sound kept for the speaker (200 ms: three of whatsapp-rust's 60 ms frames and some
/// slack); older sound is dropped so the delay does not grow past it.
const MAX_OUT: usize = 16_000 / 5;
/// Peer frames waiting for the decoder past which the picture jumps to the newest keyframe
/// instead of playing late (about a fifth of a second at 15 fps).
const VIDEO_BEHIND: usize = 3;

struct Slot {
    name: String,
    /// The call shows video: our camera or the peer's is on.
    video: bool,
    /// Our camera is sent (or asked to be, while an upgrade waits for the peer).
    camera: bool,
    /// The peer's camera is on: its picture is coming.
    peer_video: bool,
    /// The peer asked to switch the call to video and has no answer yet.
    video_request: Option<VideoUpgradeToken>,
    outgoing: bool,
    offer: Option<IncomingCall>,
    handle: Option<Arc<CallHandle>>,
    mic: Option<async_channel::Sender<Vec<i16>>>,
    speaker: Option<async_channel::Receiver<Vec<i16>>>,
    video_tx: Option<async_channel::Sender<Vec<u8>>>,
    video_rx: Option<async_channel::Receiver<VideoFrame>>,
    video_rotation: i64,
    /// The call asked for a keyframe of our camera (at the start, or the peer lost the picture).
    want_key: bool,
    /// The peer's frames taken from the call, not yet given to the app's decoder.
    video_in: VecDeque<VideoFrame>,
    /// When a keyframe was last asked of the peer to catch up (at most one a second).
    key_asked: Option<std::time::Instant>,
    pending_mic: Vec<i16>,
    out: VecDeque<i16>,
    muted: bool,
    state: &'static str,
    /// The WhatsApp account the call is on (its slot).
    account: u32,
    /// How the private space lets it show (decided as it rings).
    show: CallShow,
    /// The chat the call is with (its room ID, empty when there is none here).
    room: String,
    /// The rate our camera is encoded at, following the peer's reports (see video_rate).
    rate: RateControl,
}

/// The account slot a call is on.
pub(crate) fn call_account(id: &str) -> Option<u32> {
    lock().get(id).map(|s| s.account)
}

/// The account slot of a call the paired computer may hear and control: none with the person
/// of a private chat.
pub(crate) fn shared_call_account(id: &str) -> Option<u32> {
    lock().get(id).filter(|s| s.show == CallShow::Normal).map(|s| s.account)
}

fn calls() -> &'static Mutex<HashMap<String, Slot>> {
    static CALLS: OnceLock<Mutex<HashMap<String, Slot>>> = OnceLock::new();
    CALLS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock() -> std::sync::MutexGuard<'static, HashMap<String, Slot>> {
    calls().lock().unwrap_or_else(|e| e.into_inner())
}

impl Wa {
    fn call_changed(&self, id: &str, reason: &str) {
        let (data, show) = {
            let c = lock();
            let Some(s) = c.get(id) else { return };
            let data = json!({
                "id": id, "network": NET, "room": s.room, "state": s.state, "name": s.name, "video": s.video, "outgoing": s.outgoing, "reason": reason,
                "camera": s.camera, "peer_video": s.peer_video, "video_request": s.video_request.is_some(),
            });
            (data, s.show)
        };
        self.inbox.emit_call(NET, show, data);
    }

    /// How a call with this chat (a person's or a group's ID, under either of a person's IDs)
    /// may show, as the private space says, and its room (empty when it has none here).
    fn call_show(&self, chats: &[String]) -> (CallShow, String) {
        let mut portals: Vec<String> = vec![];
        for c in chats.iter().filter(|c| !c.is_empty()) {
            portals.push(c.clone());
            portals.extend(self.alias(c));
        }
        let room = self.inbox.dm_room_of(NET, &self.login(), &portals, "");
        (self.inbox.private.call_show(&room), room)
    }

    fn set_call_state(&self, id: &str, state: &'static str, reason: &str) {
        {
            let mut c = lock();
            let Some(s) = c.get_mut(id) else { return };
            if s.state == state || s.state == "ended" {
                return;
            }
            s.state = state;
        }
        self.call_changed(id, reason);
        if state == "ended" {
            lock().remove(id);
        }
    }

    /// The caller's name, as their chat shows it: the address book, then the name they chose,
    /// then their phone number. A call often comes from a LID (`…@lid`), whose digits are no
    /// phone number: the known aliases, else the offer's `caller_pn`, give the number behind it.
    /// The offer's number is only shown, never learnt as the LID's: anyone can put a number
    /// there, and the alias decides whose chat a message goes to.
    fn person_name(&self, call: &IncomingCall) -> String {
        let (creator, caller_pn) = match &call.action {
            CallAction::Offer { call_creator, caller_pn, .. } => (Some(call_creator), caller_pn.as_ref()),
            _ => (None, None),
        };
        let bare = |j: &Jid| j.to_non_ad().to_string();
        self.caller_name(&bare(&call.from), creator.map(bare), caller_pn.map(bare), call.notify.as_deref().unwrap_or_default())
    }

    fn caller_name(&self, from: &str, creator: Option<String>, caller_pn: Option<String>, push: &str) -> String {
        // A LID or a number already known as someone else's: the offer's number is not believed.
        let caller_pn = caller_pn.filter(|pn| self.alias(from).is_none_or(|a| a == *pn) && self.alias(pn).is_none_or(|a| a == from));
        let mut ids: Vec<String> = vec![from.to_string()];
        ids.extend(creator);
        ids.extend(caller_pn);
        let known: Vec<String> = ids.iter().filter_map(|j| self.alias(j)).collect();
        ids.extend(known);
        let mut seen = std::collections::HashSet::new();
        ids.retain(|j| seen.insert(j.clone()));
        if let Some(name) = ids.iter().map(|j| self.best_name(j, "")).find(|n| !n.is_empty()) {
            return name;
        }
        let phone = ids.iter().find(|j| j.ends_with("@s.whatsapp.net")).map(|j| format!("+{}", j.split('@').next().unwrap_or_default()));
        let shown = |n: &str| super::identity::real_name(n) && Some(n) != phone.as_deref();
        let profile = ids.iter().find_map(|j| {
            self.inbox
                .db()
                .query_row("SELECT displayname FROM profile WHERE user_id=?", [Inbox::user_id(NET, j)], |r| r.get::<_, String>(0))
                .ok()
                .filter(|n| shown(n))
        });
        profile
            .or_else(|| shown(push).then(|| push.to_string()))
            .or(phone)
            .unwrap_or_else(|| "WhatsApp".into())
    }

    /// A call stanza from WhatsApp: rings for an offer, ends the call for the rest.
    pub(super) fn on_call(&self, call: &IncomingCall) {
        match &call.action {
            CallAction::Offer { call_id, is_video, call_creator, caller_pn, group_jid, .. } => {
                if lock().contains_key(call_id) {
                    return;
                }
                let name = self.person_name(call);
                let bare = |j: &Jid| j.to_non_ad().to_string();
                // A group call is the group's; otherwise the caller's chat, under any of their IDs.
                let chats: Vec<String> = match group_jid {
                    Some(g) => vec![bare(g)],
                    None => [Some(&call.from), Some(call_creator), caller_pn.as_ref()].into_iter().flatten().map(bare).collect(),
                };
                let (show, room) = self.call_show(&chats);
                lock().insert(call_id.clone(), Slot {
                    name, video: *is_video, camera: *is_video, peer_video: *is_video, video_request: None, outgoing: false, offer: Some(call.clone()), handle: None, mic: None, speaker: None,
                    video_tx: None, video_rx: None, video_rotation: 0, want_key: false, video_in: VecDeque::new(), key_asked: None,
                    pending_mic: vec![], out: VecDeque::new(), muted: false, state: "ringing", account: self.slot, show, room,
                    rate: RateControl::new(),
                });
                self.call_changed(call_id, "");
                log::info!("whatsapp call {call_id}: ringing");
                // Never answered here nor ended by a stanza: it stops ringing after 70 s
                // (WhatsApp gives up on an unanswered call well before that).
                let (wa, id) = (self.clone(), call_id.clone());
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(70)).await;
                    if lock().get(&id).is_some_and(|s| s.state == "ringing") {
                        log::info!("whatsapp call {id}: no answer, stops ringing");
                        wa.set_call_state(&id, "ended", "missed");
                    }
                });
            }
            // Answered on another of the account's devices (the phone's WhatsApp): it stops
            // ringing here. An outgoing call's accept is the peer answering, and a call answered
            // here has its media handle: both stay.
            CallAction::Accept { call_id, .. } => {
                let elsewhere = lock().get(call_id).is_some_and(|s| s.state == "ringing" && !s.outgoing && s.handle.is_none());
                if elsewhere {
                    log::info!("whatsapp call {call_id}: answered on another device");
                    self.set_call_state(call_id, "ended", "answered_elsewhere");
                }
            }
            CallAction::Terminate { call_id, reason, .. } => {
                let ringing = lock().get(call_id).is_some_and(|s| s.state == "ringing");
                self.set_call_state(call_id, "ended", end_reason(reason.as_deref(), ringing));
            }
            CallAction::Reject { call_id, .. } => self.set_call_state(call_id, "ended", "declined"),
            _ => {}
        }
    }

    /// An offer that never rang here: whatsapp-rust gives it as a missed call when it came too
    /// late (it waited 30 s or more in WhatsApp's queue while the phone slept or the connection
    /// was down, or came already ended), or when the caller gave up before it was rung. It used
    /// to be dropped without a word (reported: a WhatsApp call that didn't ring); now the app
    /// is told, as a missed call (state "missed": no ring, no call screen).
    pub(super) fn on_missed_call(&self, m: &MissedCall) {
        // Rung here (its end already said why it stopped): nothing more.
        if lock().contains_key(&m.call_id) {
            return;
        }
        let from = m.from.to_non_ad().to_string();
        let reason = match m.reason {
            MissedReason::Offline => "offline",
            MissedReason::Ended => "ended_before",
            // The caller gave up before it rang here (Remote), or a reason still to come.
            _ => "missed",
        };
        log::info!("whatsapp call {}: missed without ringing ({reason})", m.call_id);
        let name = self.caller_name(&from, None, None, "");
        let (show, room) = self.call_show(&[from]);
        let data = json!({
            "id": m.call_id, "network": NET, "room": room, "state": "missed", "name": name, "video": false, "outgoing": false, "reason": reason,
        });
        self.inbox.emit_call(NET, show, data);
    }

    /// Follows a call once its media is set up: connected, then ended.
    fn watch_call(&self, id: String, handle: Arc<CallHandle>) {
        // The call's events: a keyframe asked of our camera is passed to the app with the
        // next frame it sends (its encoder then makes one); the peer's camera going on or off,
        // or its request to switch to video, is passed to the call screen.
        if let Some(mut events) = handle.take_events() {
            let id = id.clone();
            let wa = self.clone();
            tokio::spawn(async move {
                loop {
                    match tokio::time::timeout(Duration::from_secs(2), events.recv()).await {
                        Ok(Ok(CallEvent::VideoKeyframeNeeded)) => {
                            let mut c = lock();
                            if let Some(s) = c.get_mut(&id) {
                                s.want_key = true;
                            }
                        }
                        Ok(Ok(CallEvent::PeerVideoStateChanged { state, upgrade_token, .. })) => {
                            {
                                let mut c = lock();
                                let Some(s) = c.get_mut(&id) else { continue };
                                // A request carries the token that answers it; any other state
                                // the peer commits ends the request (cancelled, timed out, or
                                // both sides asked at once and the call is already video).
                                s.video_request = if state.is_upgrade_request() { upgrade_token } else { None };
                            }
                            wa.refresh_video(&id, "video");
                        }
                        // The peer's reports on what it received, which our camera's rate follows.
                        Ok(Ok(CallEvent::RtcpReceived { reports_audio, reports_video, report_blocks, feedback, .. })) => {
                            let mut c = lock();
                            let Some(s) = c.get_mut(&id) else { continue };
                            let ntp = video_rate::ntp_middle(std::time::SystemTime::now());
                            for change in rate_on_rtcp(&mut s.rate, reports_audio, reports_video, &report_blocks, &feedback, std::time::Instant::now(), ntp) {
                                log_rate_change(&id, change);
                            }
                        }
                        // The relay connection could not take all the video queued for it.
                        Ok(Ok(CallEvent::OutboundMediaDropped { video_access_units, .. })) if video_access_units > 0 => {
                            let mut c = lock();
                            let Some(s) = c.get_mut(&id) else { continue };
                            if let Some(change) = s.rate.on_send_drops(std::time::Instant::now()) {
                                log_rate_change(&id, change);
                            }
                        }
                        Ok(Ok(_)) => {}
                        Ok(Err(_)) => break,
                        Err(_) => {
                            if !lock().contains_key(&id) {
                                break;
                            }
                        }
                    }
                }
            });
        }
        let wa = self.clone();
        tokio::spawn(async move {
            let h = handle.clone();
            let ended = tokio::spawn(async move { h.wait_ended().await });
            let mut connected = false;
            let mut turn = 0u32;
            while !ended.is_finished() {
                if !connected && handle.media_connected() {
                    connected = true;
                    wa.set_call_state(&id, "connected", "");
                }
                if connected {
                    // The video the call settled on, read back each turn: changes that come
                    // with no peer event (our upgrade timing out unanswered) reach the screen
                    // too, and nothing is sent when nothing changed.
                    wa.refresh_video(&id, "");
                    turn = turn.wrapping_add(1);
                    if turn % 5 == 0 {
                        rate_heartbeat(&id, &handle);
                    }
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            log::info!("call {id}: the media ended (hung up on the other side, or the connection was lost; connected: {connected})");
            wa.set_call_state(&id, "ended", "hangup");
        });
    }

    fn channels(id: &str) -> (async_channel::Receiver<Vec<i16>>, async_channel::Sender<Vec<i16>>) {
        let (mic_tx, mic_rx) = async_channel::bounded::<Vec<i16>>(8);
        let (spk_tx, spk_rx) = async_channel::bounded::<Vec<i16>>(32);
        if let Some(s) = lock().get_mut(id) {
            s.mic = Some(mic_tx);
            s.speaker = Some(spk_rx);
        }
        (mic_rx, spk_tx)
    }

    pub async fn answer_call(&self, id: &str) -> Result<(), EngineError> {
        let client = self.client()?;
        let (offer, is_video) = lock()
            .get(id)
            .and_then(|s| s.offer.clone().map(|o| (o, s.video)))
            .ok_or_else(|| err("this call has ended"))?;
        self.set_call_state(id, "connecting", "");
        let (mic, speaker) = Self::channels(id);
        let voip = client.voip();
        let mut builder = voip.accept(&offer).audio(mic, speaker);
        if is_video {
            let (v_in_tx, v_in_rx) = async_channel::bounded::<Vec<u8>>(8);
            let (v_out_tx, v_out_rx) = async_channel::bounded::<VideoFrame>(16);
            if let Some(s) = lock().get_mut(id) {
                s.video_tx = Some(v_in_tx);
                s.video_rx = Some(v_out_rx);
                s.want_key = true;
            }
            builder = builder.video(ChanVideoSource(v_in_rx), ChanVideoSink(v_out_tx));
        }
        let handle = match builder.start().await {
            Ok(h) => Arc::new(h),
            Err(e) => {
                let _ = client.voip().reject(&offer).await;
                self.set_call_state(id, "ended", "failed");
                return Err(err(format!("couldn't answer: {e}")));
            }
        };
        let kept = match lock().get_mut(id) {
            Some(s) => {
                s.handle = Some(handle.clone());
                true
            }
            None => false,
        };
        // Hung up (or ended by the peer) while the answer was on its way: the call we just
        // joined is ended for the peer too, or it would wait on a call nobody shows.
        if !kept {
            log_termination(id, handle.terminate().await);
            return Ok(());
        }
        self.watch_call(id.to_string(), handle);
        Ok(())
    }

    /// Declines a ringing call, or hangs up one in progress. WhatsApp is told either way: a call
    /// with media (placed, or answered) gets `<terminate>`, a ringing offer gets `<reject>`.
    /// Dropping only our side would leave the peer on "reconnecting" until its transport gives up.
    pub async fn decline_call(&self, id: &str) -> Result<(), EngineError> {
        let (offer, handle, state) = {
            let c = lock();
            match c.get(id) {
                Some(s) => (s.offer.clone(), s.handle.clone(), s.state),
                None => return Ok(()),
            }
        };
        let declined = handle.is_none() && state == "ringing";
        // The call screen and the notification go first: they must not wait on the network.
        self.set_call_state(id, "ended", if declined { "declined" } else { "hangup" });
        match (handle, offer) {
            (Some(h), _) => log_termination(id, h.terminate().await),
            // Answering: answer_call sees the call gone once its media is up and ends it then
            // (or rejects the offer if answering fails).
            (None, _) if state == "connecting" => {}
            (None, Some(o)) => self.client()?.voip().reject(&o).await.map_err(err)?,
            (None, None) => {}
        }
        Ok(())
    }

    pub async fn start_call(&self, chat: &str, name: &str, video: bool) -> Result<String, EngineError> {
        let client: Arc<Client> = self.client()?;
        let peer: Jid = chat.parse().map_err(|_| err("not a WhatsApp chat"))?;
        // The call ID comes from WhatsApp; the media channels are made before it.
        let (mic_tx, mic_rx) = async_channel::bounded::<Vec<i16>>(8);
        let (spk_tx, spk_rx) = async_channel::bounded::<Vec<i16>>(32);
        let voip = client.voip();
        let (handle, video_tx, video_rx) = if peer.is_group() {
            let mut builder = voip.group_call_by_id(&peer).audio(mic_rx, spk_tx);
            let (v_tx, v_rx) = if video {
                let (v_in_tx, v_in_rx) = async_channel::bounded::<Vec<u8>>(8);
                let (v_out_tx, v_out_rx) = async_channel::bounded::<VideoFrame>(16);
                builder = builder.video(ChanVideoSource(v_in_rx), ChanVideoSink(v_out_tx));
                (Some(v_in_tx), Some(v_out_rx))
            } else {
                (None, None)
            };
            let h = builder.start().await.map_err(|e| err(format!("couldn't call: {e}")))?;
            (h, v_tx, v_rx)
        } else {
            let mut builder = voip.call(&peer).audio(mic_rx, spk_tx);
            let (v_tx, v_rx) = if video {
                let (v_in_tx, v_in_rx) = async_channel::bounded::<Vec<u8>>(8);
                let (v_out_tx, v_out_rx) = async_channel::bounded::<VideoFrame>(16);
                builder = builder.video(ChanVideoSource(v_in_rx), ChanVideoSink(v_out_tx));
                (Some(v_in_tx), Some(v_out_rx))
            } else {
                (None, None)
            };
            let h = builder.start().await.map_err(|e| err(format!("couldn't call: {e}")))?;
            (h, v_tx, v_rx)
        };
        let id = handle.call_id().to_string();
        let handle = Arc::new(handle);
        let (show, room) = self.call_show(&[chat.to_string()]);
        lock().insert(id.clone(), Slot {
            name: name.to_string(), video, camera: video, peer_video: video, video_request: None, outgoing: true, offer: None, handle: Some(handle.clone()), mic: Some(mic_tx), speaker: Some(spk_rx),
            video_tx, video_rx, video_rotation: 0, want_key: video, video_in: VecDeque::new(), key_asked: None,
            pending_mic: vec![], out: VecDeque::new(), muted: false, state: "ringing", account: self.slot, show, room,
            rate: RateControl::new(),
        });
        self.call_changed(&id, "");
        self.watch_call(id.clone(), handle.clone());
        // Never answered: like WhatsApp's own apps, the call gives up after a while and the
        // peer's phone stops ringing (a group call has no single answer to wait for).
        if !peer.is_group() {
            let (wa, id) = (self.clone(), id.clone());
            tokio::spawn(async move {
                tokio::time::sleep(OUTGOING_RING).await;
                let unanswered = lock().get(&id).is_some_and(|s| s.state == "ringing" && s.outgoing) && !handle.media_connected();
                if unanswered {
                    log::info!("whatsapp call {id}: no answer, hangs up");
                    wa.set_call_state(&id, "ended", "missed");
                    log_termination(&id, handle.terminate().await);
                }
            });
        }
        Ok(id)
    }

    pub async fn set_call_muted(&self, id: &str, muted: bool) -> Result<(), EngineError> {
        let handle = {
            let mut c = lock();
            let s = c.get_mut(id).ok_or_else(|| err("no such call"))?;
            s.muted = muted;
            s.handle.clone()
        };
        if let Some(h) = handle {
            h.set_muted(muted).await.map_err(err)?;
        }
        Ok(())
    }

    /// Reads the call's video negotiation back from whatsapp-rust (the authority on it) and tells
    /// the call screen when what it shows changed: our camera, the peer's, the request to switch.
    fn refresh_video(&self, id: &str, reason: &str) {
        let changed = {
            let mut c = lock();
            let Some(s) = c.get_mut(id) else { return };
            let Some((own, peer)) = s.handle.as_ref().and_then(|h| h.video_states()) else { return };
            apply_video_states(s, own, peer)
        };
        if changed || reason == "video" {
            self.call_changed(id, reason);
        }
    }

    /// Turns our camera on or off during a call. On: answers the peer's request to switch to
    /// video, re-adds our picture to a video call, or asks the peer to upgrade an audio call
    /// (WhatsApp's video states 4 then 1, 1, or 11). Off: stops our picture only (state 6); the
    /// peer's keeps coming. The call screen hears of the change through a call event.
    pub async fn set_call_camera(&self, id: &str, on: bool) -> Result<(), EngineError> {
        let (handle, token) = {
            let c = lock();
            let s = c.get(id).ok_or_else(|| err("this call has ended"))?;
            if s.state != "connected" && s.state != "connecting" {
                return Err(err("the camera turns on once the call is answered"));
            }
            (s.handle.clone().ok_or_else(|| err("this call has ended"))?, s.video_request)
        };
        if !on {
            // An audio call (or our camera already stopped) has no picture to stop: no
            // <video state=6> for a direction that never was.
            if handle.video_states().is_none_or(|(own, _)| own.is_inactive_for_call_mode()) {
                return Ok(());
            }
            handle.stop_video().await.map_err(err)?;
            if let Some(s) = lock().get_mut(id) {
                s.video_tx = None;
                s.want_key = false;
            }
            self.refresh_video(id, "camera");
            return Ok(());
        }
        let (own, peer) = handle.video_states().ok_or_else(|| err("this call has ended"))?;
        let path = camera_on_path(own, peer, token);
        if path == CameraOn::AlreadyOn {
            return Ok(());
        }
        let (v_in_tx, v_in_rx) = async_channel::bounded::<Vec<u8>>(8);
        let (v_out_tx, v_out_rx) = async_channel::bounded::<VideoFrame>(16);
        let (source, sink) = (ChanVideoSource(v_in_rx), ChanVideoSink(v_out_tx));
        let done = match (path, token) {
            (CameraOn::Accept, Some(t)) => handle.accept_video(t, source, sink).await,
            (CameraOn::Resume, _) => handle.resume_video(source, sink).await,
            _ => handle.start_video(source, sink).await,
        };
        if let Err(e) = done {
            // A request that went stale (the peer cancelled it meanwhile) is gone from the screen.
            if path == CameraOn::Accept
                && let Some(s) = lock().get_mut(id)
            {
                s.video_request = None;
            }
            self.refresh_video(id, "video");
            return Err(err(format!("couldn't turn the camera on: {e}")));
        }
        if let Some(s) = lock().get_mut(id) {
            // whatsapp-rust replaced the endpoints: the peer's picture now comes through the new
            // sink, from a keyframe asked for below.
            s.video_tx = Some(v_in_tx);
            s.video_rx = Some(v_out_rx);
            s.video_in.clear();
            s.want_key = true;
            s.video_request = None;
        }
        handle.request_peer_keyframe(KeyframeUrgency::Immediate);
        self.refresh_video(id, "camera");
        Ok(())
    }
}

/// Updates a call's video flags from its negotiation (own, peer); true when they changed.
/// What came of a `<terminate>`: the peer should have been told; when it wasn't, the log says so.
/// How long a call we place rings unanswered before it is hung up.
const OUTGOING_RING: Duration = Duration::from_secs(65);

/// The app's reason for a `<terminate>`, from its own reason (as WhatsApp Web reads it): another
/// of our devices answered or declined, or a call that never got past ringing was missed.
fn end_reason(reason: Option<&str>, ringing: bool) -> &'static str {
    match reason {
        Some("accepted_elsewhere") => "answered_elsewhere",
        Some("rejected_elsewhere") => "declined",
        None | Some("timeout") | Some("group_call_ended") if ringing => "missed",
        _ => "hangup",
    }
}

fn log_termination(id: &str, outcome: whatsapp_rust::voip::CallTermination) {
    use whatsapp_rust::voip::CallTermination as T;
    match outcome {
        T::PeerNotified => log::info!("whatsapp call {id}: terminated, peer notified"),
        T::AlreadyEnded => log::info!("whatsapp call {id}: already ended"),
        T::PartlyNotified { notified, unconfirmed } => {
            log::warn!("whatsapp call {id}: terminate reached {notified} device(s), {unconfirmed} unconfirmed")
        }
        T::LocalOnly(e) => log::warn!("whatsapp call {id}: ended locally only, the peer wasn't told: {e}"),
        other => log::info!("whatsapp call {id}: terminate: {other:?}"),
    }
}

fn apply_video_states(s: &mut Slot, own: VideoState, peer: VideoState) -> bool {
    let (camera, peer_video) = video_flags(own, peer);
    let video = camera || peer_video;
    if !camera {
        // whatsapp-rust released our camera's feed (the peer refused or cancelled the upgrade,
        // or we stopped it): frames the app still sends would go nowhere.
        s.video_tx = None;
        s.want_key = false;
    }
    // A request the peer no longer holds (it cancelled, or it timed out) can't be answered.
    let request = s.video_request.is_some() && peer.is_upgrade_request();
    let changed = (s.camera, s.peer_video, s.video, s.video_request.is_some()) != (camera, peer_video, video, request);
    if !request {
        s.video_request = None;
    }
    (s.camera, s.peer_video, s.video) = (camera, peer_video, video);
    changed
}

/// What turning our camera on takes, from the call's video negotiation (own, peer) as
/// whatsapp-rust holds it, and the peer's pending request to switch to video if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CameraOn {
    /// Our camera is already on (or asked for): nothing to do.
    AlreadyOn,
    /// The peer asked to switch to video: accept its request.
    Accept,
    /// The call is video already (or our picture was stopped): re-add ours without a handshake.
    Resume,
    /// An audio call: ask the peer to upgrade it to video.
    Upgrade,
}

fn camera_on_path(own: VideoState, peer: VideoState, request: Option<VideoUpgradeToken>) -> CameraOn {
    if request.is_some() && peer.is_upgrade_request() {
        CameraOn::Accept
    } else if !own.is_inactive_for_call_mode() {
        CameraOn::AlreadyOn
    } else if own == VideoState::Stopped || !peer.is_inactive_for_call_mode() {
        // whatsapp-rust's own rule for a re-add (its registry's resume_local_video).
        CameraOn::Resume
    } else {
        CameraOn::Upgrade
    }
}

/// (our camera on, the peer's picture coming) from the call's video negotiation (own, peer).
/// Ours counts while an upgrade we asked for waits for the peer, as WhatsApp shows the preview
/// then; the peer's counts only once it sends (not while it asks, pauses or stopped).
fn video_flags(own: VideoState, peer: VideoState) -> (bool, bool) {
    let camera = !own.is_inactive_for_call_mode() && own != VideoState::Paused;
    let peer_video = matches!(peer, VideoState::Enabled | VideoState::UpgradeAccept);
    (camera, peer_video)
}

/// Gives the call the microphone's sound (little-endian 16-bit PCM) and returns what the other
/// side said since the last call, as much as was given (silence when there is none yet).
pub fn call_audio(id: &str, mic: &[u8]) -> Option<Vec<u8>> {
    let mut c = lock();
    let s = c.get_mut(id)?;
    if s.state != "connected" && s.state != "connecting" && !(s.outgoing && s.state == "ringing") {
        return None;
    }
    let samples: Vec<i16> = mic.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    let wanted = if samples.is_empty() { 320 } else { samples.len() };
    // Before the media is up (relay, keys), frames would wait in the queue and be played late,
    // or be dropped further on: none is kept, the sound starts with the media.
    if s.state != "connected" {
        s.pending_mic.clear();
    } else if let Some(tx) = &s.mic {
        if s.muted {
            s.pending_mic.extend(std::iter::repeat_n(0, samples.len()));
        } else {
            s.pending_mic.extend_from_slice(&samples);
        }
        while s.pending_mic.len() >= FRAME {
            let frame: Vec<i16> = s.pending_mic.drain(..FRAME).collect();
            let _ = tx.try_send(frame); // a full queue drops a frame rather than delaying the rest
        }
    }
    if let Some(rx) = &s.speaker {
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

pub fn call_sends_video(id: &str) -> bool {
    lock().get(id).is_some_and(|s| s.camera && s.video_tx.is_some())
}

pub fn call_video_codec(id: &str) -> String {
    // Any WhatsApp call can turn to video: H.264 whatever it started as.
    if lock().contains_key(id) { "h264".into() } else { String::new() }
}

pub fn call_video_keyframe(id: &str) {
    if let Some(h) = lock().get(id).and_then(|s| s.handle.clone()) {
        h.request_peer_keyframe(KeyframeUrgency::Immediate);
    }
}

/// The peer's next frame for the decoder (Annex-B), None when there is none yet. A decoder
/// that fell behind does not play the picture late: the frames before the newest keyframe
/// waiting are dropped, and when none is waiting one is asked of the peer.
pub fn call_video_receive(id: &str) -> Option<Vec<u8>> {
    let mut c = lock();
    let s = c.get_mut(id)?;
    if let Some(rx) = s.video_rx.as_ref() {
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
            None => {
                let due = s.key_asked.is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
                if due
                    && let Some(h) = &s.handle {
                        h.request_peer_keyframe(KeyframeUrgency::Immediate);
                        s.key_asked = Some(std::time::Instant::now());
                    }
            }
        }
    }
    let frame = s.video_in.pop_front()?;
    // WhatsApp's orientation is the quarter turns the picture must be turned back
    // counter-clockwise (1: a quarter turn counter-clockwise, as whatsapp-rust's own player
    // undoes it); the decoder's rotation is clockwise. Read as clockwise, a phone held upright
    // showed upside down.
    s.video_rotation = i64::from((4 - (frame.orientation & 3)) & 3) * 90;
    Some(frame.data)
}

pub fn call_video_rotation(id: &str) -> i64 {
    lock().get(id).map(|s| s.video_rotation).unwrap_or(0)
}

/// Gives the call one encoded camera frame (a full queue drops it rather than adding delay).
/// True when the next frame should be a keyframe, as the app's encoder reads it.
pub fn call_video_send(id: &str, au: Vec<u8>) -> bool {
    let (tx, want_key) = {
        let mut c = lock();
        let Some(s) = c.get_mut(id) else { return false };
        (s.video_tx.clone(), std::mem::take(&mut s.want_key))
    };
    if let Some(tx) = tx {
        let bytes = au.len();
        let sent = tx.try_send(au).is_ok();
        if let Some(s) = lock().get_mut(id) {
            if sent {
                s.rate.note_sent(bytes);
            } else if s.state == "connected" {
                // While the peer's phone rings nothing drains the queue yet: what overflows then
                // says nothing about the path.
                s.rate.note_queue_drop();
            }
        }
    }
    want_key
}

/// The bitrate our camera's encoder should run at, in bits a second: the rate the peer's
/// reports allow, less what the call's FEC takes beside it. 0 when there is no such call.
pub fn call_video_bitrate(id: &str) -> i64 {
    lock().get(id).map(|s| i64::from(s.rate.encoder_bitrate())).unwrap_or(0)
}

/// Once a second while the call is up: frames the call's queue could not take count as the path
/// carrying less than is sent, and FEC's measured share of the wire is taken out of the
/// encoder's target, so video and FEC together stay at the rate chosen.
fn rate_heartbeat(id: &str, handle: &CallHandle) {
    let fec = handle.media_stats().video_fec_bytes_sent;
    let mut c = lock();
    let Some(s) = c.get_mut(id) else { return };
    s.rate.on_fec_sent(fec);
    if s.rate.take_queue_drops() > 0
        && let Some(change) = s.rate.on_capture_drops(std::time::Instant::now())
    {
        log_rate_change(id, change);
    }
}

/// One RTCP packet from the peer read into the camera's rate, as zapfast reads it (see
/// video_rate): keyframe requests hold the rate, the shortest round trip of its blocks, their
/// losses and receiver estimates move it, then what the peer says it receives of our video caps
/// it. `ntp_now` is now in NTP's middle 32 bits.
fn rate_on_rtcp(
    rate: &mut RateControl,
    reports_audio: bool,
    reports_video: bool,
    blocks: &[MediaRtcpReportBlock],
    feedback: &[MediaRtcpFeedback],
    now: std::time::Instant,
    ntp_now: u32,
) -> Vec<video_rate::Change> {
    const PAYLOAD_FEEDBACK: u8 = 206;
    let mut changes = vec![];
    // A PLI or a FIR: a picture the peer could not rebuild.
    if feedback.iter().any(|f| f.packet_type == PAYLOAD_FEEDBACK && matches!(f.fmt, 1 | 4)) {
        rate.on_picture_lost(now);
    }
    // Every block answering one of our sender reports measures the same path; the shortest is
    // the one least held up on the way.
    let round_trip = blocks
        .iter()
        .filter_map(|b| video_rate::round_trip(b.last_sender_report, b.delay_since_last_sender_report, ntp_now))
        .min();
    if let Some(rt) = round_trip {
        changes.extend(rate.on_round_trip(rt, now));
    }
    let losses: Vec<(u32, u8)> = blocks.iter().map(|b| (b.ssrc, b.fraction_lost)).collect();
    let estimates: Vec<u32> = feedback
        .iter()
        .filter(|f| f.packet_type == PAYLOAD_FEEDBACK && f.fmt == 15)
        .filter_map(|f| video_rate::remb_bitrate(&f.fci))
        .collect();
    changes.extend(rate.on_rtcp(reports_audio, reports_video, &losses, &estimates, now));
    // After the estimates, so a path falling short is capped at what it carries even when the
    // same packet's REMB says more. The peer's native video report covers our video alone.
    if reports_video
        && !reports_audio
        && let Some(receiving) = blocks.first().and_then(|b| video_rate::peer_receiving(&b.profile_extension))
    {
        changes.extend(rate.on_peer_receiving(receiving, now));
    }
    changes
}

fn log_rate_change(id: &str, change: video_rate::Change) {
    log::info!("whatsapp call {id}: camera rate {} -> {} kbit/s ({:?})", change.from / 1000, change.to / 1000, change.reason);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    /// An incoming call shows the caller as their chat does, even when it comes from a LID.
    #[test]
    fn caller_names() {
        let dir = std::env::temp_dir().join(format!("omni-wa-call-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let wa = Wa::new(inbox, dir.clone(), 0);
        wa.contact_name("41790000000@s.whatsapp.net", "Alice Martin");
        // The offer's caller_pn names the caller...
        assert_eq!(wa.caller_name("111@lid", Some("111@lid".into()), Some("41790000000@s.whatsapp.net".into()), "Ali"), "Alice Martin");
        // ...but is never learnt as the LID's number: anyone can write one there.
        assert_eq!(wa.alias("111@lid"), None);
        assert_eq!(wa.caller_name("111@lid", None, None, ""), "WhatsApp");
        // A LID known as someone's: another number in an offer doesn't take it over.
        wa.link("555@lid", "41790000000@s.whatsapp.net");
        assert_eq!(wa.caller_name("666@lid", None, Some("41790000000@s.whatsapp.net".into()), "Eve"), "Eve");
        assert_eq!(wa.alias("666@lid"), None);
        assert_eq!(wa.alias("41790000000@s.whatsapp.net").as_deref(), Some("555@lid"));
        wa.contact_name("41791111111@s.whatsapp.net", "Carol");
        assert_eq!(wa.caller_name("555@lid", None, Some("41791111111@s.whatsapp.net".into()), ""), "Alice Martin");
        // Nobody in the address book: the name they chose, then the number, never LID digits.
        assert_eq!(wa.caller_name("222@lid", None, Some("33600000000@s.whatsapp.net".into()), "Bob"), "Bob");
        assert_eq!(wa.caller_name("333@lid", None, Some("33611111111@s.whatsapp.net".into()), ""), "+33611111111");
        assert_eq!(wa.caller_name("444@lid", None, None, "+41∙∙∙∙∙∙∙53"), "WhatsApp");
        assert_eq!(wa.caller_name("33622222222@s.whatsapp.net", None, None, ""), "+33622222222");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn slot(id: &str, state: &'static str) -> (async_channel::Receiver<Vec<i16>>, async_channel::Sender<Vec<i16>>) {
        let (mic_tx, mic_rx) = async_channel::bounded::<Vec<i16>>(8);
        let (spk_tx, spk_rx) = async_channel::bounded::<Vec<i16>>(32);
        lock().insert(id.into(), Slot {
            name: String::new(), video: false, camera: false, peer_video: false, video_request: None, outgoing: false, offer: None, handle: None, mic: Some(mic_tx), speaker: Some(spk_rx),
            video_tx: None, video_rx: None, video_rotation: 0, want_key: false, video_in: VecDeque::new(), key_asked: None,
            pending_mic: vec![], out: VecDeque::new(), muted: false, state, account: 0, show: CallShow::Normal, room: String::new(),
            rate: RateControl::new(),
        });
        (mic_rx, spk_tx)
    }

    #[test]
    fn audio_frames_and_playout() {
        let (mic, speaker) = slot("t", "connected");
        // 20 ms frames (320 samples) in; one 60 ms frame out after three.
        let frame: Vec<u8> = (0..320i16).flat_map(|v| v.to_le_bytes()).collect();
        for _ in 0..3 {
            let out = call_audio("t", &frame).unwrap();
            assert_eq!(out.len(), 640);
        }
        let sent = mic.try_recv().unwrap();
        assert_eq!(sent.len(), FRAME);
        assert_eq!(sent[1], 1);
        // The other side's sound comes back in the size asked for.
        speaker.try_send(vec![7; 500]).unwrap();
        let out = call_audio("t", &frame).unwrap();
        assert_eq!(i16::from_le_bytes([out[0], out[1]]), 7);
        let out = call_audio("t", &frame).unwrap();
        assert_eq!(i16::from_le_bytes([out[358], out[359]]), 7); // 180 samples were left
        assert_eq!(i16::from_le_bytes([out[360], out[361]]), 0);
        lock().remove("t");
        assert!(call_audio("t", &frame).is_none());
    }

    struct Calls(Mutex<Vec<String>>);
    impl crate::inbox::ChangeListener for Calls {
        fn on_change(&self, c: String) {
            if c.contains("\"call\"") {
                self.0.lock().unwrap().push(c);
            }
        }
    }

    /// An offer that came too late to ring reaches the app as a missed call, named as its chat
    /// is; one that rang here says nothing more.
    #[test]
    fn calls_missed_without_ringing_reach_the_app() {
        let dir = std::env::temp_dir().join(format!("omni-wa-missed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let seen = Arc::new(Calls(Mutex::new(vec![])));
        let inbox = Arc::new(Inbox::open(&dir, seen.clone()).unwrap());
        let wa = Wa::new(inbox, dir.clone(), 0);
        wa.contact_name("41790000000@s.whatsapp.net", "Alice Martin");
        let at = wacore::time::Timestamp::from_secs(1_765_000_000).unwrap();
        let jid: Jid = "41790000000@s.whatsapp.net".parse().unwrap();
        wa.on_missed_call(&MissedCall::new(jid.clone(), "MISSED-1".into(), at, MissedReason::Offline));
        let got = seen.0.lock().unwrap().clone();
        assert_eq!(got.len(), 1, "{got:?}");
        let v: serde_json::Value = serde_json::from_str(&got[0]).unwrap();
        assert_eq!(v["kind"], "call");
        assert_eq!(v["data"]["state"], "missed");
        assert_eq!(v["data"]["id"], "MISSED-1");
        assert_eq!(v["data"]["name"], "Alice Martin");
        assert_eq!(v["data"]["reason"], "offline");
        assert_eq!(v["data"]["outgoing"], false);
        // A call that rang here: its own end tells the app, not this.
        let _ = slot("MISSED-2", "ringing");
        wa.on_missed_call(&MissedCall::new(jid, "MISSED-2".into(), at, MissedReason::Remote));
        assert_eq!(seen.0.lock().unwrap().len(), 1);
        lock().remove("MISSED-2");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn peer_rtcp_moves_the_camera_rate() {
        let now = std::time::Instant::now();
        let block = |ssrc, lost| MediaRtcpReportBlock::builder()
            .ssrc(ssrc).fraction_lost(lost).cumulative_lost(0).extended_highest_sequence(0).jitter(0)
            .last_sender_report(0).delay_since_last_sender_report(0).profile_extension(vec![]).build();
        let remb = |fci: Vec<u8>| MediaRtcpFeedback::builder().packet_type(206).fmt(15).sender_ssrc(1).media_ssrc(0).fci(fci).build();
        let mut rate = RateControl::new();
        let start = rate.bitrate();
        // A quarter of our video lost: the rate comes down, and the encoder's with it.
        let changes = rate_on_rtcp(&mut rate, false, true, &[block(9, 64)], &[], now, 0);
        assert_eq!(changes.len(), 1);
        assert!(rate.bitrate() < start);
        // The peer's estimate caps it.
        let fci = vec![b'R', b'E', b'M', b'B', 1, 4 << 2, 0x30, 0xD4, 0, 0, 0, 9]; // 200 kbit/s
        rate_on_rtcp(&mut rate, false, true, &[block(9, 0)], &[remb(fci)], now + Duration::from_secs(1), 0);
        assert_eq!(rate.bitrate(), 200_000);
        // A slot's encoder bitrate is what the app reads.
        let id = "rate-call";
        let _keep = slot(id, "connected");
        assert!(call_video_bitrate(id) > 0 && call_video_bitrate(id) < 700_000);
        assert_eq!(call_video_bitrate("no-such-call"), 0);
        lock().remove(id);
    }

    #[test]
    fn terminate_reasons() {
        assert_eq!(end_reason(Some("accepted_elsewhere"), true), "answered_elsewhere");
        assert_eq!(end_reason(Some("rejected_elsewhere"), true), "declined");
        assert_eq!(end_reason(None, true), "missed");
        assert_eq!(end_reason(Some("timeout"), true), "missed");
        assert_eq!(end_reason(None, false), "hangup");
        assert_eq!(end_reason(Some("timeout"), false), "hangup");
    }

    #[test]
    fn camera_on_paths() {
        use VideoState::*;
        let token = Some(VideoUpgradeToken::from_parts(1, 1));
        // The peer asks to switch an audio call to video: ours on accepts it.
        assert_eq!(camera_on_path(Disabled, UpgradeRequestV2, token), CameraOn::Accept);
        assert_eq!(camera_on_path(Disabled, UpgradeRequest, token), CameraOn::Accept);
        // A request whose token we never got (or that went) is not answered blind.
        assert_eq!(camera_on_path(Disabled, Disabled, token), CameraOn::Upgrade);
        // An audio call: we ask for the upgrade (state 11).
        assert_eq!(camera_on_path(Disabled, Disabled, None), CameraOn::Upgrade);
        // A video call where we stopped our camera, or where only the peer's is on: re-add.
        assert_eq!(camera_on_path(Stopped, Enabled, None), CameraOn::Resume);
        assert_eq!(camera_on_path(Stopped, Stopped, None), CameraOn::Resume);
        assert_eq!(camera_on_path(Disabled, Enabled, None), CameraOn::Resume);
        // Already on, or our request still waits for the peer.
        assert_eq!(camera_on_path(Enabled, Enabled, None), CameraOn::AlreadyOn);
        assert_eq!(camera_on_path(UpgradeRequestV2, Disabled, None), CameraOn::AlreadyOn);
    }

    #[test]
    fn video_flags_follow_negotiation() {
        use VideoState::*;
        assert_eq!(video_flags(Enabled, Enabled), (true, true));
        assert_eq!(video_flags(Disabled, Disabled), (false, false));
        // Our upgrade waits: our preview shows, the peer's picture doesn't come yet.
        assert_eq!(video_flags(UpgradeRequestV2, Disabled), (true, false));
        // The peer asks: nothing of theirs shows until it sends.
        assert_eq!(video_flags(Disabled, UpgradeRequestV2), (false, false));
        // The peer accepted ours.
        assert_eq!(video_flags(Enabled, UpgradeAccept), (true, true));
        // Either camera stopped or paused.
        assert_eq!(video_flags(Stopped, Enabled), (false, true));
        assert_eq!(video_flags(Enabled, Stopped), (true, false));
        assert_eq!(video_flags(Paused, Paused), (false, false));
        // The peer refused our upgrade: back to audio.
        assert_eq!(video_flags(UpgradeReject, Disabled), (false, false));
    }

    #[test]
    fn video_states_update_the_slot() {
        let _keep = slot("tv", "connected");
        let mut c = lock();
        let s = c.get_mut("tv").unwrap();
        let (v_tx, _v_rx) = async_channel::bounded::<Vec<u8>>(1);
        s.video_tx = Some(v_tx);
        s.want_key = true;
        // An audio call turned to video by the peer's accept.
        assert!(apply_video_states(s, VideoState::Enabled, VideoState::UpgradeAccept));
        assert!(s.video && s.camera && s.peer_video && s.video_tx.is_some());
        assert!(!apply_video_states(s, VideoState::Enabled, VideoState::Enabled));
        // Our camera stopped: its feed goes, the peer's picture stays.
        assert!(apply_video_states(s, VideoState::Stopped, VideoState::Enabled));
        assert!(s.video && !s.camera && s.peer_video && s.video_tx.is_none() && !s.want_key);
        // The peer's stopped too: an audio call again.
        assert!(apply_video_states(s, VideoState::Stopped, VideoState::Stopped));
        assert!(!s.video);
        // The peer's request to switch to video lasts while the peer holds it.
        s.video_request = Some(VideoUpgradeToken::from_parts(1, 2));
        assert!(!apply_video_states(s, VideoState::Stopped, VideoState::UpgradeRequestV2));
        assert!(s.video_request.is_some());
        assert!(apply_video_states(s, VideoState::Stopped, VideoState::UpgradeCancelByTimeout));
        assert!(s.video_request.is_none());
        c.remove("tv");
    }
}
