// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at http://mozilla.org/MPL/2.0/.
//
// Sending on Messenger's encrypted chats, ported from whatsmeow (Copyright (c) 2024 Tulir Asokan,
// MPL-2.0): sendfb.go (SendFBMessage, sendDMV3, sendGroupV3, prepareMessageNodeV3,
// encryptMessageForDeviceV3), user.go (fbid:devices), prekeys.go (fetchPreKeys,
// nodeToPreKeyBundle), retry.go (the retry receipt, handleRetryReceipt), send.go
// (GenerateFacebookMessageID, participantListHashV2). Rewritten in Rust over wacore's Signal
// implementation.

use std::collections::{HashMap, VecDeque};

use anyhow::{anyhow, bail};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use wacore::libsignal::protocol::{
    CiphertextMessageType, IdentityKey, PreKeyBundle, PreKeyId, PublicKey, SenderKeyName, SessionStore, SignedPreKeyId,
    UsePQRatchet, create_sender_key_distribution_message, group_encrypt, message_encrypt, process_prekey_bundle,
};
use whatsapp_rust::wacore_binary::{Jid, Node, NodeRef, Server};

use super::e2ee::ChatId;
use super::e2ee::{E2ee, Result, attr, bytes, child, children, jid_attr, kids, msgr_jid, node, signal_addr};
use super::e2ee_proto::{
    self as proto, BackupDirective, Consumer, DeviceSentMessage, MessageTransport, Quoted, SenderKeyDistribution,
    StanzaAttrs, SubProtocol,
};
use super::e2ee_store::SignalStore;

/// How many sent messages are kept to answer retry receipts (whatsmeow keeps 256 in memory).
pub const RECENT_KEPT: usize = 128;
/// Retry requests answered per device and message before they are dropped (whatsmeow: 10).
const MAX_RETRIES: u32 = 10;

/// A message sent from here, kept a while so a device that could not decrypt it can get it
/// again (whatsmeow addRecentMessage / getMessageForRetry).
#[derive(Clone, Debug)]
pub struct Recent {
    pub chat: ChatId,
    pub id: String,
    /// The encoded MessageApplication (franking key included).
    pub app: Vec<u8>,
    pub franking_tag: Vec<u8>,
    pub attrs: StanzaAttrs,
    /// Retry requests answered, by requesting device.
    pub retries: HashMap<String, u32>,
}

pub type RecentMessages = std::sync::Mutex<VecDeque<Recent>>;

/// whatsmeow GenerateFacebookMessageID: milliseconds << 22 | 22 random bits.
pub fn facebook_message_id() -> String {
    let mut r = [0u8; 4];
    let _ = getrandom::getrandom(&mut r);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    ((ms << 22) | (u32::from_be_bytes(r) as i64 & ((1 << 22) - 1))).to_string()
}

/// "user.agent:device@server", the form participant hashes use.
fn ad_string(j: &Jid) -> String {
    format!("{}.{}:{}@{}", j.user, j.agent, j.device, j.server.as_str())
}

/// whatsmeow participantListHashV2.
pub fn participant_hash(devices: &[Jid]) -> String {
    use base64::Engine as _;
    let mut s: Vec<String> = devices.iter().map(ad_string).collect();
    s.sort();
    let h = Sha256::digest(s.concat().as_bytes());
    format!("2:{}", base64::engine::general_purpose::STANDARD_NO_PAD.encode(&h[..6]))
}

/// A first retry receipt for a message we could not decrypt (whatsmeow sendRetryReceipt,
/// count 1: no keys attached).
pub fn retry_receipt(n: &NodeRef<'_>, id: &str, registration_id: u32) -> Node {
    let mut a = vec![("id", id.to_string()), ("type", "retry".to_string())];
    if let Some(from) = attr(n, "from") {
        a.push(("to", from));
    }
    if let Some(p) = attr(n, "participant") {
        a.push(("participant", p));
    }
    if let Some(r) = attr(n, "recipient") {
        a.push(("recipient", r));
    }
    let retry = node(
        "retry",
        vec![("count", "1".into()), ("id", id.to_string()), ("t", attr(n, "t").unwrap_or_default()), ("v", "1".into())],
        None,
    );
    node("receipt", a, kids(vec![retry, node("registration", vec![], bytes(registration_id.to_be_bytes().to_vec()))]))
}

/// The devices of Messenger users (`fbid:devices`, whatsmeow getFBIDDevices).
pub async fn user_devices(e: &E2ee, fbids: &[String]) -> Result<Vec<Jid>> {
    let mut out = vec![];
    for chunk in fbids.chunks(15) {
        let users = chunk.iter().map(|f| node("user", vec![("jid", msgr_jid(f, 0).to_string())], None)).collect();
        let resp = e.iq("fbid:devices", "get", None, kids(vec![node("users", vec![], kids(users))])).await?;
        out.extend(parse_devices(resp.get())?);
    }
    Ok(out)
}

/// The device JIDs of an `fbid:devices` answer: `users` → `user jid` → `devices` → `device id`.
pub(super) fn parse_devices(resp: &NodeRef<'_>) -> Result<Vec<Jid>> {
    let users = child(resp, "users").ok_or_else(|| anyhow!("fbid:devices answer without users"))?;
    let mut out = vec![];
    for u in children(users) {
        let Some(jid) = jid_attr(u, "jid") else { continue };
        let Some(devs) = child(u, "devices") else { continue };
        for d in children(devs) {
            if let Some(id) = attr(d, "id").and_then(|i| i.parse::<u16>().ok()) {
                out.push(msgr_jid(jid.user.as_str(), id));
            }
        }
    }
    Ok(out)
}

fn key_of(n: &NodeRef<'_>) -> Option<(u32, [u8; 32], Option<Vec<u8>>)> {
    let id = child(n, "id")?.content_bytes()?;
    let mut idb = [0u8; 4];
    idb[4 - id.len().min(4)..].copy_from_slice(&id[id.len().saturating_sub(4)..]);
    let value: [u8; 32] = child(n, "value")?.content_bytes()?.try_into().ok()?;
    let sig = child(n, "signature").and_then(|s| s.content_bytes()).map(|s| s.to_vec());
    Some((u32::from_be_bytes(idb), value, sig))
}

