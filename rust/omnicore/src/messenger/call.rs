//! Messenger calls: the signalling half (`msgr::rpsig`, `msgr::mw`).
//!
//! What works: the signalling socket, incoming RINGs (the app's call screen rings with the
//! caller's name), the end of a ring (DISMISS: answered or declined elsewhere, caller hung up),
//! declining (HANGUP IGNORE_CALL), and the answers the server expects to its requests.
//!
//! Not yet: answering and placing calls. Both need the media side, a WebRTC peer connection
//! to Meta's SFU (ICE, DTLS-SRTP, Opus), which the engine does not have, and on
//! end-to-end encrypted chats the call's own encryption, never observed. Until then the
//! listener stays behind the `msgr.calls` setting ("1"), off by default, so nobody gets a ring
//! they cannot pick up.

use std::time::Duration;

use serde_json::json;

use super::{Msgr, NET, R, err};
use crate::msgr::mw::{self, Message, Ring};
use crate::msgr::rpsig::{self, Signaling};

/// The setting that turns the signalling listener on.
pub const ENABLED: &str = "msgr.calls";
/// A ring nobody answers or dismisses is dropped after this long.
const RING_TIMEOUT: Duration = Duration::from_secs(90);

pub const NOT_ANSWERABLE: &str = "Messenger calls can't be answered in Mosaik yet: answer in Messenger.";
pub const NOT_PLACEABLE: &str = "Messenger calls can't be placed from Mosaik yet.";

/// One call the app knows.
pub(super) struct Call {
    session: mw::Session,
    /// How the private space lets it show (decided as it rings).
    show: crate::private_space::CallShow,
    name: String,
    video: bool,
    state: &'static str,
}

/// The app's ID of a call: its conference.
pub fn call_id(conference: &str) -> String {
    format!("msgr:{conference}")
}

impl Msgr {
    /// Whether this account knows the call (several Messenger accounts: the one it rang on
    /// answers for it).
    pub fn has_call(&self, id: &str) -> bool {
        self.lock().calls.contains_key(id)
    }

    fn calls_enabled(&self) -> bool {
        self.inbox.setting(ENABLED).as_deref() == Some("1")
    }

