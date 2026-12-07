//! Telegram one-to-one calls: the signaling (phone.requestCall, receivedCall, acceptCall,
//! confirmCall, discardCall) and the end-to-end key exchange of
//! https://core.telegram.org/api/end-to-end/voice-calls, with the key's four emoji shown on
//! the call screen so both sides can compare them.
//!
//! The sound is `voip.rs` (tgcalls' InstanceV2Impl protocol, 7.0.0 / 8.0.0 / 9.0.0): it starts
//! once the final phoneCall brings the agreed version, the relays and peer-to-peer permission;
//! its signalling travels through phone.sendSignalingData / updatePhoneCallSignalingData.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use grammers_client::tl;
use num_bigint::BigUint;
use serde_json::json;
use sha1::Sha1;
use sha2::{Digest, Sha256};

use super::{NET, R, Tg, err};

/// The protocol offered and accepted: Telegram's documented layers (tdesktop's kMinLayer,
/// tgcalls' GetConnectionMaxLayer) and the library versions voip.rs speaks.
const MIN_LAYER: i32 = 65;
const MAX_LAYER: i32 = 92;
use super::voip::{self, LIBRARY_VERSIONS};

/// An outgoing call nobody answers is hung up after this (the official apps do the same).
const RING_TIMEOUT: Duration = Duration::from_secs(60);

/// Calls' IDs for the app: "tg:" and Telegram's call ID.
const PREFIX: &str = "tg:";

fn protocol() -> tl::enums::PhoneCallProtocol {
    tl::enums::PhoneCallProtocol::Protocol(tl::types::PhoneCallProtocol {
        udp_p2p: true,
        udp_reflector: true,
        min_layer: MIN_LAYER,
        max_layer: MAX_LAYER,
        library_versions: LIBRARY_VERSIONS.iter().map(|s| s.to_string()).collect(),
    })
}

// ---- The key exchange (pure, tested below) ----

/// Telegram's Diffie-Hellman group (messages.getDhConfig).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Dh {
    pub g: i32,
    pub p: Vec<u8>,
}

/// Whether the group is the safe one the docs ask for: a 2048-bit safe prime p, and a g in
/// 2..=7 that generates its subgroup of order (p-1)/2. Slow (a primality test): once per p.
pub(crate) fn check_dh(dh: &Dh) -> bool {
    (2..=7).contains(&dh.g) && grammers_crypto::two_factor_auth::check_p_and_g(&dh.p, &dh.g)
}

/// A 2048-bit secret (a or b): our randomness mixed with the server's, as the docs advise.
pub(crate) fn secret(server_random: &[u8]) -> [u8; 256] {
    let mut s = [0u8; 256];
    getrandom::getrandom(&mut s).expect("system randomness");
    for (x, r) in s.iter_mut().zip(server_random) {
        *x ^= r;
    }
    s
}

fn pad256(b: Vec<u8>) -> Vec<u8> {
    if b.len() >= 256 {
        return b;
    }
    let mut out = vec![0u8; 256 - b.len()];
    out.extend_from_slice(&b);
    out
}

fn power(base: &[u8], exp: &[u8], p: &[u8]) -> Vec<u8> {
    let r = BigUint::from_bytes_be(base).modpow(&BigUint::from_bytes_be(exp), &BigUint::from_bytes_be(p));
    pad256(r.to_bytes_be())
}

/// g^x mod p, 256 bytes big-endian: g_a for the caller, g_b for the callee.
pub(crate) fn public(dh: &Dh, x: &[u8]) -> Vec<u8> {
    power(&(dh.g as u32).to_be_bytes(), x, &dh.p)
}

/// The docs' checks of a public value: 1 < g_x < p-1, and 2^(2048-64) <= g_x <= p - 2^(2048-64).
pub(crate) fn check_public(gx: &[u8], p: &[u8]) -> bool {
    let gx = BigUint::from_bytes_be(gx);
    let p = BigUint::from_bytes_be(p);
    let one = BigUint::from(1u8);
    let low = &one << (2048 - 64);
    if p <= &low << 1u8 {
        return false;
    }
    gx > one && gx < &p - &one && gx >= low && gx <= &p - &low
}

/// The key's fingerprint: the 64 lower-order bits of SHA1(key), as MTProto's key IDs.
pub(crate) fn fingerprint(key: &[u8]) -> i64 {
    let h = Sha1::digest(key);
    i64::from_le_bytes(h[12..20].try_into().unwrap())
}

/// The key's four emoji, as the official apps show them: SHA256(key || g_a), four 64-bit
/// big-endian numbers, each picking from the same 333 emoji.
pub(crate) fn emojis(key: &[u8], g_a: &[u8]) -> Vec<&'static str> {
    let h = Sha256::new().chain_update(key).chain_update(g_a).finalize();
    (0..4)
        .map(|i| {
            let n = u64::from_be_bytes(h[8 * i..8 * i + 8].try_into().unwrap()) & 0x7fff_ffff_ffff_ffff;
            EMOJIS[(n % EMOJIS.len() as u64) as usize]
        })
        .collect()
}

