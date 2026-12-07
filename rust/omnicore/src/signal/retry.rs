//! Asking for a message again when it can't be opened here (a session out of step, a group
//! message whose sender key never arrived): the sender's device gets a DecryptionErrorMessage
//! (Content field 8: the failed message's ratchet key when it had one, its sent time, the
//! sender's device ID), sent unencrypted as plaintext content (marker byte 0xC0 ‖ Content ‖
//! 0x80, envelope type 8). Signal's apps answer it by starting a new session with this device
//! and sending the message again (with their sender key first, for a group message).
//!
//! Asked once per message, and only a few times per device in a while, so two devices that
//! can't read each other don't ask back and forth.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};

use serde_json::json;

use super::Signal;
use super::session;
use super::store::b64;
use crate::tt::pb;

/// Envelope and sealed-sender type of plaintext content.
pub const TYPE_PLAINTEXT: u64 = 8;
/// At most this many requests per device in WINDOW_MS.
const PER_DEVICE: usize = 10;
const WINDOW_MS: i64 = 5 * 60 * 1000;

/// One message to ask for again.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub sender: String,
    pub device: u32,
    /// The failed message's sent time (ms).
    pub timestamp: u64,
    /// The ratchet key of the failed 1:1 message (none for a group message).
    pub ratchet_key: Option<Vec<u8>>,
    /// The sender device's registration ID, when known (the server checks it).
    pub registration_id: u32,
}

impl Ask {
    /// For a 1:1 message (PreKeySignalMessage or SignalMessage) that didn't open.
    pub fn session(sender: &str, device: u32, timestamp: u64, prekey: bool, body: &[u8], known_registration: u32) -> Ask {
        let (ratchet_key, registration_id) = if prekey {
            match session::parse_prekey_message(body) {
                Ok(p) => (session::parse_message(&p.message).ok().map(|m| m.ratchet), p.registration_id),
                Err(_) => (None, known_registration),
            }
        } else {
            (session::parse_message(body).ok().map(|m| m.ratchet), known_registration)
        };
        Ask { sender: sender.into(), device, timestamp, ratchet_key, registration_id }
    }

    /// For a group (sender key) message that didn't open.
    pub fn group(sender: &str, device: u32, timestamp: u64, known_registration: u32) -> Ask {
        Ask { sender: sender.into(), device, timestamp, ratchet_key: None, registration_id: known_registration }
    }
}

/// Whether a failure is worth asking about: not a message already read (a repeat).
pub fn worth_asking(error: &str) -> bool {
    !error.contains("already used")
}

/// The DecryptionErrorMessage: ratchetKey 1, timestamp 2, deviceId 3.
pub fn decryption_error(a: &Ask) -> Vec<u8> {
    let mut m = Vec::new();
    if let Some(k) = &a.ratchet_key {
        pb::bytes(&mut m, 1, k);
    }
    pb::num(&mut m, 2, a.timestamp);
    pb::num(&mut m, 3, u64::from(a.device));
    m
}

/// The plaintext content carrying it: 0xC0 ‖ Content { decryptionErrorMessage 8 } ‖ 0x80.
pub fn plaintext_content(a: &Ask) -> Vec<u8> {
    let mut c = vec![0xC0];
    pb::bytes(&mut c, 8, &decryption_error(a));
    c.push(0x80);
    c
}

#[derive(Default)]
struct Asked {
    messages: HashSet<(String, u32, u64)>,
    recent: HashMap<(String, u32), Vec<i64>>,
}

static ASKED: LazyLock<Mutex<Asked>> = LazyLock::new(Mutex::default);

/// True when this message may be asked for now (and records it).
fn first_ask(a: &Ask, now: i64) -> bool {
    let mut s = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    if s.messages.len() > 2000 {
        s.messages.clear();
    }
    if !s.messages.insert((a.sender.clone(), a.device, a.timestamp)) {
        return false;
    }
    let times = s.recent.entry((a.sender.clone(), a.device)).or_default();
    times.retain(|t| now - *t < WINDOW_MS);
    if times.len() >= PER_DEVICE {
        return false;
    }
    times.push(now);
    true
}

/// A DecryptionErrorMessage read back: (ratchet key, sent time, device ID).
pub fn parse_decryption_error(b: &[u8]) -> (Option<Vec<u8>>, u64, u32) {
    let m = pb::Msg::parse(b);
    let k = m.bytes(1);
    ((!k.is_empty()).then(|| k.to_vec()), m.num(2), m.num(3) as u32)
}