    /// Keeps the signalling socket of a connection open while it is the current one.
    pub(super) fn start_calls(&self, generation: u64) {
        if !self.calls_enabled() {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            let mut wait = Duration::from_secs(5);
            loop {
                if me.generation() != generation || !me.paired() {
                    return;
                }
                let (Some(cookies), Some(fbid)) = (me.get("cookies"), me.me()) else { return };
                let device = me.device_id();
                let region = me.get("region");
                match rpsig::open(&rpsig::MESSENGER, &cookies, &me.ua(), &fbid, &device, region.as_deref()).await {
                    Ok((sig, mut rx)) => {
                        log::info!("messenger call: signalling connected");
                        let opened = std::time::Instant::now();
                        me.lock().sig = Some(sig.clone());
                        loop {
                            tokio::select! {
                                m = rx.recv() => match m {
                                    Some(m) => me.on_signal(&sig, &fbid, m),
                                    None => break,
                                },
                                _ = tokio::time::sleep(Duration::from_secs(5)) => {
                                    if me.generation() != generation {
                                        sig.close();
                                        return;
                                    }
                                }
                            }
                        }
                        me.lock().sig = None;
                        // Only a connection that lasted starts the waits again: one that the
                        // server drops right after opening must not be reopened every 5 s.
                        if opened.elapsed() >= crate::messenger::LASTED {
                            wait = Duration::from_secs(5);
                        }
                    }
                    Err(e) => log::warn!("messenger call: signalling not connected: {e}"),
                }
                tokio::time::sleep(crate::client_id::jitter(wait, 0.2)).await;
                wait = (wait * 2).min(Duration::from_secs(300));
            }
        });
    }

    fn call_changed(&self, id: &str, reason: &str) {
        let (data, show) = {
            let i = self.lock();
            let Some(c) = i.calls.get(id) else { return };
            (json!({ "id": id, "network": NET, "state": c.state, "name": c.name, "video": c.video, "outgoing": false, "reason": reason }), c.show)
        };
        self.inbox.emit_call(NET, show, data);
    }

    fn end_call(&self, id: &str, reason: &str) {
        {
            let mut i = self.lock();
            let Some(c) = i.calls.get_mut(id) else { return };
            if c.state == "ended" {
                return;
            }
            c.state = "ended";
        }
        self.call_changed(id, reason);
        self.lock().calls.remove(id);
    }

    /// One message of the signalling socket.
    fn on_signal(&self, sig: &Signaling, fbid: &str, m: Message) {
        if m.is_response() {
            return;
        }
        let id = call_id(&m.conference());
        match m.kind() {
            mw::RING => {
                let ring = match Ring::parse(&m) {
                    Ok(r) => r,
                    Err(e) => {
                        log::warn!("messenger call: {e}");
                        return;
                    }
                };
                let mut session = mw::Session::new(&ring.conference, &ring.server_info, fbid);
                if ring.conference_type != 0 {
                    session.conference_type = ring.conference_type;
                }
                let busy = self.lock().calls.values().any(|c| c.state != "ringing" && c.state != "ended");
                let status = if busy { mw::DEVICE_IN_ANOTHER_CALL } else { mw::DEVICE_OK };
                let _ = sig.send(&session.response(&m, mw::B_RING_RESPONSE, Some(mw::ring_response(status))));
                // A RING is delivered again to a socket opened during the call, and retried.
                if busy || self.lock().calls.contains_key(&id) {
                    return;
                }
                let name = Some(ring.caller_name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.contact_name(&ring.caller));
                // A one-to-one thread's key is the other person's ID; an encrypted chat's is theirs too.
                let portals = [ring.caller.clone(), format!("{}@msgr", ring.caller)];
                let room = self.inbox.dm_room_of(NET, &self.me().unwrap_or_default(), &portals, &ring.caller);
                let show = self.inbox.private.call_show(&room);
                self.lock().calls.insert(id.clone(), Call { session, show, name, video: ring.video, state: "ringing" });
                self.call_changed(&id, "");
                let me = self.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(RING_TIMEOUT).await;
                    if me.lock().calls.get(&id).is_some_and(|c| c.state == "ringing") {
                        me.end_call(&id, "missed");
                    }
                });
            }
            kind => {
                // Every request is answered, for a call we know or not.
                let ack = {
                    let mut i = self.lock();
                    match i.calls.get_mut(&id) {
                        Some(c) => c.session.ack(&m),
                        None => mw::Session::new(&m.conference(), &m.server_info(), fbid).ack(&m),
                    }
                };
                let _ = sig.send(&ack);
                match kind {
                    mw::DISMISS => {
                        let reason = m.body.sub(mw::B_DISMISS_REQUEST).map_or(0, |d| d.int(1));
                        self.end_call(&id, mw::dismiss_reason(reason));
                    }
                    mw::HANGUP => self.end_call(&id, "hangup"),
                    _ => {}
                }
            }
        }
    }

    pub fn answer_call(&self, _id: &str) -> R<()> {
        Err(err(NOT_ANSWERABLE))
    }

    pub fn start_call(&self, _portal: &str) -> R<String> {
        Err(err(NOT_PLACEABLE))
    }

    /// Declines a ringing call (the caller sees it declined; our other devices keep ringing
    /// until the caller gives up).
    pub fn decline_call(&self, id: &str) -> R<()> {
        let (msg, sig) = {
            let mut i = self.lock();
            let sig = i.sig.clone();
            let Some(c) = i.calls.get_mut(id) else { return Ok(()) };
            let reason = if c.state == "ringing" { mw::HANGUP_IGNORE_CALL } else { mw::HANGUP_CALL };
            (c.session.request(mw::HANGUP, mw::B_HANGUP_REQUEST, Some(mw::hangup_request(reason))), sig)
        };
        let sent = sig.ok_or_else(|| "the signalling socket is closed".to_string()).and_then(|s| s.send(&msg));
        self.end_call(id, "declined");
        sent.map_err(err)
    }

    /// Ends the calls of an older connection.
    pub(super) fn end_all_calls(&self) {
        let ids: Vec<String> = {
            let mut i = self.lock();
            if let Some(s) = i.sig.take() {
                s.close();
            }
            i.calls.keys().cloned().collect()
        };
        for id in ids {
            self.end_call(&id, "hangup");
        }
    }
}