/// The caller's side, once the callee's g_b is in: the key and its fingerprint.
pub(crate) fn caller_key(dh: &Dh, a: &[u8], g_b: &[u8]) -> Result<(Vec<u8>, i64), &'static str> {
    if !check_public(g_b, &dh.p) {
        return Err("the other side's key is unsafe");
    }
    let key = power(g_b, a, &dh.p);
    let fp = fingerprint(&key);
    Ok((key, fp))
}

/// The callee's side, once the caller's g_a is in: checks it against the hash the call came
/// with and the caller's fingerprint, then gives the key.
pub(crate) fn callee_key(dh: &Dh, b: &[u8], g_a: &[u8], g_a_hash: &[u8], key_fingerprint: i64) -> Result<Vec<u8>, &'static str> {
    if Sha256::digest(g_a).as_slice() != g_a_hash {
        return Err("the caller's key doesn't match the one announced");
    }
    if !check_public(g_a, &dh.p) {
        return Err("the other side's key is unsafe");
    }
    let key = power(g_a, b, &dh.p);
    if fingerprint(&key) != key_fingerprint {
        return Err("the keys don't match");
    }
    Ok(key)
}

// ---- Calls ----

struct Call {
    /// The Telegram account the call is on (its slot).
    account: u32,
    tg_id: i64,
    access_hash: i64,
    name: String,
    video: bool,
    outgoing: bool,
    state: &'static str,
    dh: Option<Dh>,
    /// Our secret: a for the caller, b for the callee.
    secret: Option<[u8; 256]>,
    /// The caller's g_a: ours when calling, the other side's once it is in.
    g_a: Vec<u8>,
    /// What an incoming call announced of g_a.
    g_a_hash: Vec<u8>,
    key_fingerprint: i64,
    emojis: String,
    muted: bool,
    connected_at: Option<Instant>,
    /// The agreed key (256 bytes), once both sides have it.
    key: Vec<u8>,
    /// The sound, once the final phoneCall came; signalling that came before it waits.
    voip: Option<std::sync::Arc<voip::Voip>>,
    /// Set as the sound starts (before it is ready): a second final phoneCall (the update
    /// and the answer to our request both bring one) doesn't start another.
    media_started: bool,
    pending_sig: Vec<Vec<u8>>,
    pending_mic: Vec<i16>,
    out: std::collections::VecDeque<i16>,
    /// How the private space lets it show (decided as it rings).
    show: crate::private_space::CallShow,
}