impl Signal {
    /// A peer device couldn't read a message from here: when it names the ratchet key of our
    /// session with it, that session is dropped, so the next message starts a new one from the
    /// device's pre-keys. (Messages aren't kept here to send again.)
    pub(super) fn peer_could_not_read(&self, sender: &str, device: u32, dem: &[u8]) {
        let (ratchet, _, for_device) = parse_decryption_error(dem);
        let ours = self.store.account().map(|a| a.device_id).unwrap_or(0);
        if for_device != ours {
            return;
        }
        let Some(ratchet) = ratchet else {
            // A group message (sender key): our sender key goes to them again with the next one.
            self.store.put(&format!("sk_reset.{sender}"), crate::inbox::now_ms().to_string().as_bytes());
            return;
        };
        let at = super::recv::addr(super::store::Ident::Aci, sender, device);
        let _held = self.session_lock();
        if session::Record::load(&self.store, &at).sends_with(&ratchet) {
            self.store.remove_session(&at);
            log::info!("signal: a contact's device couldn't read a message from here; its session starts again");
        }
    }

    /// Sends the request for a message that didn't open to the device that sent it.
    pub(super) async fn ask_again(&self, a: Ask) {
        let now = crate::inbox::now_ms();
        // Asked per account: a group message both accounts got is each one's to ask for.
        let scoped = Ask { sender: format!("{}|{}", self.slot, a.sender), ..a.clone() };
        if a.sender.is_empty() || a.device == 0 || !first_ask(&scoped, now) {
            return;
        }
        let Ok(conn) = self.conn() else { return };
        let body = json!({
            "messages": [{ "type": TYPE_PLAINTEXT, "destinationDeviceId": a.device, "destinationRegistrationId": a.registration_id,
                           "content": b64(&plaintext_content(&a)) }],
            "timestamp": now, "online": false, "urgent": true,
        });
        match conn.request("PUT", &format!("/v1/messages/{}", a.sender), Some(&body), &[]).await {
            Ok(r) if r.ok() => log::info!("signal: asked a contact's device to send a message again"),
            Ok(r) => log::info!("signal: resend request refused ({})", r.status),
            Err(e) => log::info!("signal: resend request: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(ts: u64) -> Ask {
        Ask { sender: "00000000-0000-0000-0000-00000000000a".into(), device: 2, timestamp: ts, ratchet_key: Some(vec![5; 33]), registration_id: 7 }
    }

    #[test]
    fn plaintext_layout() {
        let c = plaintext_content(&ask(1_700_000_000_123));
        assert_eq!((c[0], *c.last().unwrap()), (0xC0, 0x80));
        // What the receiving side reads back from it.
        let inner = pb::Msg::parse(&c[1..c.len() - 1]);
        let m = pb::Msg::parse(inner.bytes(8));
        assert_eq!(m.bytes(1), &[5u8; 33][..]);
        assert_eq!((m.num(2), m.num(3)), (1_700_000_000_123, 2));
        let parsed = super::super::content::parse_content(&c[1..c.len() - 1]);
        assert_eq!(parse_decryption_error(&parsed.decryption_error), (Some(vec![5; 33]), 1_700_000_000_123, 2));
    }

    #[test]
    fn group_request_has_no_ratchet_key() {
        let a = Ask::group("x", 3, 42, 0);
        let m = decryption_error(&a);
        assert!(pb::Msg::parse(&m).bytes(1).is_empty());
    }

    #[test]
    fn asked_once_and_capped_per_device() {
        let a = ask(1);
        assert!(first_ask(&a, 0));
        assert!(!first_ask(&a, 1));
        let mut b = ask(0);
        b.device = 9;
        let n = (100..120).filter(|t| first_ask(&Ask { timestamp: *t, ..b.clone() }, 10)).count();
        assert_eq!(n, PER_DEVICE);
        // Later, again.
        assert!(first_ask(&Ask { timestamp: 500, ..b }, 10 + WINDOW_MS));
    }

    #[test]
    fn repeats_are_not_asked_about() {
        assert!(!worth_asking("old message (key already used)"));
        assert!(worth_asking("bad message MAC"));
    }
}