/// A pre-key bundle from a node holding `registration` and `keys` (or the keys themselves):
/// a user of a pre-key answer, or a retry receipt (whatsmeow nodeToPreKeyBundle).
pub(super) fn parse_bundle(n: &NodeRef<'_>, device: u16) -> Option<PreKeyBundle> {
    if child(n, "error").is_some() {
        return None;
    }
    let reg: [u8; 4] = child(n, "registration")?.content_bytes()?.try_into().ok()?;
    let keys = child(n, "keys").unwrap_or(n);
    let identity: [u8; 32] = child(keys, "identity")?.content_bytes()?.try_into().ok()?;
    let pre = match child(keys, "key") {
        Some(k) => {
            let (id, value, _) = key_of(k)?;
            Some((PreKeyId::from(id), PublicKey::from_djb_public_key_bytes(&value).ok()?))
        }
        None => None,
    };
    let (sid, spub, ssig) = key_of(child(keys, "skey")?)?;
    PreKeyBundle::new(
        u32::from_be_bytes(reg),
        (device as u32).into(),
        pre,
        SignedPreKeyId::from(sid),
        PublicKey::from_djb_public_key_bytes(&spub).ok()?,
        ssig?,
        IdentityKey::new(PublicKey::from_djb_public_key_bytes(&identity).ok()?),
    )
    .ok()
}

/// Pre-key bundles for devices without a session (whatsmeow fetchPreKeys).
async fn fetch_bundles(e: &E2ee, devices: &[Jid]) -> Result<HashMap<String, PreKeyBundle>> {
    let mut out = HashMap::new();
    if devices.is_empty() {
        return Ok(out);
    }
    let users = devices.iter().map(|d| node("user", vec![("jid", d.to_string()), ("reason", "identity".into())], None)).collect();
    let resp = e.iq("encrypt", "get", None, kids(vec![node("key", vec![], kids(users))])).await?;
    let Some(list) = child(resp.get(), "list") else { bail!("pre-key answer without a list") };
    for u in children(list) {
        let Some(jid) = jid_attr(u, "jid") else { continue };
        if child(u, "error").is_some() {
            log::warn!("messenger e2ee: no pre-keys for a device");
            continue;
        }
        match parse_bundle(u, jid.device) {
            Some(b) => {
                out.insert(jid.to_string(), b);
            }
            None => log::warn!("messenger e2ee: unreadable pre-key bundle"),
        }
    }
    Ok(out)
}

