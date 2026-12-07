//! Sending to a Signal group, as Signal's apps do: the message is encrypted once with our
//! sender key for the group (senderkey.rs), whose distribution message each member device got
//! first over its 1:1 session; then sealed once for all of them (sealed sender v2, the
//! multi-recipient form below) and sent in one PUT /v1/messages/multi_recipient, without our
//! account: the server only checks the group send token that the members' endorsements make
//! (zkcred.rs), so it learns neither who sends nor that it is a group. When that can't be
//! done (no endorsements yet, the server refuses the token, a member without sender-key
//! support), each member gets the message over their 1:1 session instead (send.rs), which
//! every Signal app reads the same way.
//!
//! Multi-recipient sealed sender v2 (what the server fans out to each device):
//!   0x23 ‖ varint(recipient count) ‖ per recipient { service ID (17 bytes: 0 ACI | 1 PNI,
//!   then the UUID) ‖ per device { device ID (1 byte) ‖ registration ID (2 bytes, high bit:
//!   another device follows) } ‖ C (32) ‖ AT (16) } (a recipient without devices: the service
//!   ID then 0) ‖ E (32-byte X25519 public key) ‖ AES-256-GCM-SIV ciphertext.
//! M is 32 random bytes; E's private key and the cipher key K come from M by HKDF; per
//! recipient, C = M xor HKDF(DH(E, their identity) ‖ E ‖ their identity) and AT authenticates
//! C with DH(our identity, theirs). Each device receives 0x22 ‖ C ‖ AT ‖ E ‖ ciphertext.

use serde_json::{Value, json};
use wacore::libsignal::protocol::KeyPair;

use super::content;
use super::crypto::{self, Res};
use super::groups::{State, now_s};
use super::recv::addr;
use super::session::Record;
use super::store::{Ident, b64, unb64};
use super::zkcred::Endorsements;
use super::zkgroup::{GroupParams, ServiceId, uuid_bytes};
use super::{Signal, sealed, senderkey};
use crate::tt::pb;

const LABEL_R: &[u8] = b"Sealed Sender v2: r (2023-08)";
const LABEL_K: &[u8] = b"Sealed Sender v2: K";
const LABEL_DH: &[u8] = b"Sealed Sender v2: DH";
const LABEL_DH_S: &[u8] = b"Sealed Sender v2: DH-sender";
const MRM_VERSION: u8 = 0x23;
/// ContentHint: resendable (a member that can't read it asks for it again), implicit (typing).
pub const HINT_RESENDABLE: u64 = 1;
pub const HINT_IMPLICIT: u64 = 2;
const TRIES: usize = 3;

/// One recipient of a multi-recipient message: their identity key (33 bytes) and devices
/// (ID, registration ID); no devices: excluded (the server checks the token still covers them).
pub struct Recipient {
    pub id: ServiceId,
    pub identity: Vec<u8>,
    pub devices: Vec<(u32, u32)>,
}

fn service_id_fixed(id: &ServiceId) -> [u8; 17] {
    let mut out = [0u8; 17];
    out[0] = u8::from(id.pni);
    out[1..].copy_from_slice(&id.uuid);
    out
}

/// The inner message of sealed sender (UnidentifiedSenderMessage.Message).
pub fn usmc(kind: u64, certificate: &[u8], content: &[u8], hint: u64, group_id: &[u8]) -> Vec<u8> {
    let mut m = Vec::new();
    pb::num(&mut m, 1, kind);
    pb::bytes(&mut m, 2, certificate);
    pb::bytes(&mut m, 3, content);
    if hint != 0 {
        pb::num(&mut m, 4, hint);
    }
    if !group_id.is_empty() {
        pb::bytes(&mut m, 5, group_id);
    }
    m
}