/// 16 kHz mono PCM in (the microphone), the same amount out (the other side).
pub(crate) fn call_audio(id: &str, mic: &[u8]) -> Option<Vec<u8>> {
    let mut c = calls();
    let s = c.get_mut(id)?;
    let samples: Vec<i16> = mic.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    let wanted = if samples.is_empty() { voip::FRAME } else { samples.len() };
    if let Some(v) = s.voip.clone() {
        if s.muted {
            s.pending_mic.extend(std::iter::repeat_n(0, samples.len()));
        } else {
            s.pending_mic.extend_from_slice(&samples);
        }
        while s.pending_mic.len() >= voip::FRAME {
            let frame: Vec<i16> = s.pending_mic.drain(..voip::FRAME).collect();
            let _ = v.mic.try_send(frame);
        }
        let mut rx = v.speaker.lock().unwrap_or_else(|e| e.into_inner());
        while let Ok(f) = rx.try_recv() {
            s.out.extend(f);
        }
        while s.out.len() > 16_000 {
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

/// The STUN and TURN servers of a call (phoneConnectionWebrtc; Telegram's own reflectors,
/// phoneConnection, speak another protocol).
fn servers_of(conns: &[tl::enums::PhoneConnection]) -> voip::Servers {
    let mut s = voip::Servers::default();
    for c in conns {
        let tl::enums::PhoneConnection::Webrtc(w) = c else { continue };
        for host in [&w.ip, &w.ipv6] {
            let Ok(ip) = host.parse::<std::net::IpAddr>() else { continue };
            let addr = std::net::SocketAddr::new(ip, w.port as u16);
            if w.stun {
                s.stun.push(addr);
            }
            if w.turn && !w.username.is_empty() && !w.password.is_empty() {
                s.turn.push((addr, w.username.clone(), w.password.clone()));
            }
        }
    }
    s
}

/// The version the call runs and its framing, or why it can't.
fn agreed_version(k: &tl::types::PhoneCall) -> Result<bool, String> {
    let tl::enums::PhoneCallProtocol::Protocol(p) = &k.protocol;
    let v = p.library_versions.first().ok_or("the call came without a protocol version")?;
    let reliable = voip::reliable_framing(v).ok_or_else(|| format!("unsupported call protocol {v}"))?;
    if let Some(tl::enums::DataJson::Json(d)) = &k.custom_parameters
        && let Ok(params) = serde_json::from_str::<serde_json::Value>(&d.data) {
            for name in ["network_use_mtproto", "network_kcp_experiment"] {
                if params[name].as_bool() == Some(true) {
                    return Err(format!("unsupported call parameter {name}"));
                }
            }
        }
    Ok(reliable)
}

fn calls() -> std::sync::MutexGuard<'static, HashMap<String, Call>> {
    static CALLS: OnceLock<Mutex<HashMap<String, Call>>> = OnceLock::new();
    CALLS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// The group Telegram last sent, with its version (checked once).
fn dh_cache() -> std::sync::MutexGuard<'static, Option<(i32, Dh)>> {
    static DH: OnceLock<Mutex<Option<(i32, Dh)>>> = OnceLock::new();
    DH.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn is_call(id: &str) -> bool {
    id.starts_with(PREFIX)
}

/// The account slot a call is on.
pub(crate) fn call_account(id: &str) -> Option<u32> {
    calls().get(id).map(|c| c.account)
}

fn app_id(tg_id: i64) -> String {
    format!("{PREFIX}{tg_id}")
}

fn input_call(c: &Call) -> tl::enums::InputPhoneCall {
    tl::enums::InputPhoneCall::Call(tl::types::InputPhoneCall { id: c.tg_id, access_hash: c.access_hash })
}

fn reason_of(r: &Option<tl::enums::PhoneCallDiscardReason>) -> &'static str {
    use tl::enums::PhoneCallDiscardReason as D;
    match r {
        Some(D::Busy) => "busy",
        Some(D::Missed) => "missed",
        Some(D::Disconnect) => "failed",
        _ => "hangup",
    }
}

impl Tg {
    /// How a call with a person (their chat's ID here) may show, as the private space says.
    fn call_show(&self, remote: &str) -> crate::private_space::CallShow {
        let room = self.inbox.dm_room_of(NET, &self.me().unwrap_or_default(), &[remote.to_string()], remote);
        self.inbox.private.call_show(&room)
    }

    fn call_changed(&self, id: &str, reason: &str) {
        let (data, show) = {
            let c = calls();
            let Some(c) = c.get(id) else { return };
            let data = json!({
                "id": id, "network": NET, "state": c.state, "name": c.name, "video": c.video, "outgoing": c.outgoing,
                "reason": reason, "emojis": c.emojis, "audio": true,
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
            if state == "connected" {
                c.connected_at = Some(Instant::now());
            }
        }
        self.call_changed(id, reason);
        if state == "ended"
            && let Some(c) = calls().remove(id)
            && let Some(v) = c.voip {
                v.stop();
            }
    }

    fn person(&self, user: i64) -> String {
        let room = self.room_of_remote(&user.to_string());
        room.and_then(|r| self.inbox.db().query_row("SELECT name FROM room WHERE room_id=?", [&r], |r| r.get::<_, String>(0)).ok())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Telegram".into())
    }

    /// Telegram's group, checked: from the cache when Telegram says it hasn't changed.
    async fn dh_config(&self) -> R<(Dh, Vec<u8>)> {
        let client = self.client()?;
        let cached = dh_cache().clone();
        let version = cached.as_ref().map_or(0, |c| c.0);
        let r = client.invoke(&tl::functions::messages::GetDhConfig { version, random_length: 256 }).await.map_err(err)?;
        match r {
            tl::enums::messages::DhConfig::NotModified(n) => {
                let (_, dh) = cached.ok_or_else(|| err("Telegram sent no call parameters"))?;
                Ok((dh, n.random))
            }
            tl::enums::messages::DhConfig::Config(c) => {
                let dh = Dh { g: c.g, p: c.p };
                if cached.as_ref().is_none_or(|(_, d)| *d != dh) {
                    let check = dh.clone();
                    let ok = tokio::task::spawn_blocking(move || check_dh(&check)).await.unwrap_or(false);
                    if !ok {
                        return Err(err("Telegram sent unsafe call parameters"));
                    }
                }
                *dh_cache() = Some((c.version, dh.clone()));
                Ok((dh, c.random))
            }
        }
    }

    /// Calls a person (a private chat): rings them; the call goes on in on_phone_call.
    pub async fn start_call(&self, remote: &str, name: &str) -> R<String> {
        let client = self.client()?;
        let peer = self.peer(remote).await?;
        if peer.id.kind() != grammers_client::session::types::PeerKind::User {
            return Err(err("Telegram calls are only to people"));
        }
        let user: tl::enums::InputUser = (&peer).into();
        let (dh, random) = self.dh_config().await?;
        let a = secret(&random);
        let g_a = public(&dh, &a);
        let mut rid = [0u8; 4];
        getrandom::getrandom(&mut rid).map_err(err)?;
        let req = tl::functions::phone::RequestCall {
            video: false,
            user_id: user,
            random_id: i32::from_le_bytes(rid),
            g_a_hash: Sha256::digest(&g_a).to_vec(),
            protocol: protocol(),
        };
        let tl::enums::phone::PhoneCall::Call(r) = client.invoke(&req).await.map_err(call_err)?;
        let (tg_id, access_hash) = match &r.phone_call {
            tl::enums::PhoneCall::Waiting(w) => (w.id, w.access_hash),
            tl::enums::PhoneCall::Requested(w) => (w.id, w.access_hash),
            tl::enums::PhoneCall::Discarded(d) => return Err(err(format!("the call ended ({})", reason_of(&d.reason)))),
            _ => return Err(err("Telegram didn't start the call")),
        };
        let id = app_id(tg_id);
        let show = self.call_show(remote);
        calls().insert(id.clone(), Call {
            account: self.slot, tg_id, access_hash, name: name.to_string(), video: false, outgoing: true, state: "ringing",
            dh: Some(dh), secret: Some(a), g_a, g_a_hash: vec![], key_fingerprint: 0, emojis: String::new(), muted: false, connected_at: None,
            key: vec![], voip: None, media_started: false, pending_sig: vec![], pending_mic: vec![], out: Default::default(), show,
        });
        self.call_changed(&id, "");
        let me = self.clone();
        let ring = id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(RING_TIMEOUT).await;
            if calls().get(&ring).is_some_and(|c| c.state == "ringing") {
                let _ = me.discard(&ring, tl::enums::PhoneCallDiscardReason::Missed).await;
                me.set_call_state(&ring, "ended", "missed");
            }
        });
        Ok(id)
    }

    /// An updatePhoneCall: rings, completes the key exchange, or ends the call.
    pub(super) fn on_phone_call(&self, pc: &tl::enums::PhoneCall) {
        use tl::enums::PhoneCall as P;
        match pc {
            P::Requested(r) => {
                let id = app_id(r.id);
                if calls().contains_key(&id) {
                    return;
                }
                let name = self.person(r.admin_id);
                // A person's chat is filed under their user ID.
                let show = self.call_show(&r.admin_id.to_string());
                calls().insert(id.clone(), Call {
                    account: self.slot, tg_id: r.id, access_hash: r.access_hash, name, video: r.video, outgoing: false, state: "ringing",
                    dh: None, secret: None, g_a: vec![], g_a_hash: r.g_a_hash.clone(), key_fingerprint: 0, emojis: String::new(), muted: false,
                    connected_at: None,
                    key: vec![], voip: None, media_started: false, pending_sig: vec![], pending_mic: vec![], out: Default::default(), show,
                });
                self.call_changed(&id, "");
                // Tells the caller's app that this device rings.
                let me = self.clone();
                let peer = tl::enums::InputPhoneCall::Call(tl::types::InputPhoneCall { id: r.id, access_hash: r.access_hash });
                tokio::spawn(async move {
                    if let Ok(client) = me.client() {
                        let _ = client.invoke(&tl::functions::phone::ReceivedCall { peer }).await;
                    }
                });
            }
            P::Accepted(a) => {
                // Our call was answered: the key from their g_b, then confirmCall with our g_a.
                let id = app_id(a.id);
                let done = {
                    let mut c = calls();
                    let Some(c) = c.get_mut(&id) else { return };
                    if !c.outgoing || c.state != "ringing" {
                        return;
                    }
                    let (Some(dh), Some(s)) = (c.dh.as_ref(), c.secret.as_ref()) else { return };
                    match caller_key(dh, s, &a.g_b) {
                        Ok((key, fp)) => {
                            c.key_fingerprint = fp;
                            c.emojis = emojis(&key, &c.g_a).join(" ");
                            c.key = key;
                            c.state = "connecting";
                            Ok((input_call(c), c.g_a.clone(), fp))
                        }
                        Err(e) => Err(e),
                    }
                };
                let me = self.clone();
                tokio::spawn(async move {
                    match done {
                        Ok((peer, g_a, fp)) => {
                            me.call_changed(&id, "");
                            let r = match me.client() {
                                Ok(client) => client.invoke(&tl::functions::phone::ConfirmCall { peer, g_a, key_fingerprint: fp, protocol: protocol() }).await.map_err(call_err),
                                Err(e) => Err(e),
                            };
                            match r {
                                Ok(tl::enums::phone::PhoneCall::Call(r)) => me.on_phone_call(&r.phone_call),
                                Err(e) => {
                                    log::warn!("telegram call: confirm failed: {e}");
                                    me.set_call_state(&id, "ended", "failed");
                                }
                            }
                        }
                        Err(e) => {
                            log::warn!("telegram call: {e}");
                            let _ = me.discard(&id, tl::enums::PhoneCallDiscardReason::Disconnect).await;
                            me.set_call_state(&id, "ended", "failed");
                        }
                    }
                });
            }
            P::Call(k) => {
                let id = app_id(k.id);
                let ok = {
                    let mut c = calls();
                    let Some(c) = c.get_mut(&id) else { return };
                    if c.state == "connected" || c.state == "ended" {
                        return;
                    }
                    if c.outgoing {
                        // The key was made when the call was accepted.
                        if c.emojis.is_empty() {
                            return;
                        }
                        if k.key_fingerprint == c.key_fingerprint { Ok(()) } else { Err("the keys don't match") }
                    } else {
                        let (Some(dh), Some(s)) = (c.dh.as_ref(), c.secret.as_ref()) else { return };
                        match callee_key(dh, s, &k.g_a_or_b, &c.g_a_hash, k.key_fingerprint) {
                            Ok(key) => {
                                c.g_a = k.g_a_or_b.clone();
                                c.key_fingerprint = k.key_fingerprint;
                                c.emojis = emojis(&key, &k.g_a_or_b).join(" ");
                                c.key = key;
                                Ok(())
                            }
                            Err(e) => Err(e),
                        }
                    }
                };
                log::info!("telegram call: key agreed={} relays={} p2p={}", ok.is_ok(), k.connections.len(), k.p2p_allowed);
                match ok {
                    Ok(()) => {
                        self.set_call_state(&id, "connecting", "");
                        self.start_media(&id, k);
                    }
                    Err(e) => {
                        log::warn!("telegram call: {e}");
                        let me = self.clone();
                        tokio::spawn(async move {
                            let _ = me.discard(&id, tl::enums::PhoneCallDiscardReason::Disconnect).await;
                            me.set_call_state(&id, "ended", "failed");
                        });
                    }
                }
            }
            P::Discarded(d) => self.set_call_state(&app_id(d.id), "ended", reason_of(&d.reason)),
            P::Waiting(_) | P::Empty(_) => {}
        }
    }

    pub async fn answer_call(&self, id: &str) -> R<()> {
        let peer = {
            let c = calls();
            let c = c.get(id).ok_or_else(|| err("this call has ended"))?;
            if c.outgoing || c.state != "ringing" {
                return Ok(());
            }
            input_call(c)
        };
        self.set_call_state(id, "connecting", "");
        let (dh, random) = match self.dh_config().await {
            Ok(v) => v,
            Err(e) => {
                self.set_call_state(id, "ended", "failed");
                return Err(e);
            }
        };
        let b = secret(&random);
        let g_b = public(&dh, &b);
        if let Some(c) = calls().get_mut(id) {
            c.dh = Some(dh);
            c.secret = Some(b);
        }
        let client = self.client()?;
        match client.invoke(&tl::functions::phone::AcceptCall { peer, g_b, protocol: protocol() }).await.map_err(call_err) {
            // Usually phoneCallWaiting; the phoneCall with the caller's g_a comes as an update.
            Ok(tl::enums::phone::PhoneCall::Call(r)) => {
                self.on_phone_call(&r.phone_call);
                Ok(())
            }
            Err(e) => {
                self.set_call_state(id, "ended", "failed");
                Err(e)
            }
        }
    }

    async fn discard(&self, id: &str, reason: tl::enums::PhoneCallDiscardReason) -> R<()> {
        let (peer, video, duration) = {
            let c = calls();
            let c = c.get(id).ok_or_else(|| err("this call has ended"))?;
            (input_call(c), c.video, c.connected_at.map_or(0, |t| t.elapsed().as_secs() as i32))
        };
        let client = self.client()?;
        client.invoke(&tl::functions::phone::DiscardCall { video, peer, duration, reason, connection_id: 0 }).await.map_err(call_err)?;
        Ok(())
    }

    /// Declines a ringing call, or hangs up.
    pub async fn decline_call(&self, id: &str) -> R<()> {
        let reason = match calls().get(id) {
            None => return Ok(()),
            Some(c) if c.outgoing && c.state == "ringing" => tl::enums::PhoneCallDiscardReason::Missed,
            Some(c) if !c.outgoing && c.state == "ringing" => tl::enums::PhoneCallDiscardReason::Busy,
            Some(_) => tl::enums::PhoneCallDiscardReason::Hangup,
        };
        let r = self.discard(id, reason).await;
        self.set_call_state(id, "ended", "hangup");
        r
    }

    pub fn set_call_muted(&self, id: &str, muted: bool) {
        if let Some(c) = calls().get_mut(id) {
            c.muted = muted;
            if let Some(v) = &c.voip {
                v.set_muted(muted);
            }
        }
    }

    /// updatePhoneCallSignalingData: to the call's sound, or kept until it starts.
    pub(super) fn on_call_signaling(&self, call_id: i64, data: Vec<u8>) {
        let mut c = calls();
        let Some(c) = c.get_mut(&app_id(call_id)) else { return };
        match &c.voip {
            Some(v) => v.signaling(data),
            None if c.pending_sig.len() < 256 => c.pending_sig.push(data),
            None => {}
        }
    }

    /// The final phoneCall: the sound starts with its version, relays and P2P permission.
    fn start_media(&self, id: &str, k: &tl::types::PhoneCall) {
        let (key, outgoing, peer) = {
            let mut c = calls();
            let Some(c) = c.get_mut(id) else { return };
            if c.voip.is_some() || c.media_started || c.key.len() != 256 {
                return;
            }
            c.media_started = true;
            (c.key.clone(), c.outgoing, input_call(c))
        };
        let reliable = match agreed_version(k) {
            Ok(r) => r,
            Err(e) => {
                log::warn!("telegram call: {e}");
                let (me, id) = (self.clone(), id.to_string());
                tokio::spawn(async move {
                    let _ = me.discard(&id, tl::enums::PhoneCallDiscardReason::Disconnect).await;
                    me.set_call_state(&id, "ended", "failed");
                });
                return;
            }
        };
        let servers = servers_of(&k.connections);
        let p2p = k.p2p_allowed;
        let (me, id) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            let (v, mut events) = match voip::start(key, outgoing, reliable, p2p, servers).await {
                Ok(x) => x,
                Err(e) => {
                    log::warn!("telegram call: {e}");
                    let _ = me.discard(&id, tl::enums::PhoneCallDiscardReason::Disconnect).await;
                    me.set_call_state(&id, "ended", "failed");
                    return;
                }
            };
            let v = std::sync::Arc::new(v);
            {
                let mut c = calls();
                let Some(c) = c.get_mut(&id) else {
                    v.stop();
                    return;
                };
                if c.muted {
                    v.set_muted(true);
                }
                for d in std::mem::take(&mut c.pending_sig) {
                    v.signaling(d);
                }
                c.voip = Some(v.clone());
            }
            // The sound's events, in order: its signalling goes out one blob at a time.
            while let Some(e) = events.recv().await {
                if calls().get(&id).is_none_or(|c| c.state == "ended") {
                    break;
                }
                match e {
                    voip::VoipEvent::Signal(data) => {
                        let Ok(client) = me.client() else { break };
                        let req = tl::functions::phone::SendSignalingData { peer: peer.clone(), data };
                        if let Err(e) = tokio::time::timeout(Duration::from_secs(15), client.invoke(&req)).await.map_err(|_| "timed out".to_string()).and_then(|r| r.map_err(|e| e.to_string())) {
                            log::warn!("telegram call: phone.sendSignalingData: {e}");
                        }
                    }
                    voip::VoipEvent::Connected => me.set_call_state(&id, "connected", ""),
                    voip::VoipEvent::RemoteMuted(m) => log::info!("telegram call: the other side is {}", if m { "muted" } else { "unmuted" }),
                    voip::VoipEvent::Failed(why) => {
                        log::warn!("telegram call: {why}");
                        let _ = me.discard(&id, tl::enums::PhoneCallDiscardReason::Disconnect).await;
                        me.set_call_state(&id, "ended", "failed");
                        break;
                    }
                }
            }
            v.stop();
        });
    }
}