/// Encrypts one MessageTransport for one device: `<to jid><enc v=3 type=msg|pkmsg/></to>`
/// (whatsmeow encryptMessageForDeviceV3).
async fn encrypt_for(
    st: &mut SignalStore,
    device: &Jid,
    bundle: Option<&PreKeyBundle>,
    plaintext: &[u8],
    enc_attrs: &[(&'static str, String)],
) -> Result<Node> {
    Ok(node("to", vec![("jid", device.to_string())], kids(vec![encrypt_enc(st, device, bundle, plaintext, enc_attrs).await?])))
}

/// The `<enc>` of one device's ciphertext.
async fn encrypt_enc(
    st: &mut SignalStore,
    device: &Jid,
    bundle: Option<&PreKeyBundle>,
    plaintext: &[u8],
    enc_attrs: &[(&'static str, String)],
) -> Result<Node> {
    let addr = signal_addr(device);
    let mut rng = rand::make_rng::<rand::rngs::StdRng>();
    if let Some(b) = bundle {
        let mut ids = st.clone();
        process_prekey_bundle(&addr, st, &mut ids, b, &mut rng, UsePQRatchet::No).await?;
    } else if !st.has_session(&addr).await? {
        bail!("no session");
    }
    let mut ids = st.clone();
    let ct = message_encrypt(plaintext, &addr, st, &mut ids).await?;
    let typ = if ct.message_type() == CiphertextMessageType::PreKey { "pkmsg" } else { "msg" };
    let mut a = vec![("v", proto::FB_MESSAGE_VERSION.to_string()), ("type", typ.to_string())];
    a.extend(enc_attrs.iter().cloned());
    Ok(node("enc", a, bytes(ct.serialize().to_vec())))
}

/// A group's subject and members (fbids), from `w:g2` `query request="interactive"`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupInfo {
    pub subject: String,
    pub members: Vec<String>,
}

pub(super) fn parse_group(resp: &NodeRef<'_>) -> Result<GroupInfo> {
    let g = child(resp, "group").ok_or_else(|| anyhow!("group info without a group"))?;
    let mut members: Vec<String> =
        children(g).iter().filter(|c| &*c.tag == "participant").filter_map(|p| jid_attr(p, "jid")).map(|j| j.user.to_string()).collect();
    members.sort();
    members.dedup();
    Ok(GroupInfo { subject: attr(g, "subject").unwrap_or_default(), members })
}

pub async fn group_info(e: &E2ee, group: &str) -> Result<GroupInfo> {
    let resp = e.iq("w:g2", "get", Some(group.to_string()), kids(vec![node("query", vec![("request", "interactive".into())], None)])).await?;
    parse_group(resp.get())
}

/// One message ready to be encrypted: its ID, chat, encoded MessageApplication, stanza
/// attributes and franking tag.
pub(super) struct Outgoing<'a> {
    pub id: &'a str,
    pub chat: &'a ChatId,
    pub app: &'a [u8],
    pub attrs: &'a StanzaAttrs,
    pub franking_tag: &'a [u8],
}

fn same_device(a: &Jid, b: &Jid) -> bool {
    a.user == b.user && a.device == b.device
}

/// The `<message>` stanza for `devices` (every device of the chat's members, ours included):
/// one-to-one, each device gets the message in its Signal session; in a group, each device
/// gets our sender key (SKDM) in its session and the message itself goes once, encrypted with
/// that sender key, as the `skmsg` (whatsmeow sendDMV3 / sendGroupV3 / prepareMessageNodeV3).
/// Returns the stanza, the participant hash (groups) and the number of devices reached.
pub(super) async fn build_message(
    st: &mut SignalStore,
    own_device: &Jid,
    m: &Outgoing<'_>,
    devices: &[Jid],
    bundles: &HashMap<String, PreKeyBundle>,
) -> Result<(Node, Option<String>, usize)> {
    let chat = m.chat;
    let application = SubProtocol { payload: m.app.to_vec(), version: proto::FB_MESSAGE_APPLICATION_VERSION };
    let mut devices = devices.to_vec();
    if !devices.iter().any(|d| same_device(d, own_device)) {
        devices.push(own_device.clone());
    }
    let targets: Vec<&Jid> = devices.iter().filter(|d| !same_device(d, own_device)).collect();

    // whatsmeow: decrypt-fail goes on every device's enc, mediatype only on one-to-one ones
    // (in groups it is on the skmsg).
    let mut device_attrs: Vec<(&'static str, String)> = vec![];
    if !chat.is_group
        && let Some(mt) = m.attrs.media_type
    {
        device_attrs.push(("mediatype", mt.to_string()));
    }
    if m.attrs.decrypt_fail_hide {
        device_attrs.push(("decrypt-fail", "hide".into()));
    }

    let mut group_enc = None;
    let skdm = if chat.is_group {
        let name = SenderKeyName::new(chat.jid.clone(), format!("{}:{}", own_device.user, own_device.device));
        let mut rng = rand::make_rng::<rand::rngs::StdRng>();
        let dist = create_sender_key_distribution_message(&name, st, &mut rng).await?;
        let transport = MessageTransport {
            application: Some(application.clone()),
            padding: Some(proto::random_padding()),
            backup_directive: Some(BackupDirective { message_id: m.id.to_string(), action: 1 }),
            ..Default::default()
        };
        let skm = group_encrypt(st, &name, &transport.encode(), &mut rng).await?;
        group_enc = Some(skm.serialized().to_vec());
        Some(SenderKeyDistribution { group_id: chat.jid.clone(), axolotl: dist.serialized().to_vec() })
    } else {
        None
    };

    let mut participants = vec![];
    for d in &targets {
        let transport = MessageTransport {
            application: if chat.is_group { None } else { Some(application.clone()) },
            padding: Some(proto::random_padding()),
            dsm: (d.user == own_device.user).then(|| DeviceSentMessage { destination_jid: chat.jid.clone(), phash: String::new() }),
            skdm: skdm.clone(),
            backup_directive: None,
        };
        match encrypt_for(st, d, bundles.get(&d.to_string()), &transport.encode(), &device_attrs).await {
            Ok(n) => participants.push(n),
            Err(err) => log::warn!("messenger e2ee: skipped a device: {err}"),
        }
    }
    let reached = participants.len();
    if reached == 0 && !chat.is_group {
        bail!("no device of the recipient could be reached");
    }

    let mut msg_attrs = vec![("id", m.id.to_string()), ("type", m.attrs.kind.to_string()), ("to", chat.jid.clone())];
    if let Some(edit) = m.attrs.edit {
        msg_attrs.push(("edit", edit.to_string()));
    }
    let phash = chat.is_group.then(|| participant_hash(&devices));
    if let Some(p) = &phash {
        msg_attrs.push(("phash", p.clone()));
    }
    let mut content_nodes = vec![node("participants", vec![], kids(participants))];
    if m.attrs.decrypt_fail_hide {
        content_nodes.push(node("meta", vec![("decrypt-fail", "hide".into())], None));
    }
    let mut trace = [0u8; 16];
    let _ = getrandom::getrandom(&mut trace);
    content_nodes.push(node("franking", vec![], kids(vec![node("franking_tag", vec![], bytes(m.franking_tag.to_vec()))])));
    content_nodes.push(node("trace", vec![], kids(vec![node("request_id", vec![], bytes(trace.to_vec()))])));
    // The group ciphertext goes last, as whatsmeow appends it.
    if let Some(sk) = group_enc {
        let mut a = vec![("v", proto::FB_MESSAGE_VERSION.to_string()), ("type", "skmsg".to_string())];
        if let Some(mt) = m.attrs.media_type {
            a.push(("mediatype", mt.to_string()));
        }
        content_nodes.push(node("enc", a, bytes(sk)));
    }
    Ok((node("message", msg_attrs, kids(content_nodes)), phash, reached))
}

/// The franking tag: HMAC-SHA256 of the MessageApplication under its franking key.
pub(super) fn franking_tag(franking_key: &[u8], app: &[u8]) -> Vec<u8> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(franking_key).expect("hmac key");
    mac.update(app);
    mac.finalize().into_bytes().to_vec()
}

/// whatsmeow SendFBMessage for consumer content: builds the MessageApplication, encrypts it per
/// device (one-to-one) or with our sender key (groups), sends and waits for the server's ack.
pub async fn send(e: &E2ee, chat: &ChatId, content: Consumer, reply_to: Option<Quoted>) -> Result<String> {
    if !e.is_connected() {
        bail!("not connected");
    }
    let own = e.device();
    let own_device = msgr_jid(&own.fbid, own.wa_device_id.unwrap_or(0));
    let attrs = content.stanza_attrs();
    let (app, franking_key) = proto::build_application(&content, reply_to);
    let tag = franking_tag(&franking_key, &app);
    let id = e.new_message_id();

    let _guard = e.send_lock().lock().await;
    let members: Vec<String> = if chat.is_group {
        let info = group_info(e, &chat.jid).await?;
        if !info.members.iter().any(|m| *m == own.fbid) {
            log::warn!("messenger e2ee: not listed as a member of the group; our other devices won't get the message");
        }
        info.members
    } else {
        vec![chat.id().to_string(), own.fbid.clone()]
    };
    let devices = user_devices(e, &members).await?;

    let st = e.signal().lock().await;
    let mut missing = vec![];
    for d in devices.iter().filter(|d| !same_device(d, &own_device)) {
        if !st.has_session(&signal_addr(d)).await? {
            missing.push(d.clone());
        }
    }
    drop(st);
    let bundles = fetch_bundles(e, &missing).await.unwrap_or_else(|err| {
        log::warn!("messenger e2ee: pre-key fetch failed: {err}");
        HashMap::new()
    });
    let mut st = e.signal().lock().await;
    let out = Outgoing { id: &id, chat, app: &app, attrs: &attrs, franking_tag: &tag };
    let (msg, phash, reached) = build_message(&mut st, &own_device, &out, &devices, &bundles).await?;
    drop(st);
    log::info!(
        "messenger e2ee: sending {} to {reached} device(s) ({} new session(s), {} bundle(s)){}",
        attrs.kind,
        missing.len(),
        bundles.len(),
        if chat.is_group { ", group" } else { "" }
    );
    e.remember(Recent { chat: chat.clone(), id: id.clone(), app, franking_tag: tag, attrs, retries: HashMap::new() });
    let ack = e.wait_ack(&id, &msg).await?;
    if let Some(code) = attr(ack.get(), "error").filter(|c| c != "0") {
        bail!("the server refused the message (error {code})");
    }
    // whatsmeow: the server's phash differing from ours means some devices were not in our
    // list (they get nothing this time; the next send asks the device lists again).
    if let (Some(ours), Some(theirs)) = (phash, attr(ack.get(), "phash"))
        && ours != theirs
    {
        log::warn!("messenger e2ee: the server's participant list differs from ours; some devices may not have the message");
    }
    Ok(id)
}

/// A retry receipt: a device could not decrypt one of our messages.
#[derive(Debug)]
pub(super) struct RetryRequest {
    pub id: String,
    pub count: u32,
    /// The device asking.
    pub device: Jid,
    pub from: String,
    pub participant: Option<String>,
    pub recipient: Option<String>,
    pub t: String,
    pub is_group: bool,
    /// Fresh keys of the device, when the receipt carries them (later retries).
    pub bundle: Option<PreKeyBundle>,
}

pub(super) fn parse_retry(n: &NodeRef<'_>) -> Option<RetryRequest> {
    let r = child(n, "retry")?;
    let from = jid_attr(n, "from")?;
    let is_group = from.server == Server::Group;
    let device = if is_group { jid_attr(n, "participant")? } else { from.clone() };
    let id = attr(r, "id").or_else(|| attr(n, "id"))?;
    let count = attr(r, "count").and_then(|c| c.parse().ok()).unwrap_or(1);
    let bundle = child(n, "keys").and_then(|_| parse_bundle(n, device.device));
    Some(RetryRequest {
        id,
        count,
        from: attr(n, "from").unwrap_or_default(),
        participant: attr(n, "participant"),
        recipient: attr(n, "recipient"),
        t: attr(r, "t").or_else(|| attr(n, "t")).unwrap_or_default(),
        is_group,
        device,
        bundle,
    })
}

/// The message sent again to one device, in its own Signal session: the whole application
/// payload, plus our sender key in a group (so the next group messages decrypt too) or the
/// destination for our own other devices (whatsmeow handleRetryReceipt, Messenger branch).
pub(super) async fn build_retry(st: &mut SignalStore, own_device: &Jid, req: &RetryRequest, recent: &Recent, bundle: Option<&PreKeyBundle>) -> Result<Node> {
    let application = SubProtocol { payload: recent.app.clone(), version: proto::FB_MESSAGE_APPLICATION_VERSION };
    let mut transport = MessageTransport { application: Some(application), padding: Some(proto::random_padding()), ..Default::default() };
    if recent.chat.is_group {
        let name = SenderKeyName::new(recent.chat.jid.clone(), format!("{}:{}", own_device.user, own_device.device));
        let mut rng = rand::make_rng::<rand::rngs::StdRng>();
        match create_sender_key_distribution_message(&name, st, &mut rng).await {
            Ok(dist) => {
                transport.skdm = Some(SenderKeyDistribution { group_id: recent.chat.jid.clone(), axolotl: dist.serialized().to_vec() })
            }
            Err(e) => log::warn!("messenger e2ee: no sender key for the retry: {e}"),
        }
    } else if req.device.user == own_device.user {
        transport.dsm = Some(DeviceSentMessage { destination_jid: recent.chat.jid.clone(), phash: String::new() });
    }
    let mut enc_attrs: Vec<(&'static str, String)> = vec![];
    if let Some(mt) = recent.attrs.media_type {
        enc_attrs.push(("mediatype", mt.to_string()));
    }
    enc_attrs.push(("count", req.count.to_string()));
    let enc = encrypt_enc(st, &req.device, bundle, &transport.encode(), &enc_attrs).await?;
    let mut a = vec![("to", req.from.clone()), ("type", recent.attrs.kind.to_string()), ("id", req.id.clone()), ("t", req.t.clone())];
    if !req.is_group {
        a.push(("device_fanout", "false".into()));
    }
    if let Some(p) = &req.participant {
        a.push(("participant", p.clone()));
    }
    if let Some(r) = &req.recipient {
        a.push(("recipient", r.clone()));
    }
    if let Some(edit) = recent.attrs.edit {
        a.push(("edit", edit.to_string()));
    }
    let franking = node("franking", vec![], kids(vec![node("franking_tag", vec![], bytes(recent.franking_tag.clone()))]));
    Ok(node("message", a, kids(vec![enc, franking])))
}

/// Whether the device asking for a message again may read it: one of ours, the other person
/// of a one-to-one chat, or a device asking through the group the message went to. Anyone else
/// naming one of our message IDs would get its text encrypted for them.
pub(super) fn may_retry(req: &RetryRequest, chat: &ChatId, own_user: &str) -> bool {
    if req.device.user == own_user {
        return true;
    }
    if chat.is_group {
        req.is_group && req.from.split('@').next() == Some(chat.id())
    } else {
        !req.is_group && req.device.user == chat.id()
    }
}

/// Answers a retry receipt for a message sent from here (whatsmeow handleRetryReceipt).
pub async fn answer_retry(e: &E2ee, n: &NodeRef<'_>) -> Result<()> {
    let Some(req) = parse_retry(n) else { bail!("unreadable retry receipt") };
    let key = req.device.to_string();
    let Some(recent) = e.recent_for_retry(&req.id, &key, MAX_RETRIES) else {
        log::info!("messenger e2ee: retry for a message not kept here");
        return Ok(());
    };
    if !may_retry(&req, &recent.chat, &e.device().fbid) {
        log::warn!("messenger e2ee: a device outside the chat asked for a message again, refused");
        return Ok(());
    }
    let _guard = e.send_lock().lock().await;
    let has_session = e.signal().lock().await.has_session(&signal_addr(&req.device)).await?;
    // whatsmeow shouldRecreateSession: no session, or a second retry, asks fresh keys.
    let fetched = if req.bundle.is_none() && (!has_session || req.count >= 2) {
        fetch_bundles(e, std::slice::from_ref(&req.device)).await.unwrap_or_default().remove(&key)
    } else {
        None
    };
    let bundle = req.bundle.as_ref().or(fetched.as_ref());
    let own = e.device();
    let own_device = msgr_jid(&own.fbid, own.wa_device_id.unwrap_or(0));
    let mut st = e.signal().lock().await;
    let msg = build_retry(&mut st, &own_device, &req, &recent, bundle).await?;
    drop(st);
    log::info!("messenger e2ee: sent a message again to a device (retry {})", req.count);
    e.send_node(&msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_chat_gets_a_message_again() {
        let req = |device: Jid, from: &str, is_group: bool| RetryRequest {
            id: "1".into(),
            count: 1,
            device,
            from: from.into(),
            participant: None,
            recipient: None,
            t: String::new(),
            is_group,
            bundle: None,
        };
        let dm = ChatId { jid: "200@msgr".into(), is_group: false };
        assert!(may_retry(&req(msgr_jid("200", 3), "200.3@msgr", false), &dm, "100"));
        assert!(may_retry(&req(msgr_jid("100", 2), "100.2@msgr", false), &dm, "100"), "our own other device");
        assert!(!may_retry(&req(msgr_jid("666", 1), "666.1@msgr", false), &dm, "100"), "a stranger");
        let group = ChatId { jid: "777@g.us".into(), is_group: true };
        assert!(may_retry(&req(msgr_jid("300", 1), "777@g.us", true), &group, "100"));
        assert!(!may_retry(&req(msgr_jid("300", 1), "888@g.us", true), &group, "100"), "through another group");
        assert!(!may_retry(&req(msgr_jid("300", 1), "300.1@msgr", false), &group, "100"), "not through the group");
    }

    #[test]
    fn facebook_ids_are_time_based() {
        let id: i64 = facebook_message_id().parse().unwrap();
        let ms = id >> 22;
        assert!(ms > 1_700_000_000_000);
    }

    #[test]
    fn participant_hash_shape() {
        let h = participant_hash(&[msgr_jid("1", 0), msgr_jid("2", 7)]);
        assert!(h.starts_with("2:") && h.len() == 10);
        // Order does not matter.
        assert_eq!(h, participant_hash(&[msgr_jid("2", 7), msgr_jid("1", 0)]));
    }

    // ---- Encrypted groups, offline: devices with their own stores talk through stanzas ----

    use super::super::e2ee::open_message;
    use super::super::e2ee_proto::{Media, MediaKind, MessageKey, MessageText};
    use super::super::e2ee_store::{Db, Device};
    use super::super::wire::marshal_node;
    use std::sync::Arc;
    use whatsapp_rust::wacore_binary::marshal::unmarshal_packed_ref;

    const GROUP: &str = "1234567890123@g.us";

    /// One test device: its store and a bundle others use to start a session with it.
    struct Dev {
        jid: Jid,
        store: SignalStore,
        db: Arc<Db>,
        bundle: PreKeyBundle,
        /// Another one-time pre-key: what the server hands out once `bundle`'s is used.
        spare: PreKeyBundle,
    }

    fn dev(name: &str, fbid: &str, device: u16) -> Dev {
        let dir = std::env::temp_dir().join(format!("msgr-e2ee-group-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let db = Db::open(&dir, fbid).unwrap();
        let mut d = Device::generate(fbid);
        d.wa_device_id = Some(device);
        db.save_device(&d);
        let pre = db.generate_prekeys(&mut d, 2);
        let bundle = |i: usize| {
            PreKeyBundle::new(
                d.registration_id,
                (device as u32).into(),
                Some((PreKeyId::from(pre[i].0), PublicKey::from_djb_public_key_bytes(&pre[i].1).unwrap())),
                SignedPreKeyId::from(d.signed_prekey_id),
                d.signed_prekey().public_key,
                d.signed_prekey_signature.clone(),
                *d.identity().identity_key(),
            )
            .unwrap()
        };
        let (first, spare) = (bundle(0), bundle(1));
        Dev { jid: msgr_jid(fbid, device), store: SignalStore::new(db.clone(), &d), db, bundle: first, spare }
    }

    fn group() -> ChatId {
        ChatId { jid: GROUP.into(), is_group: true }
    }

    /// `from` sends `content` to the group, whose devices are `to`; the stanza is written as
    /// it goes on the wire (FB_JIDs) and read back.
    async fn send_group(from: &mut Dev, to: &[&Dev], first: bool, content: &Consumer, id: &str) -> Vec<u8> {
        let (app, key) = proto::build_application(content, None);
        let tag = franking_tag(&key, &app);
        let attrs = content.stanza_attrs();
        let chat = group();
        let out = Outgoing { id, chat: &chat, app: &app, attrs: &attrs, franking_tag: &tag };
        let devices: Vec<Jid> = to.iter().map(|d| d.jid.clone()).collect();
        let bundles: HashMap<String, PreKeyBundle> =
            if first { to.iter().map(|d| (d.jid.to_string(), d.bundle.clone())).collect() } else { HashMap::new() };
        let (msg, phash, reached) = build_message(&mut from.store, &from.jid, &out, &devices, &bundles).await.unwrap();
        assert_eq!(reached, to.len());
        let mut all = devices.clone();
        all.push(from.jid.clone());
        assert_eq!(phash.as_deref(), Some(participant_hash(&all).as_str()));
        marshal_node(&msg)
    }

    /// What the server hands `to`: the group message with only that device's `enc` and the
    /// shared `skmsg`, from the group, `participant` = the sending device.
    fn deliver(sent: &[u8], sender: &Jid, to: &Jid, skmsg_first: bool) -> Vec<u8> {
        let r = unmarshal_packed_ref(sent).unwrap();
        let parts = child(&r, "participants").unwrap();
        let mine = children(parts).iter().find(|t| jid_attr(t, "jid").is_some_and(|j| same_device(&j, to))).expect("a to for the device");
        let enc = child(mine, "enc").unwrap();
        let direct = node(
            "enc",
            vec![("v", attr(enc, "v").unwrap()), ("type", attr(enc, "type").unwrap())],
            bytes(enc.content_bytes().unwrap().to_vec()),
        );
        let sk = children(&r).iter().find(|c| &*c.tag == "enc").expect("an skmsg");
        assert_eq!(attr(sk, "type").as_deref(), Some("skmsg"));
        let skmsg = node("enc", vec![("v", "3".into()), ("type", "skmsg".into())], bytes(sk.content_bytes().unwrap().to_vec()));
        let encs = if skmsg_first { vec![skmsg, direct] } else { vec![direct, skmsg] };
        let a = vec![
            ("from", GROUP.to_string()),
            ("participant", sender.to_string()),
            ("id", attr(&r, "id").unwrap()),
            ("t", "1764500000".into()),
            ("type", attr(&r, "type").unwrap()),
        ];
        marshal_node(&node("message", a, kids(encs)))
    }

    async fn open(d: &mut Dev, stanza: &[u8]) -> super::super::e2ee::Opened {
        let fbid = d.jid.user.to_string();
        let r = unmarshal_packed_ref(stanza).unwrap();
        open_message(&mut d.store, &fbid, &r).await.unwrap()
    }

    /// `d` receives what `sender` sent.
    async fn recv(d: &mut Dev, sent: &[u8], sender: &Jid, skmsg_first: bool) -> super::super::e2ee::Opened {
        let to = d.jid.clone();
        open(d, &deliver(sent, sender, &to, skmsg_first)).await
    }

    fn text(o: &super::super::e2ee::Opened) -> Vec<String> {
        o.messages
            .iter()
            .map(|m| match &m.content {
                Consumer::Text(t) => t.text.clone(),
                other => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn group_messages_go_through_sender_keys() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async {
            let mut a = dev("a", "100", 9);
            let mut b = dev("b", "200", 3);
            let mut c = dev("c", "300", 0);
            // A's other device: gets the message too, with the destination (dsm).
            let mut a2 = dev("a2", "100", 4);

            // First message: a pkmsg (new session) carrying A's sender key, then the skmsg.
            let hello = Consumer::Text(MessageText::plain("Test Mosaik group 1"));
            let sent = send_group(&mut a, &[&b, &c, &a2], true, &hello, "m1").await;
            {
                let r = unmarshal_packed_ref(&sent).unwrap();
                assert_eq!(attr(&r, "to").as_deref(), Some(GROUP));
                assert!(attr(&r, "phash").is_some_and(|p| p.starts_with("2:")));
                let parts = child(&r, "participants").unwrap();
                assert_eq!(children(parts).len(), 3);
                for t in children(parts) {
                    assert_eq!(attr(child(t, "enc").unwrap(), "type").as_deref(), Some("pkmsg"));
                }
                // Group order: participants, franking, trace, then the skmsg.
                let tags: Vec<&str> = children(&r).iter().map(|c| &*c.tag).collect();
                assert_eq!(tags, ["participants", "franking", "trace", "enc"]);
            }
            for d in [&mut b, &mut c] {
                let o = recv(d, &sent, &a.jid, false).await;
                assert!(o.chat.is_group && o.chat.jid == GROUP);
                assert_eq!((o.sender.user.as_str(), o.sender.device), ("100", 9));
                assert!(o.got_content && o.failed.is_none() && !o.from_me);
                assert_eq!(text(&o), ["Test Mosaik group 1"]);
                assert_eq!(o.messages[0].id, "m1");
                assert_eq!(o.messages[0].timestamp_ms, 1_764_500_000_000);
            }
            let o = recv(&mut a2, &sent, &a.jid, false).await;
            assert!(o.from_me && o.chat.jid == GROUP);
            assert_eq!(text(&o), ["Test Mosaik group 1"]);

            // Second message: sessions exist (msg); the skmsg coming first still opens.
            let two = Consumer::Text(MessageText::plain("Test Mosaik group 2"));
            let sent = send_group(&mut a, &[&b, &c, &a2], false, &two, "m2").await;
            let o = recv(&mut b, &sent, &a.jid, true).await;
            assert_eq!(text(&o), ["Test Mosaik group 2"]);
            // The same stanza again (our receipt was lost): handled, nothing shown twice.
            let again = deliver(&sent, &a.jid, &c.jid.clone(), false);
            assert_eq!(text(&open(&mut c, &again).await), ["Test Mosaik group 2"]);
            let o = open(&mut c, &again).await;
            assert!(o.messages.is_empty() && o.got_content, "{o:?}");

            // B answers: its own sender key reaches A and C (C's first pre-key went to A).
            c.bundle = c.spare.clone();
            let reply = Consumer::Text(MessageText::plain("Test Mosaik group 3"));
            let sent = send_group(&mut b, &[&a, &c], true, &reply, "m3").await;
            let o = recv(&mut a, &sent, &b.jid, false).await;
            assert_eq!((text(&o), o.sender.user.to_string()), (vec!["Test Mosaik group 3".to_string()], "200".to_string()));
            let o = recv(&mut c, &sent, &b.jid, false).await;
            assert_eq!(text(&o), ["Test Mosaik group 3"]);
            for d in [a.db, b.db, c.db, a2.db] {
                d.wipe();
            }
        });
    }

    #[test]
    fn group_reactions_edits_and_unsends_keep_their_target() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async {
            let mut a = dev("ra", "110", 1);
            let mut b = dev("rb", "210", 2);
            let first = Consumer::Text(MessageText::plain("Test Mosaik target"));
            let sent = send_group(&mut a, &[&b], true, &first, "t1").await;
            recv(&mut b, &sent, &a.jid, false).await;

            // B reacts to A's message: the key names the group and A as the author.
            let key = MessageKey { remote_jid: GROUP.into(), from_me: false, id: "t1".into(), participant: "110@msgr".into() };
            let react = Consumer::Reaction { key: key.clone(), text: "👍".into(), timestamp_ms: 5 };
            let sent = send_group(&mut b, &[&a], true, &react, "t2").await;
            let r = unmarshal_packed_ref(&sent).unwrap();
            assert_eq!(attr(&r, "type").as_deref(), Some("reaction"));
            assert_eq!(attr(child(&r, "meta").unwrap(), "decrypt-fail").as_deref(), Some("hide"));
            // whatsmeow puts decrypt-fail on every device's enc as well.
            let to = &children(child(&r, "participants").unwrap())[0];
            assert_eq!(attr(child(to, "enc").unwrap(), "decrypt-fail").as_deref(), Some("hide"));
            let o = recv(&mut a, &sent, &b.jid, false).await;
            assert_eq!(o.messages.len(), 1);
            assert_eq!(o.messages[0].content, react);

            // A edits and unsends its own message: edit attributes 1 then 7.
            let own = MessageKey { remote_jid: GROUP.into(), from_me: true, id: "t1".into(), participant: String::new() };
            let edit = Consumer::Edit { key: own.clone(), text: MessageText::plain("Test Mosaik edited"), timestamp_ms: 6 };
            let sent = send_group(&mut a, &[&b], false, &edit, "t3").await;
            assert_eq!(attr(&unmarshal_packed_ref(&sent).unwrap(), "edit").as_deref(), Some("1"));
            let o = recv(&mut b, &sent, &a.jid, false).await;
            assert_eq!(o.messages[0].content, edit);
            let revoke = Consumer::Revoke { key: own };
            let sent = send_group(&mut a, &[&b], false, &revoke, "t4").await;
            assert_eq!(attr(&unmarshal_packed_ref(&sent).unwrap(), "edit").as_deref(), Some("7"));
            let o = recv(&mut b, &sent, &a.jid, false).await;
            assert_eq!(o.messages[0].content, revoke);
            // An admin removing someone else's message: 8.
            let admin = Consumer::Revoke { key };
            assert_eq!(admin.stanza_attrs().edit, Some("8"));
            a.db.wipe();
            b.db.wipe();
        });
    }

    #[test]
    fn group_media_carries_its_type_on_the_skmsg() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async {
            let mut a = dev("ma", "120", 1);
            let mut b = dev("mb", "220", 5);
            let media = Media {
                file_sha256: vec![1; 32],
                media_key: vec![2; 32],
                file_enc_sha256: vec![3; 32],
                direct_path: "/v/t62.test/1".into(),
                media_key_timestamp: 1_764_500_000,
                file_length: 1234,
                mimetype: "image/jpeg".into(),
                object_id: "77".into(),
                width: 640,
                height: 480,
                seconds: 0,
            };
            let photo = Consumer::Media {
                kind: MediaKind::Image,
                media: media.clone(),
                caption: Some(MessageText::plain("Test Mosaik photo")),
                file_name: None,
                view_once: false,
            };
            let sent = send_group(&mut a, &[&b], true, &photo, "p1").await;
            let r = unmarshal_packed_ref(&sent).unwrap();
            assert_eq!(attr(&r, "type").as_deref(), Some("media"));
            // In a group the media type is on the skmsg only, not on each device's enc.
            let sk = children(&r).iter().find(|c| &*c.tag == "enc").unwrap();
            assert_eq!(attr(sk, "mediatype").as_deref(), Some("image"));
            let to = &children(child(&r, "participants").unwrap())[0];
            assert_eq!(attr(child(to, "enc").unwrap(), "mediatype"), None);
            let o = recv(&mut b, &sent, &a.jid, false).await;
            match &o.messages[0].content {
                Consumer::Media { kind, media: got, caption, .. } => {
                    assert_eq!(*kind, MediaKind::Image);
                    assert_eq!((&got.direct_path, &got.media_key, got.file_length), (&media.direct_path, &media.media_key, 1234));
                    assert_eq!((got.width, got.height), (640, 480));
                    assert_eq!(caption.as_ref().map(|c| c.text.as_str()), Some("Test Mosaik photo"));
                }
                other => panic!("not a picture: {other:?}"),
            }
            // A voice message is "ptt", as Messenger's web client names it.
            let voice = Consumer::Media { kind: MediaKind::Voice, media, caption: None, file_name: None, view_once: false };
            let sent = send_group(&mut a, &[&b], false, &voice, "p2").await;
            let r = unmarshal_packed_ref(&sent).unwrap();
            let sk = children(&r).iter().find(|c| &*c.tag == "enc").unwrap();
            assert_eq!(attr(sk, "mediatype").as_deref(), Some("ptt"));
            let o = recv(&mut b, &sent, &a.jid, false).await;
            assert!(matches!(&o.messages[0].content, Consumer::Media { kind: MediaKind::Voice, .. }));
            a.db.wipe();
            b.db.wipe();
        });
    }

    #[test]
    fn a_missing_sender_key_is_retried_and_healed() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async {
            let mut a = dev("xa", "120", 1);
            let mut b = dev("xb", "220", 2);
            let first = Consumer::Text(MessageText::plain("Test Mosaik one"));
            let sent = send_group(&mut a, &[&b], true, &first, "r1").await;
            // B gets only the skmsg (its own enc lost): no sender key, nothing to show.
            let full = deliver(&sent, &a.jid, &b.jid.clone(), false);
            let r = unmarshal_packed_ref(&full).unwrap();
            let sk = children(&r).iter().find(|c| attr(c, "type").as_deref() == Some("skmsg")).unwrap();
            let lone = node(
                "message",
                vec![("from", GROUP.into()), ("participant", a.jid.to_string()), ("id", "r1".into()), ("t", "1".into())],
                kids(vec![node("enc", vec![("v", "3".into()), ("type", "skmsg".into())], bytes(sk.content_bytes().unwrap().to_vec()))]),
            );
            let o = open(&mut b, &marshal_node(&lone)).await;
            assert!(!o.got_content && o.failed.is_some() && o.messages.is_empty());

            // B's retry receipt, as the server forwards it to A.
            let receipt = node(
                "receipt",
                vec![("from", GROUP.into()), ("participant", b.jid.to_string()), ("id", "r1".into()), ("type", "retry".into())],
                kids(vec![
                    node("retry", vec![("count", "1".into()), ("id", "r1".into()), ("t", "1".into()), ("v", "1".into())], None),
                    node("registration", vec![], bytes(vec![0, 0, 0, 1])),
                ]),
            );
            let rb = marshal_node(&receipt);
            let rr = unmarshal_packed_ref(&rb).unwrap();
            let req = parse_retry(&rr).unwrap();
            assert!(req.is_group && req.count == 1 && req.bundle.is_none());
            assert_eq!((req.device.user.as_str(), req.device.device), ("220", 2));
            let (app, key) = proto::build_application(&first, None);
            let recent = Recent {
                chat: group(),
                id: "r1".into(),
                franking_tag: franking_tag(&key, &app),
                app,
                attrs: first.stanza_attrs(),
                retries: HashMap::new(),
            };
            let again = build_retry(&mut a.store, &a.jid, &req, &recent, None).await.unwrap();
            let ab = marshal_node(&again);
            let ar = unmarshal_packed_ref(&ab).unwrap();
            assert_eq!(attr(&ar, "to").as_deref(), Some(GROUP));
            assert_eq!(attr(child(&ar, "enc").unwrap(), "count").as_deref(), Some("1"));
            // The server delivers it to B as a lone msg from A's device.
            let enc = child(&ar, "enc").unwrap();
            let delivered = node(
                "message",
                vec![("from", GROUP.into()), ("participant", a.jid.to_string()), ("id", "r1".into()), ("t", "1".into())],
                kids(vec![node(
                    "enc",
                    vec![("v", "3".into()), ("type", attr(enc, "type").unwrap())],
                    bytes(enc.content_bytes().unwrap().to_vec()),
                )]),
            );
            let o = open(&mut b, &marshal_node(&delivered)).await;
            assert_eq!(text(&o), ["Test Mosaik one"]);
            // It carried A's sender key: the next group message opens from its skmsg.
            let next = Consumer::Text(MessageText::plain("Test Mosaik two"));
            let sent = send_group(&mut a, &[&b], false, &next, "r2").await;
            let o = recv(&mut b, &sent, &a.jid, true).await;
            assert_eq!(text(&o), ["Test Mosaik two"]);
            a.db.wipe();
            b.db.wipe();
        });
    }

    #[test]
    fn group_info_device_lists_and_retry_keys_parse() {
        let g = node(
            "iq",
            vec![("type", "result".into())],
            kids(vec![node(
                "group",
                vec![("id", "1234567890123".into()), ("subject", "Test Mosaik".into())],
                kids(vec![
                    node("participant", vec![("jid", "300@msgr".into())], None),
                    node("participant", vec![("jid", "100@msgr".into()), ("type", "admin".into())], None),
                    node("participant", vec![("jid", "300@msgr".into())], None),
                ]),
            )]),
        );
        let gb = marshal_node(&g);
        let info = parse_group(&unmarshal_packed_ref(&gb).unwrap()).unwrap();
        assert_eq!(info, GroupInfo { subject: "Test Mosaik".into(), members: vec!["100".into(), "300".into()] });

        let d = node(
            "iq",
            vec![],
            kids(vec![node(
                "users",
                vec![],
                kids(vec![node(
                    "user",
                    vec![("jid", "100@msgr".into())],
                    kids(vec![node("devices", vec![], kids(vec![node("device", vec![("id", "0".into())], None), node("device", vec![("id", "12".into())], None)]))]),
                )]),
            )]),
        );
        let db = marshal_node(&d);
        let devs = parse_devices(&unmarshal_packed_ref(&db).unwrap()).unwrap();
        assert_eq!(devs.iter().map(|j| (j.user.to_string(), j.device)).collect::<Vec<_>>(), [("100".to_string(), 0), ("100".to_string(), 12)]);

        // A later retry carries the device's keys: they make a bundle.
        let x = dev("k", "400", 5);
        let b = &x.bundle;
        let id3 = |v: u32| v.to_be_bytes()[1..].to_vec();
        let spk_id = u32::from(b.signed_pre_key_id().unwrap());
        let (pk_id, pk) = (u32::from(b.pre_key_id().unwrap().unwrap()), b.pre_key_public().unwrap().unwrap());
        let receipt = node(
            "receipt",
            vec![("from", "400:5@msgr".into()), ("id", "z".into()), ("type", "retry".into())],
            kids(vec![
                node("retry", vec![("count", "2".into()), ("id", "z".into()), ("t", "1".into())], None),
                node("registration", vec![], bytes(b.registration_id().unwrap().to_be_bytes().to_vec())),
                node(
                    "keys",
                    vec![],
                    kids(vec![
                        node("type", vec![], bytes(vec![5])),
                        node("identity", vec![], bytes(b.identity_key().unwrap().public_key().public_key_bytes().to_vec())),
                        node("key", vec![], kids(vec![node("id", vec![], bytes(id3(pk_id))), node("value", vec![], bytes(pk.public_key_bytes().to_vec()))])),
                        node(
                            "skey",
                            vec![],
                            kids(vec![
                                node("id", vec![], bytes(id3(spk_id))),
                                node("value", vec![], bytes(b.signed_pre_key_public().unwrap().public_key_bytes().to_vec())),
                                node("signature", vec![], bytes(b.signed_pre_key_signature().unwrap().to_vec())),
                            ]),
                        ),
                    ]),
                ),
            ]),
        );
        let rb = marshal_node(&receipt);
        let req = parse_retry(&unmarshal_packed_ref(&rb).unwrap()).unwrap();
        assert!(!req.is_group && req.count == 2);
        let got = req.bundle.expect("a bundle from the receipt's keys");
        assert_eq!(got.identity_key().unwrap(), b.identity_key().unwrap());
        assert_eq!(got.registration_id().unwrap(), b.registration_id().unwrap());
        x.db.wipe();
    }
}