/// Seals `inner` (see usmc) once for all `recipients`, from us (`ours`: our identity).
pub fn seal_multi(ours: &KeyPair, recipients: &[Recipient], inner: &[u8]) -> Res<Vec<u8>> {
    use aes_gcm_siv::aead::{Aead, KeyInit};
    let m: [u8; 32] = crypto::random();
    let r = crypto::hkdf(None, &m, LABEL_R, 32);
    let e_private = crypto::private_key(&r)?;
    let e_public = e_private.public_key().map_err(|e| format!("{e:?}"))?;
    let k = crypto::hkdf(None, &m, LABEL_K, 32);
    let cipher = aes_gcm_siv::Aes256GcmSiv::new_from_slice(&k).map_err(|_| "bad key")?;
    let ciphertext = cipher.encrypt(&Default::default(), inner).map_err(|_| "sealed sender v2: encryption failed".to_string())?;
    let our_pub = ours.public_key.serialize();
    let e_pub = e_public.serialize();

    let mut out = vec![MRM_VERSION];
    pb::varint(recipients.len() as u64, &mut out);
    for rcp in recipients {
        out.extend_from_slice(&service_id_fixed(&rcp.id));
        if rcp.devices.is_empty() {
            out.push(0);
            continue;
        }
        for (i, (device, registration)) in rcp.devices.iter().enumerate() {
            if *device == 0 || *device > 127 || *registration > 0x3fff {
                return Err(format!("sealed sender v2: bad device {device} / registration ID"));
            }
            out.push(*device as u8);
            let mut reg = *registration as u16;
            if i + 1 < rcp.devices.len() {
                reg |= 0x8000;
            }
            out.extend_from_slice(&reg.to_be_bytes());
        }
        let theirs = crypto::public_key(&rcp.identity)?;
        let dh = crypto::agree(&e_private, &theirs)?;
        let mask = crypto::hkdf(None, &[&dh[..], &e_pub, &theirs.serialize()].concat(), LABEL_DH, 32);
        let c: Vec<u8> = mask.iter().zip(m).map(|(a, b)| a ^ b).collect();
        let dh_s = crypto::agree(&ours.private_key, &theirs)?;
        let at = crypto::hkdf(None, &[&dh_s[..], &e_pub, &c, &our_pub, &theirs.serialize()].concat(), LABEL_DH_S, 16);
        out.extend_from_slice(&c);
        out.extend_from_slice(&at);
    }
    out.extend_from_slice(e_public.public_key_bytes());
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// The server's errors for a multi-recipient message: per recipient, devices to add, to drop,
/// or whose session is out of date.
#[derive(Debug, Default, PartialEq)]
pub struct DeviceFix {
    pub uuid: String,
    pub missing: Vec<u32>,
    pub extra: Vec<u32>,
    pub stale: Vec<u32>,
}

pub fn parse_device_fixes(v: &Value) -> Vec<DeviceFix> {
    let ids = |d: &Value, k: &str| -> Vec<u32> { d[k].as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|n| n as u32)).collect()).unwrap_or_default() };
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|e| {
                    let d = &e["devices"];
                    DeviceFix { uuid: e["uuid"].as_str().unwrap_or_default().trim_start_matches("ACI:").to_ascii_lowercase(), missing: ids(d, "missingDevices"), extra: ids(d, "extraDevices"), stale: ids(d, "staleDevices") }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A DataMessage that only carries a group change (the signed GroupChange from the server).
pub fn group_update(master: &[u8], revision: u32, change: &[u8], ts: u64) -> Vec<u8> {
    let mut g = Vec::new();
    pb::bytes(&mut g, 1, master);
    pb::num(&mut g, 2, u64::from(revision));
    if !change.is_empty() {
        pb::bytes(&mut g, 3, change);
    }
    let mut d = Vec::new();
    pb::num(&mut d, 7, ts);
    pb::bytes(&mut d, 15, &g);
    d
}

impl Signal {
    /// Our sender certificate (GET /v1/certificate/delivery), kept until shortly before it
    /// expires.
    async fn sender_certificate(&self) -> Res<Vec<u8>> {
        let now = crate::inbox::now_ms() as u64;
        let kept: Value = self.store.get("sender_cert").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if kept["expires"].as_u64().unwrap_or(0) > now + 3600 * 1000 {
            return Ok(unb64(kept["cert"].as_str().unwrap_or_default()));
        }
        let r = self.conn()?.request("GET", "/v1/certificate/delivery?includeE164=false", None, &[]).await?.check("sender certificate")?.json();
        let cert = unb64(r["certificate"].as_str().unwrap_or_default());
        let expires = pb::Msg::parse(pb::Msg::parse(&cert).bytes(1)).num(3);
        if cert.is_empty() || expires <= now {
            return Err("Signal gave no sender certificate".into());
        }
        self.store.put("sender_cert", json!({ "cert": b64(&cert), "expires": expires }).to_string().as_bytes());
        Ok(cert)
    }

    /// Sends a Content to a group's members: with our sender key when possible, else to each
    /// of them over their 1:1 session (not for typing: `online` messages are only sent once).
    pub(super) async fn send_group_content(&self, portal: &str, content: &[u8], ts: u64, online: bool, hint: u64) -> Res<()> {
        let state = match self.group_state(portal) {
            Some(s) => s,
            None => self.fetch_group(portal).await?,
        };
        let me = self.me().ok_or("not linked")?;
        if self.store.group(portal)["left"].as_bool().unwrap_or(false) || state.member(&me).is_none() {
            return Err("You're no longer a member of this Signal group.".into());
        }
        if state.announcements_only && !state.is_admin(&me) {
            return Err("Only the group's admins can send messages in this Signal group.".into());
        }
        let others: Vec<String> = state.members.iter().filter(|m| !m.id.pni).map(|m| m.id.text()).filter(|a| *a != me).collect();
        if others.is_empty() {
            return Ok(());
        }
        match self.send_with_sender_key(portal, &state, content, ts, online, hint).await {
            Ok(()) => Ok(()),
            Err(e) if online => Err(e),
            Err(e) => {
                log::info!("signal group send with sender key: {e}; sending to each member");
                self.send_each(&others, content, ts).await
            }
        }
    }

    /// Sends a Content to each of these people over their 1:1 sessions.
    pub(super) async fn send_each(&self, people: &[String], content: &[u8], ts: u64) -> Res<()> {
        let mut sent = 0;
        let mut last_error = String::new();
        for p in people {
            match self.send_content(p, content, ts, false).await {
                Ok(()) => sent += 1,
                Err(e) => {
                    log::info!("signal group send to a member: {e}");
                    last_error = e;
                }
            }
        }
        if sent == 0 && !people.is_empty() { Err(last_error) } else { Ok(()) }
    }

    /// The group send token for everyone in the group but us, from the endorsements kept
    /// (fetched again when missing or about to expire, at most every ten minutes, and not for
    /// a typing indicator).
    async fn group_send_token(&self, portal: &str, params: &GroupParams, may_fetch: bool) -> Res<(Vec<u8>, State)> {
        for attempt in 0..2 {
            let g = self.store.group(portal);
            let state = self.group_state(portal).ok_or("group not fetched")?;
            let e = g["endorsements"].as_str().map(unb64).and_then(|b| Endorsements::from_bytes(&b).ok());
            if let Some(e) = e.filter(|e| e.expiration > now_s() + 3600 && e.points.len() == state.members.len()) {
                let me = self.me().unwrap_or_default();
                let idx: Vec<usize> = state.members.iter().enumerate().filter(|(_, m)| m.id.text() != me).map(|(i, _)| i).collect();
                return Ok((e.token(&idx, params), state));
            }
            let recent = crate::inbox::now_ms() - g["fetched"].as_i64().unwrap_or(0) < 10 * 60 * 1000;
            if attempt == 0 && may_fetch && !recent {
                self.fetch_group(portal).await?;
            } else {
                break;
            }
        }
        Err("no group send endorsements".into())
    }

    /// The devices of a person we have sessions with (started from their pre-keys if none).
    async fn devices_of(&self, aci: &str) -> Res<Vec<u32>> {
        let mut d = self.store.session_devices(aci);
        if d.is_empty() {
            d = self.start_sessions(&self.conn()?, aci, None).await?;
        }
        d.sort_unstable();
        d.dedup();
        Ok(d)
    }

    /// Gives our sender key for the group to the devices of `aci` that don't have it yet.
    async fn hand_out_sender_key(&self, portal: &str, aci: &str, skdm: &[u8], force: bool) -> Res<()> {
        let devices = self.devices_of(aci).await?;
        let mut g = self.store.group(portal);
        let had: Vec<u32> = g["sk_sent"][aci].as_array().map(|a| a.iter().filter_map(|x| x.as_u64().map(|n| n as u32)).collect()).unwrap_or_default();
        // One of their devices couldn't read a group message since (retry.rs): again.
        let reset = self.store.get_str(&format!("sk_reset.{aci}")).and_then(|t| t.parse::<i64>().ok()).unwrap_or(0);
        let fresh = g["sk_at"][aci].as_i64().unwrap_or(0) >= reset;
        if !force && fresh && !devices.is_empty() && devices.iter().all(|d| had.contains(d)) {
            return Ok(());
        }
        let mut c = Vec::new();
        pb::bytes(&mut c, 7, skdm);
        self.send_content(aci, &c, super::send::now(), false).await?;
        let now_devices = self.store.session_devices(aci);
        for k in ["sk_sent", "sk_at"] {
            if !g[k].is_object() {
                g[k] = json!({});
            }
        }
        g["sk_sent"][aci] = json!(now_devices);
        g["sk_at"][aci] = json!(crate::inbox::now_ms());
        self.store.set_group(portal, &g);
        Ok(())
    }

    /// Our distribution ID for a group (a new one after someone left: they can't read on).
    fn distribution_id(&self, portal: &str, state: &State) -> [u8; 16] {
        let mut g = self.store.group(portal);
        let members: Vec<String> = state.members.iter().map(|m| m.id.text()).collect();
        let someone_left = g["sk_sent"].as_object().is_some_and(|o| o.keys().any(|k| !members.contains(k)));
        if let Ok(d) = <[u8; 16]>::try_from(unb64(g["dist"].as_str().unwrap_or_default()))
            && !someone_left {
                return d;
            }
        let d: [u8; 16] = crypto::random();
        g["dist"] = json!(b64(&d));
        g["sk_sent"] = json!({});
        g["sk_at"] = json!({});
        self.store.set_group(portal, &g);
        d
    }

    async fn send_with_sender_key(&self, portal: &str, _state: &State, content: &[u8], ts: u64, online: bool, hint: u64) -> Res<()> {
        let _one_at_a_time = self.group_sends.lock().await;
        let a = self.store.account().ok_or("not linked")?;
        let params = self.group_params(portal)?;
        let (token, state) = self.group_send_token(portal, &params, !online).await?;
        let cert = self.sender_certificate().await?;
        let dist = self.distribution_id(portal, &state);
        let skdm = senderkey::own_distribution(&self.store, &a.aci, a.device_id, &dist)?;
        let others: Vec<ServiceId> = state.members.iter().map(|m| m.id).filter(|m| m.text() != a.aci).collect();
        let mut gone: Vec<ServiceId> = vec![];
        for o in &others {
            if let Err(e) = self.hand_out_sender_key(portal, &o.text(), &skdm, false).await {
                if e.contains("isn't on Signal") {
                    gone.push(*o);
                } else {
                    return Err(e);
                }
            }
        }
        let ciphertext = senderkey::encrypt(&self.store, &a.aci, a.device_id, &dist, &crypto::pad(content))?;
        let inner = usmc(sealed::TYPE_SENDER_KEY, &cert, &ciphertext, hint, &params.id);
        let identity = self.identity(Ident::Aci)?;
        let http = super::net::shared_http();
        for _ in 0..TRIES {
            let mut recipients = vec![];
            for o in &others {
                let aci = o.text();
                let mut devices = vec![];
                if !gone.contains(o) {
                    for d in self.store.session_devices(&aci) {
                        let at = addr(Ident::Aci, &aci, d);
                        let rec = Record::load(&self.store, &at);
                        if !rec.has_session() {
                            continue;
                        }
                        // Each copy is sealed to the identity recorded for them: a device whose
                        // session has another one is left out (the server then asks for it, and
                        // a session from their current keys is made).
                        if self.session_trusted(&aci, &rec) {
                            devices.push((d, rec.remote_registration_id()));
                        } else {
                            self.store.remove_session(&at);
                        }
                    }
                }
                devices.sort_unstable();
                let identity_key = self.store.identity(&aci).unwrap_or_default();
                if identity_key.is_empty() {
                    devices.clear();
                }
                recipients.push(Recipient { id: *o, identity: identity_key, devices });
            }
            let body = seal_multi(&identity, &recipients, &inner)?;
            let url = format!("https://{}/v1/messages/multi_recipient?ts={ts}&online={online}&urgent={}&story=false", super::net::HOST, !online);
            let resp = http
                .put(url)
                .header("Content-Type", "application/vnd.signal-messenger.mrm")
                .header("Group-Send-Token", b64(&token))
                .body(body)
                .send()
                .await
                .map_err(|e| format!("Signal: {e}"))?;
            let status = resp.status().as_u16();
            let v: Value = resp.json().await.unwrap_or(Value::Null);
            match status {
                200..=299 => {
                    if let Some(u) = v["uuids404"].as_array().filter(|a| !a.is_empty()) {
                        log::info!("signal group send: {} member(s) no longer on Signal", u.len());
                    }
                    return Ok(());
                }
                409 | 410 => {
                    let conn = self.conn()?;
                    for f in parse_device_fixes(&v) {
                        for d in f.extra.iter().chain(&f.stale) {
                            self.store.remove_session(&addr(Ident::Aci, &f.uuid, *d));
                        }
                        for d in f.missing.iter().chain(&f.stale) {
                            if let Err(e) = self.start_sessions(&conn, &f.uuid, Some(*d)).await {
                                log::info!("signal group send: a member's device: {e}");
                            }
                        }
                        if !f.missing.is_empty() || !f.stale.is_empty() {
                            self.hand_out_sender_key(portal, &f.uuid, &skdm, true).await?;
                        }
                    }
                }
                401 => {
                    // The endorsements no longer match the group (someone joined or left).
                    let mut g = self.store.group(portal);
                    g["endorsements"] = Value::Null;
                    self.store.set_group(portal, &g);
                    return Err("the group send token was refused".into());
                }
                413 | 429 => return Err("Signal: too many messages for now, try again in a moment.".into()),
                s => return Err(format!("multi-recipient send: HTTP {s}")),
            }
        }
        Err("the members' devices keep changing".into())
    }

    /// Tells these people (members, removed members, invited people) of a change we made to a
    /// group, and our other devices.
    pub(super) async fn announce_change(&self, params: &GroupParams, revision: u32, change: &[u8], to: &[String]) -> Res<()> {
        let me = self.me().ok_or("not linked")?;
        let ts = super::send::now();
        let data = group_update(&params.master, revision, change, ts);
        let people: Vec<String> = to.iter().filter(|p| **p != me && uuid_bytes(p).is_some()).cloned().collect();
        let r = self.send_each(&people, &content::content_data(&data), ts).await;
        let _ = self.send_content(&me, &content::content_sync_sent("", ts, Some(&data), None), ts, false).await;
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The copy the server hands to one recipient's devices (0x22 ‖ C ‖ AT ‖ shared part).
    fn received_for(mrm: &[u8], who: &ServiceId) -> Option<Vec<u8>> {
        let mut rest = &mrm[1..];
        let mut count = 0u64;
        let mut shift = 0;
        loop {
            let b = rest[0];
            rest = &rest[1..];
            count |= u64::from(b & 0x7f) << shift;
            shift += 7;
            if b & 0x80 == 0 {
                break;
            }
        }
        let mut mine = None;
        for _ in 0..count {
            let (sid, r) = rest.split_at(17);
            rest = r;
            if rest[0] == 0 {
                rest = &rest[1..];
                continue;
            }
            loop {
                let more = rest[1] & 0x80 != 0;
                rest = &rest[3..];
                if !more {
                    break;
                }
            }
            let (c_at, r) = rest.split_at(48);
            rest = r;
            if sid == service_id_fixed(who) {
                mine = Some(c_at.to_vec());
            }
        }
        mine.map(|c_at| [&[0x22u8][..], &c_at, rest].concat())
    }

    fn certificate(trust: &KeyPair, sender: &str, identity: &wacore::libsignal::protocol::PublicKey, expires: u64) -> Vec<u8> {
        let server = crypto::new_keypair();
        let mut sc = Vec::new();
        pb::num(&mut sc, 1, 77);
        pb::bytes(&mut sc, 2, &server.public_key.serialize());
        let mut server_cert = Vec::new();
        pb::bytes(&mut server_cert, 1, &sc);
        pb::bytes(&mut server_cert, 2, &crypto::sign(&trust.private_key, &sc).unwrap());
        let mut c = Vec::new();
        pb::bytes(&mut c, 6, sender.as_bytes());
        pb::num(&mut c, 2, 3);
        pb::varint((3 << 3) | 1, &mut c);
        c.extend_from_slice(&expires.to_le_bytes());
        pb::bytes(&mut c, 4, &identity.serialize());
        pb::bytes(&mut c, 5, &server_cert);
        let mut out = Vec::new();
        pb::bytes(&mut out, 1, &c);
        pb::bytes(&mut out, 2, &crypto::sign(&server.private_key, &c).unwrap());
        out
    }

    /// A group message made here (sender key, then sealed once for three members, one of them
    /// excluded) opens on each member's side with the receiving code (itself checked against
    /// libsignal's own messages, interop_tests.rs).
    #[test]
    fn multi_recipient_group_message_opens() {
        use super::super::store::Store;
        let trust = crypto::new_keypair();
        let alice = crypto::new_keypair();
        let alice_aci = "9d0652a3-dcc3-4d11-975f-74d61598733f";
        let cert = certificate(&trust, alice_aci, &alice.public_key, 2_000_000);
        let alice_store = Store::memory();
        let dist = [7u8; 16];
        let skdm = senderkey::own_distribution(&alice_store, alice_aci, 3, &dist).unwrap();
        let content = content::content_data(b"\x0a\x05hello");
        let ct = senderkey::encrypt(&alice_store, alice_aci, 3, &dist, &crypto::pad(&content)).unwrap();
        let group_id = [5u8; 32];
        let inner = usmc(sealed::TYPE_SENDER_KEY, &cert, &ct, HINT_RESENDABLE, &group_id);

        let bob = crypto::new_keypair();
        let carol = crypto::new_keypair();
        let (bob_id, carol_id, dan_id) = (ServiceId::aci([1; 16]), ServiceId::aci([2; 16]), ServiceId::aci([3; 16]));
        let recipients = [
            Recipient { id: bob_id, identity: bob.public_key.serialize().to_vec(), devices: vec![(1, 1234), (2, 16000)] },
            Recipient { id: dan_id, identity: vec![], devices: vec![] },
            Recipient { id: carol_id, identity: carol.public_key.serialize().to_vec(), devices: vec![(1, 77)] },
        ];
        let mrm = seal_multi(&alice, &recipients, &inner).unwrap();
        assert_eq!(mrm[0], 0x23);
        assert!(received_for(&mrm, &dan_id).is_none());
        for (who, keys) in [(bob_id, &bob), (carol_id, &carol)] {
            let received = received_for(&mrm, &who).unwrap();
            let u = sealed::open(keys, &received, &[trust.public_key], 1_000_000).unwrap();
            assert_eq!((u.sender.as_str(), u.device, u.kind, u.group_id.as_slice()), (alice_aci, 3, sealed::TYPE_SENDER_KEY, &group_id[..]));
            let store = Store::memory();
            senderkey::process_distribution(&store, &u.sender, u.device, &skdm).unwrap();
            let plain = senderkey::decrypt(&store, &u.sender, u.device, &u.content).unwrap();
            assert_eq!(crypto::unpad(&plain).unwrap(), content);
        }
        // Someone else's identity doesn't open Bob's copy.
        assert!(sealed::open(&carol, &received_for(&mrm, &bob_id).unwrap(), &[trust.public_key], 1_000_000).is_err());
        // A sender whose identity isn't the certificate's is refused.
        let mallory = crypto::new_keypair();
        let forged = seal_multi(&mallory, &recipients, &inner).unwrap();
        assert!(sealed::open(&bob, &received_for(&forged, &bob_id).unwrap(), &[trust.public_key], 1_000_000).is_err());
    }

    #[test]
    fn device_list_layout() {
        let k = crypto::new_keypair();
        let r = [Recipient { id: ServiceId { uuid: [9; 16], pni: true }, identity: k.public_key.serialize().to_vec(), devices: vec![(1, 0x123), (5, 0x3fff)] }];
        let mrm = seal_multi(&k, &r, b"x").unwrap();
        assert_eq!(&mrm[..2], &[0x23, 1]);
        assert_eq!(mrm[2], 1);
        assert_eq!(&mrm[3..19], &[9u8; 16]);
        assert_eq!(&mrm[19..25], &[1, 0x81, 0x23, 5, 0x3f, 0xff]);
        assert!(seal_multi(&k, &[Recipient { id: ServiceId::aci([1; 16]), identity: k.public_key.serialize().to_vec(), devices: vec![(1, 0x4000)] }], b"x").is_err());
    }

    #[test]
    fn server_device_fixes() {
        let v = serde_json::json!([{ "uuid": "ABC", "devices": { "missingDevices": [2], "extraDevices": [3] } }, { "uuid": "def", "devices": { "staleDevices": [1] } }]);
        let f = parse_device_fixes(&v);
        assert_eq!(f[0], DeviceFix { uuid: "abc".into(), missing: vec![2], extra: vec![3], stale: vec![] });
        assert_eq!(f[1].stale, vec![1]);
    }

    #[test]
    fn group_update_message() {
        let d = group_update(&[1; 32], 7, b"change", 99);
        let parsed = content::parse_data(&d);
        assert_eq!((parsed.group_master_key.as_slice(), parsed.group_revision, parsed.group_change.as_slice()), (&[1u8; 32][..], 7, &b"change"[..]));
    }
}