/// Telegram's call errors as sentences.
fn call_err(e: impl std::fmt::Display) -> crate::engine::EngineError {
    let s = e.to_string();
    if s.contains("USER_PRIVACY_RESTRICTED") {
        err("This person doesn't accept calls from you.")
    } else if s.contains("CALL_PROTOCOL_FLAGS_INVALID") || s.contains("CALL_PROTOCOL_LAYER_INVALID") {
        err("Telegram refused the call's protocol.")
    } else if s.contains("USER_IS_BLOCKED") {
        err("This person can't be called.")
    } else if s.contains("CALL_ALREADY_DECLINED") || s.contains("CALL_ALREADY_ACCEPTED") || s.contains("CALL_PEER_INVALID") {
        err("This call has ended.")
    } else {
        err(s)
    }
}

// The 333 emoji of Telegram's key visualization, in the order the official apps use (from
// TDLib, Boost Software License 1.0; see THIRD_PARTY_NOTICES.txt).
const EMOJIS: [&str; 333] = [
    "\u{1f609}", "\u{1f60d}", "\u{1f61b}", "\u{1f62d}", "\u{1f631}", "\u{1f621}", "\u{1f60e}", "\u{1f634}",
    "\u{1f635}", "\u{1f608}", "\u{1f62c}", "\u{1f607}", "\u{1f60f}", "\u{1f46e}", "\u{1f477}", "\u{1f482}",
    "\u{1f476}", "\u{1f468}", "\u{1f469}", "\u{1f474}", "\u{1f475}", "\u{1f63b}", "\u{1f63d}", "\u{1f640}",
    "\u{1f47a}", "\u{1f648}", "\u{1f649}", "\u{1f64a}", "\u{1f480}", "\u{1f47d}", "\u{1f4a9}", "\u{1f525}",
    "\u{1f4a5}", "\u{1f4a4}", "\u{1f442}", "\u{1f440}", "\u{1f443}", "\u{1f445}", "\u{1f444}", "\u{1f44d}",
    "\u{1f44e}", "\u{1f44c}", "\u{1f44a}", "\u{270c}", "\u{270b}", "\u{1f450}", "\u{1f446}", "\u{1f447}",
    "\u{1f449}", "\u{1f448}", "\u{1f64f}", "\u{1f44f}", "\u{1f4aa}", "\u{1f6b6}", "\u{1f3c3}", "\u{1f483}",
    "\u{1f46b}", "\u{1f46a}", "\u{1f46c}", "\u{1f46d}", "\u{1f485}", "\u{1f3a9}", "\u{1f451}", "\u{1f452}",
    "\u{1f45f}", "\u{1f45e}", "\u{1f460}", "\u{1f455}", "\u{1f457}", "\u{1f456}", "\u{1f459}", "\u{1f45c}",
    "\u{1f453}", "\u{1f380}", "\u{1f484}", "\u{1f49b}", "\u{1f499}", "\u{1f49c}", "\u{1f49a}", "\u{1f48d}",
    "\u{1f48e}", "\u{1f436}", "\u{1f43a}", "\u{1f431}", "\u{1f42d}", "\u{1f439}", "\u{1f430}", "\u{1f438}",
    "\u{1f42f}", "\u{1f428}", "\u{1f43b}", "\u{1f437}", "\u{1f42e}", "\u{1f417}", "\u{1f434}", "\u{1f411}",
    "\u{1f418}", "\u{1f43c}", "\u{1f427}", "\u{1f425}", "\u{1f414}", "\u{1f40d}", "\u{1f422}", "\u{1f41b}",
    "\u{1f41d}", "\u{1f41c}", "\u{1f41e}", "\u{1f40c}", "\u{1f419}", "\u{1f41a}", "\u{1f41f}", "\u{1f42c}",
    "\u{1f40b}", "\u{1f410}", "\u{1f40a}", "\u{1f42b}", "\u{1f340}", "\u{1f339}", "\u{1f33b}", "\u{1f341}",
    "\u{1f33e}", "\u{1f344}", "\u{1f335}", "\u{1f334}", "\u{1f333}", "\u{1f31e}", "\u{1f31a}", "\u{1f319}",
    "\u{1f30e}", "\u{1f30b}", "\u{26a1}", "\u{2614}", "\u{2744}", "\u{26c4}", "\u{1f300}", "\u{1f308}",
    "\u{1f30a}", "\u{1f393}", "\u{1f386}", "\u{1f383}", "\u{1f47b}", "\u{1f385}", "\u{1f384}", "\u{1f381}",
    "\u{1f388}", "\u{1f52e}", "\u{1f3a5}", "\u{1f4f7}", "\u{1f4bf}", "\u{1f4bb}", "\u{260e}", "\u{1f4e1}",
    "\u{1f4fa}", "\u{1f4fb}", "\u{1f509}", "\u{1f514}", "\u{23f3}", "\u{23f0}", "\u{231a}", "\u{1f512}",
    "\u{1f511}", "\u{1f50e}", "\u{1f4a1}", "\u{1f526}", "\u{1f50c}", "\u{1f50b}", "\u{1f6bf}", "\u{1f6bd}",
    "\u{1f527}", "\u{1f528}", "\u{1f6aa}", "\u{1f6ac}", "\u{1f4a3}", "\u{1f52b}", "\u{1f52a}", "\u{1f48a}",
    "\u{1f489}", "\u{1f4b0}", "\u{1f4b5}", "\u{1f4b3}", "\u{2709}", "\u{1f4eb}", "\u{1f4e6}", "\u{1f4c5}",
    "\u{1f4c1}", "\u{2702}", "\u{1f4cc}", "\u{1f4ce}", "\u{2712}", "\u{270f}", "\u{1f4d0}", "\u{1f4da}",
    "\u{1f52c}", "\u{1f52d}", "\u{1f3a8}", "\u{1f3ac}", "\u{1f3a4}", "\u{1f3a7}", "\u{1f3b5}", "\u{1f3b9}",
    "\u{1f3bb}", "\u{1f3ba}", "\u{1f3b8}", "\u{1f47e}", "\u{1f3ae}", "\u{1f0cf}", "\u{1f3b2}", "\u{1f3af}",
    "\u{1f3c8}", "\u{1f3c0}", "\u{26bd}", "\u{26be}", "\u{1f3be}", "\u{1f3b1}", "\u{1f3c9}", "\u{1f3b3}",
    "\u{1f3c1}", "\u{1f3c7}", "\u{1f3c6}", "\u{1f3ca}", "\u{1f3c4}", "\u{2615}", "\u{1f37c}", "\u{1f37a}",
    "\u{1f377}", "\u{1f374}", "\u{1f355}", "\u{1f354}", "\u{1f35f}", "\u{1f357}", "\u{1f371}", "\u{1f35a}",
    "\u{1f35c}", "\u{1f361}", "\u{1f373}", "\u{1f35e}", "\u{1f369}", "\u{1f366}", "\u{1f382}", "\u{1f370}",
    "\u{1f36a}", "\u{1f36b}", "\u{1f36d}", "\u{1f36f}", "\u{1f34e}", "\u{1f34f}", "\u{1f34a}", "\u{1f34b}",
    "\u{1f352}", "\u{1f347}", "\u{1f349}", "\u{1f353}", "\u{1f351}", "\u{1f34c}", "\u{1f350}", "\u{1f34d}",
    "\u{1f346}", "\u{1f345}", "\u{1f33d}", "\u{1f3e1}", "\u{1f3e5}", "\u{1f3e6}", "\u{26ea}", "\u{1f3f0}",
    "\u{26fa}", "\u{1f3ed}", "\u{1f5fb}", "\u{1f5fd}", "\u{1f3a0}", "\u{1f3a1}", "\u{26f2}", "\u{1f3a2}",
    "\u{1f6a2}", "\u{1f6a4}", "\u{2693}", "\u{1f680}", "\u{2708}", "\u{1f681}", "\u{1f682}", "\u{1f68b}",
    "\u{1f68e}", "\u{1f68c}", "\u{1f699}", "\u{1f697}", "\u{1f695}", "\u{1f69b}", "\u{1f6a8}", "\u{1f694}",
    "\u{1f692}", "\u{1f691}", "\u{1f6b2}", "\u{1f6a0}", "\u{1f69c}", "\u{1f6a6}", "\u{26a0}", "\u{1f6a7}",
    "\u{26fd}", "\u{1f3b0}", "\u{1f5ff}", "\u{1f3aa}", "\u{1f3ad}", "\u{1f1ef}\u{1f1f5}", "\u{1f1f0}\u{1f1f7}", "\u{1f1e9}\u{1f1ea}",
    "\u{1f1e8}\u{1f1f3}", "\u{1f1fa}\u{1f1f8}", "\u{1f1eb}\u{1f1f7}", "\u{1f1ea}\u{1f1f8}", "\u{1f1ee}\u{1f1f9}", "\u{1f1f7}\u{1f1fa}", "\u{1f1ec}\u{1f1e7}", "\u{31}\u{20e3}",
    "\u{32}\u{20e3}", "\u{33}\u{20e3}", "\u{34}\u{20e3}", "\u{35}\u{20e3}", "\u{36}\u{20e3}", "\u{37}\u{20e3}", "\u{38}\u{20e3}", "\u{39}\u{20e3}",
    "\u{30}\u{20e3}", "\u{1f51f}", "\u{2757}", "\u{2753}", "\u{2665}", "\u{2666}", "\u{1f4af}", "\u{1f517}",
    "\u{1f531}", "\u{1f534}", "\u{1f535}", "\u{1f536}", "\u{1f537}",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 3526's 2048-bit MODP group (a safe prime, p = 7 mod 8, g = 2): stands in for
    /// Telegram's group, which has the same shape.
    const MODP_2048: &str = "FFFFFFFFFFFFFFFFC90FDAA22168C234C4C6628B80DC1CD129024E088A67CC74020BBEA63B139B22514A08798E3404DDEF9519B3CD3A431B302B0A6DF25F14374FE1356D6D51C245E485B576625E7EC6F44C42E9A637ED6B0BFF5CB6F406B7EDEE386BFB5A899FA5AE9F24117C4B1FE649286651ECE45B3DC2007CB8A163BF0598DA48361C55D39A69163FA8FD24CF5F83655D23DCA3AD961C62F356208552BB9ED529077096966D670C354E4ABC9804F1746C08CA18217C32905E462E36CE3BE39E772C180E86039B2783A2EC07A28FB5C55DF06F4C52C9DE2BCBF6955817183995497CEA956AE515D2261898FA051015728E5A8AACAA68FFFFFFFFFFFFFFFF";

    fn group() -> Dh {
        let p = (0..MODP_2048.len()).step_by(2).map(|i| u8::from_str_radix(&MODP_2048[i..i + 2], 16).unwrap()).collect();
        Dh { g: 2, p }
    }

    #[test]
    fn group_checks_as_safe() {
        let dh = group();
        assert_eq!(dh.p.len(), 256);
        assert!(check_dh(&dh));
        assert!(!check_dh(&Dh { g: 9, ..dh.clone() }));
        let mut not_prime = dh.p.clone();
        not_prime[255] ^= 2;
        assert!(!check_dh(&Dh { g: 2, p: not_prime }));
    }

    #[test]
    fn both_sides_agree_on_key_fingerprint_and_emoji() {
        let dh = group();
        let a = secret(&[7u8; 256]);
        let b = secret(&[]);
        let g_a = public(&dh, &a);
        let g_b = public(&dh, &b);
        assert_eq!((g_a.len(), g_b.len()), (256, 256));
        assert!(check_public(&g_a, &dh.p) && check_public(&g_b, &dh.p));
        let g_a_hash = Sha256::digest(&g_a).to_vec();
        // Caller: phoneCallAccepted brings g_b.
        let (key_a, fp) = caller_key(&dh, &a, &g_b).unwrap();
        // Callee: phoneCall brings g_a and the caller's fingerprint.
        let key_b = callee_key(&dh, &b, &g_a, &g_a_hash, fp).unwrap();
        assert_eq!(key_a, key_b);
        assert_eq!(key_a.len(), 256);
        assert_eq!(emojis(&key_a, &g_a), emojis(&key_b, &g_a));
        // Someone else's g_a (a man in the middle) doesn't match the announced hash.
        let other = public(&dh, &secret(&[]));
        assert!(callee_key(&dh, &b, &other, &g_a_hash, fp).is_err());
        // Nor does a wrong fingerprint.
        assert!(callee_key(&dh, &b, &g_a, &g_a_hash, fp ^ 1).is_err());
    }

    #[test]
    fn small_or_edge_public_values_are_refused() {
        let dh = group();
        let p = BigUint::from_bytes_be(&dh.p);
        let one = BigUint::from(1u8);
        for v in [one.clone(), BigUint::from(2u8), &p - 1u8, p.clone(), &one << 1900u32, &p - (&one << 1950u32)] {
            assert!(!check_public(&pad256(v.to_bytes_be()), &dh.p));
        }
        let dh_small = Dh { g: 2, p: vec![23] };
        assert!(caller_key(&dh_small, &[3], &[5]).is_err());
    }

    #[test]
    fn fingerprint_and_emoji_match_an_independent_computation() {
        // Values from Python's hashlib: SHA1 bytes 12..20 little-endian; SHA256 words big-endian.
        let key: Vec<u8> = (0..=255u8).collect();
        let g_a: Vec<u8> = (0..=255u8).rev().collect();
        assert_eq!(fingerprint(&key), -3972359982579920590);
        assert_eq!(EMOJIS.len(), 333);
        assert_eq!(emojis(&key, &g_a), vec![EMOJIS[122], EMOJIS[225], EMOJIS[65], EMOJIS[23]]);
    }
}
