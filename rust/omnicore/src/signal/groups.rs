//! Signal groups (version 2), as a member sees them: the group's state lives on Signal's group
//! server (storage.signal.org), encrypted with keys derived from the group's master key, which
//! the members' messages carry (zkgroup.rs). The server never learns who asks: each request
//! carries a presentation of the account's daily auth credential for this group (zkcred.rs),
//! in "Authorization: Basic base64(hex(group public params) ':' hex(presentation))".
//!
//! - GET /v2/groups/ gives the group (Group protobuf: title, description, avatar, timer,
//!   members with their encrypted IDs, roles and profile keys, invited people, access rules,
//!   revision) and the members' group send endorsements (what lets a sender reach them
//!   without saying who it is, send.rs).
//! - PATCH /v2/groups/ applies a change (GroupChange.Actions with the next revision): title,
//!   description, picture, timer, members invited or removed, leaving. The signed change it
//!   returns then goes to every member inside a message, so their apps update too.
//!
//! Written for Mosaik from Signal's public protobuf definitions and observed behaviour.

use std::collections::HashSet;
use std::sync::Mutex;

use base64::Engine as _;
use serde_json::{Value, json};

use super::crypto::{self, Res};
use super::store::{b64, unb64};
use super::zkcred::{AuthCredential, Endorsements, ServerPublic};
use super::zkgroup::{GroupParams, ServiceId, uuid_bytes};
use super::{NET, Signal};
use crate::inbox::{Inbox, ME};
use crate::tt::pb;

pub const STORAGE: &str = "https://storage.signal.org";
const DAY: u64 = 86_400;
/// A group's state is fetched again after this long when its chat is opened.
const STALE_MS: i64 = 6 * 3600 * 1000;

pub const ROLE_ADMIN: u64 = 2;
/// AccessControl.AccessRequired: who may change the group's attributes or add people.
pub const ACCESS_ADMIN: u64 = 3;

/// A full member of a group.
#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub id: ServiceId,
    pub role: u64,
    pub profile_key: Option<[u8; 32]>,
}

/// A group's state, decrypted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub revision: u32,
    pub title: String,
    pub description: String,
    pub avatar_url: String,
    pub timer: u32,
    pub members: Vec<Member>,
    /// Invited (not joined yet): by ACI or by phone-number identity.
    pub pending: Vec<ServiceId>,
    /// Asked to join with a link, waiting for an admin.
    pub requesting: Vec<ServiceId>,
    pub access_attributes: u64,
    pub access_members: u64,
    pub announcements_only: bool,
    pub terminated: bool,
}

/// One field of a group attribute blob (GroupAttributeBlob: title 1, avatar 2, timer 3,
/// description 4); the timer as 4 big-endian bytes.
fn attribute(params: &GroupParams, enc: &[u8], field: u32) -> Res<Option<Vec<u8>>> {
    if enc.is_empty() {
        return Ok(None);
    }
    let plain = params.decrypt_blob(enc)?;
    let m = pb::Msg::parse(&plain);
    Ok(match field {
        3 => Some((m.num(3) as u32).to_be_bytes().to_vec()),
        f => Some(m.bytes(f).to_vec()),
    })
}

fn attribute_text(params: &GroupParams, enc: &[u8], field: u32) -> String {
    match attribute(params, enc, field) {
        Ok(Some(b)) => String::from_utf8_lossy(&b).trim().to_string(),
        Ok(None) => String::new(),
        Err(e) => {
            log::info!("signal group attribute: {e}");
            String::new()
        }
    }
}

/// A group attribute blob, encrypted for the group server (the timer: 4 big-endian bytes).
pub fn encrypt_attribute(params: &GroupParams, field: u32, value: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    if field == 3 {
        let n = u32::from_be_bytes(value.try_into().unwrap_or([0; 4]));
        pb::num(&mut b, 3, u64::from(n));
    } else {
        pb::bytes(&mut b, field, value);
    }
    params.encrypt_blob(&crypto::random::<32>(), &b, 0)
}

/// The Group protobuf, decrypted with the group's keys (a member that doesn't decrypt is
/// skipped, with a note in the log).
pub fn parse_group(params: &GroupParams, b: &[u8]) -> State {
    let m = pb::Msg::parse(b);
    let mut s = State {
        revision: m.num(6) as u32,
        title: attribute_text(params, m.bytes(2), 1),
        description: attribute_text(params, m.bytes(11), 4),
        avatar_url: m.str(3),
        timer: match attribute(params, m.bytes(4), 3) {
            Ok(Some(b)) => u32::from_be_bytes(b.try_into().unwrap_or([0; 4])),
            _ => 0,
        },
        announcements_only: m.num(12) != 0,
        terminated: m.num(14) != 0,
        ..Default::default()
    };
    let access = m.msg(5);
    s.access_attributes = access.num(1);
    s.access_members = access.num(2);
    for raw in m.all(7) {
        let mm = pb::Msg::parse(raw);
        let id = match params.decrypt_uid(mm.bytes(1)) {
            Ok(id) => id,
            Err(e) => {
                log::info!("signal group member: {e}");
                continue;
            }
        };
        let profile_key = (!mm.bytes(3).is_empty()).then(|| params.decrypt_profile_key(mm.bytes(3), &id.uuid).ok()).flatten();
        s.members.push(Member { id, role: mm.num(2), profile_key });
    }
    for raw in m.all(8) {
        if let Ok(id) = params.decrypt_uid(pb::Msg::parse(raw).msg(1).bytes(1)) {
            s.pending.push(id);
        }
    }
    for raw in m.all(9) {
        if let Ok(id) = params.decrypt_uid(pb::Msg::parse(raw).bytes(1)) {
            s.requesting.push(id);
        }
    }
    s
}

impl State {
    pub fn member(&self, aci: &str) -> Option<&Member> {
        let u = uuid_bytes(aci)?;
        self.members.iter().find(|m| !m.id.pni && m.id.uuid == u)
    }

    pub fn is_admin(&self, aci: &str) -> bool {
        self.member(aci).is_some_and(|m| m.role == ROLE_ADMIN)
    }

    /// Whether `aci` may change the title, description, picture and timer.
    pub fn may_edit(&self, aci: &str) -> bool {
        match self.access_attributes {
            ACCESS_ADMIN => self.is_admin(aci),
            _ => self.member(aci).is_some(),
        }
    }

    /// Whether `aci` may add people.
    pub fn may_add(&self, aci: &str) -> bool {
        match self.access_members {
            ACCESS_ADMIN => self.is_admin(aci),
            _ => self.member(aci).is_some(),
        }
    }

    /// What is kept of it (in the group's record in the store).
    pub fn to_json(&self) -> Value {
        json!({
            "revision": self.revision, "title": self.title, "description": self.description, "avatar_url": self.avatar_url,
            "timer": self.timer, "access_attributes": self.access_attributes, "access_members": self.access_members,
            "announcements_only": self.announcements_only, "terminated": self.terminated,
            "members": self.members.iter().map(|m| json!({ "id": m.id.text(), "role": m.role, "pk": m.profile_key.map(|k| b64(&k)) })).collect::<Vec<_>>(),
            "pending": self.pending.iter().map(ServiceId::text).collect::<Vec<_>>(),
            "requesting": self.requesting.iter().map(ServiceId::text).collect::<Vec<_>>(),
        })
    }

    pub fn from_json(v: &Value) -> Option<State> {
        let ids = |k: &str| -> Vec<ServiceId> { v[k].as_array().map(|a| a.iter().filter_map(|x| ServiceId::parse(x.as_str()?)).collect()).unwrap_or_default() };
        let members = v["members"]
            .as_array()?
            .iter()
            .filter_map(|m| {
                let pk = m["pk"].as_str().map(unb64).and_then(|k| <[u8; 32]>::try_from(k).ok());
                Some(Member { id: ServiceId::parse(m["id"].as_str()?)?, role: m["role"].as_u64().unwrap_or(1), profile_key: pk })
            })
            .collect();
        Some(State {
            revision: v["revision"].as_u64().unwrap_or(0) as u32,
            title: v["title"].as_str().unwrap_or_default().into(),
            description: v["description"].as_str().unwrap_or_default().into(),
            avatar_url: v["avatar_url"].as_str().unwrap_or_default().into(),
            timer: v["timer"].as_u64().unwrap_or(0) as u32,
            members,
            pending: ids("pending"),
            requesting: ids("requesting"),
            access_attributes: v["access_attributes"].as_u64().unwrap_or(0),
            access_members: v["access_members"].as_u64().unwrap_or(0),
            announcements_only: v["announcements_only"].as_bool().unwrap_or(false),
            terminated: v["terminated"].as_bool().unwrap_or(false),
        })
    }
}

/// A change to a group (GroupChange.Actions), built action by action.
#[derive(Default)]
pub struct Actions {
    body: Vec<u8>,
}

impl Actions {
    fn action(&mut self, field: u32, inner: &[u8]) -> &mut Self {
        pb::bytes(&mut self.body, field, inner);
        self
    }

    pub fn title(&mut self, params: &GroupParams, title: &str) -> &mut Self {
        let mut a = Vec::new();
        pb::bytes(&mut a, 1, &encrypt_attribute(params, 1, title.as_bytes()));
        self.action(10, &a)
    }

    pub fn description(&mut self, params: &GroupParams, text: &str) -> &mut Self {
        let mut a = Vec::new();
        if !text.is_empty() {
            pb::bytes(&mut a, 1, &encrypt_attribute(params, 4, text.as_bytes()));
        }
        self.action(20, &a)
    }

    /// The picture's key on the CDN (empty: no picture).
    pub fn avatar(&mut self, key: &str) -> &mut Self {
        let mut a = Vec::new();
        if !key.is_empty() {
            pb::bytes(&mut a, 1, key.as_bytes());
        }
        self.action(11, &a)
    }

    pub fn timer(&mut self, params: &GroupParams, secs: u32) -> &mut Self {
        let mut a = Vec::new();
        pb::bytes(&mut a, 1, &encrypt_attribute(params, 3, &secs.to_be_bytes()));
        self.action(12, &a)
    }

    /// Invites someone (they join from their own app; no profile key credential needed).
    pub fn invite(&mut self, params: &GroupParams, who: &ServiceId) -> &mut Self {
        let mut member = Vec::new();
        pb::bytes(&mut member, 1, &params.encrypt_uid(who));
        pb::num(&mut member, 2, 1);
        let mut pending = Vec::new();
        pb::bytes(&mut pending, 1, &member);
        let mut a = Vec::new();
        pb::bytes(&mut a, 1, &pending);
        self.action(7, &a)
    }

    pub fn remove(&mut self, params: &GroupParams, who: &ServiceId) -> &mut Self {
        let mut a = Vec::new();
        pb::bytes(&mut a, 1, &params.encrypt_uid(who));
        self.action(4, &a)
    }

    pub fn cancel_invite(&mut self, params: &GroupParams, who: &ServiceId) -> &mut Self {
        let mut a = Vec::new();
        pb::bytes(&mut a, 1, &params.encrypt_uid(who));
        self.action(8, &a)
    }

    pub fn is_empty(&self) -> bool {
        self.body.is_empty()
    }

    /// The serialized Actions for the revision after `revision`.
    pub fn encode(&self, revision: u32) -> Vec<u8> {
        let mut out = Vec::new();
        pb::num(&mut out, 2, u64::from(revision) + 1);
        out.extend_from_slice(&self.body);
        out
    }
}

/// The "Authorization" header the group server takes for a group.
pub fn auth_header(params: &GroupParams, presentation: &[u8]) -> String {
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let user = format!("{}:{}", hex(&params.public_params()), hex(presentation));
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(user))
}

pub fn now_s() -> u64 {
    (crate::inbox::now_ms() / 1000) as u64
}

/// The groups whose state is being fetched (one fetch at a time per group).
fn in_flight() -> &'static Mutex<HashSet<String>> {
    static S: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

/// An answer of the group server.
pub struct StorageReply {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Signal {
    /// The account's auth credential for today, fetched for the coming week when missing.
    async fn auth_credential(&self) -> Res<AuthCredential> {
        let today = now_s() / DAY * DAY;
        let cached: Value = self.store.get("group_auth").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if let Some(c) = cached[today.to_string()].as_str()
            && let Ok(c) = AuthCredential::from_bytes(&unb64(c)) {
                return Ok(c);
            }
        let a = self.store.account().ok_or("not linked")?;
        let conn = self.conn()?;
        let path = format!("/v1/certificate/auth/group?redemptionStartSeconds={today}&redemptionEndSeconds={}&zkcCredential=true", today + 7 * DAY);
        let r = conn.request("GET", &path, None, &[]).await?.check("group credentials")?.json();
        let aci = ServiceId::aci(uuid_bytes(&a.aci).ok_or("bad account ID")?);
        let pni_text = r["pni"].as_str().filter(|p| !p.is_empty()).unwrap_or(&a.pni).to_string();
        let pni = ServiceId { uuid: uuid_bytes(pni_text.trim_start_matches("PNI:")).ok_or("no phone-number identity for groups")?, pni: true };
        let mut keep = serde_json::Map::new();
        let mut found = None;
        for c in r["credentials"].as_array().map(Vec::as_slice).unwrap_or_default() {
            let (Some(cred), Some(day)) = (c["credential"].as_str(), c["redemptionTime"].as_u64()) else { continue };
            match AuthCredential::receive(&unb64(cred), aci, pni, day, ServerPublic::production()) {
                Ok(c) => {
                    keep.insert(day.to_string(), json!(b64(&c.to_bytes())));
                    if day == today {
                        found = Some(c);
                    }
                }
                Err(e) => log::warn!("signal group credential: {e}"),
            }
        }
        self.store.put("group_auth", Value::Object(keep).to_string().as_bytes());
        found.ok_or_else(|| "Signal gave no group credential for today".to_string())
    }

    /// A request to the group server for a group.
    pub(super) async fn storage(&self, method: reqwest::Method, path: &str, params: &GroupParams, body: Option<Vec<u8>>) -> Res<StorageReply> {
        let cred = self.auth_credential().await?;
        let presentation = cred.present(ServerPublic::production(), params, &crypto::random::<32>())?;
        let mut rq = super::net::shared_http()
            .request(method, format!("{STORAGE}{path}"))
            .header("Authorization", auth_header(params, &presentation))
            .header("Accept", "application/x-protobuf");
        if let Some(b) = body {
            rq = rq.header("Content-Type", "application/x-protobuf").body(b);
        }
        let resp = rq.send().await.map_err(|e| format!("Signal group server: {e}"))?;
        let status = resp.status().as_u16();
        let body = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
        Ok(StorageReply { status, body })
    }

    /// A group's keys, from its portal.
    pub(super) fn group_params(&self, portal: &str) -> Res<GroupParams> {
        let g = self.store.group(portal);
        GroupParams::derive(&unb64(g["master"].as_str().unwrap_or_default())).map_err(|_| "This Signal group isn't known here yet.".to_string())
    }

    /// The state kept for a group (None before its first fetch).
    pub(super) fn group_state(&self, portal: &str) -> Option<State> {
        let g = self.store.group(portal);
        if g["fetched"].as_i64().unwrap_or(0) == 0 {
            return None;
        }
        State::from_json(&g["state"])
    }

    /// Fetches a group's state from the group server and shows it.
    pub(super) async fn fetch_group(&self, portal: &str) -> Res<State> {
        let params = self.group_params(portal)?;
        let r = self.storage(reqwest::Method::GET, "/v2/groups/", &params, None).await?;
        match r.status {
            200 => {}
            403 | 404 => {
                self.not_a_member(portal);
                return Err("You're no longer a member of this Signal group.".into());
            }
            s => return Err(format!("Signal group server: HTTP {s}")),
        }
        let (group, endorsements) = split_group_response(&r.body);
        let state = parse_group(&params, group);
        self.apply_group_state(portal, &params, &state, endorsements).await;
        Ok(state)
    }

    /// Fetches a group's state in the background (once at a time).
    pub(super) fn refresh_group(&self, portal: &str) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        // Per account: two accounts in one group each read it with their own credentials.
        let busy = format!("{}|{portal}", self.slot);
        if !in_flight().lock().unwrap_or_else(|e| e.into_inner()).insert(busy.clone()) {
            return;
        }
        let (me, portal) = (self.clone(), portal.to_string());
        rt.spawn(async move {
            if let Err(e) = me.fetch_group(&portal).await {
                log::info!("signal group state: {e}");
            }
            in_flight().lock().unwrap_or_else(|e| e.into_inner()).remove(&busy);
        });
    }

    /// Refreshes a group whose state is older than a few hours (its chat was opened).
    pub fn group_opened(&self, portal: &str) {
        let g = self.store.group(portal);
        if !g.is_null() && !g["left"].as_bool().unwrap_or(false) && crate::inbox::now_ms() - g["fetched"].as_i64().unwrap_or(0) > STALE_MS {
            self.refresh_group(portal);
        }
    }

    /// We were removed from a group (or left it): the chat stays, without us in it.
    fn not_a_member(&self, portal: &str) {
        let mut g = self.store.group(portal);
        if g.is_null() {
            return;
        }
        g["left"] = json!(true);
        self.store.set_group(portal, &g);
        if let Some(room) = self.group_room_of(portal) {
            let _ = self.inbox.db().execute("UPDATE member SET membership='leave' WHERE room_id=? AND user_id=?", rusqlite::params![room, ME]);
            self.inbox.emit("room", &room, "", NET, None);
        }
    }

    /// A group's chat (None when it has none yet).
    pub(super) fn group_room_of(&self, portal: &str) -> Option<String> {
        let me = self.me()?;
        self.inbox
            .db()
            .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, me, portal], |r| r.get(0))
            .ok()
    }

    /// Whether the group's state kept here is of a later revision than `revision`.
    fn group_newer_than(&self, portal: &str, revision: u32) -> bool {
        self.group_state(portal).is_some_and(|s| s.revision > revision)
    }

    /// Keeps a group's state and shows it: name, description, picture, members, timer.
    pub(super) async fn apply_group_state(&self, portal: &str, params: &GroupParams, s: &State, endorsements: &[u8]) {
        let me = self.me().unwrap_or_default();
        let mut g = self.store.group(portal);
        if g.is_null() {
            g = json!({ "master": b64(&params.master) });
        }
        // An answer older than what is kept (asked before, come after): nothing of it counts.
        if self.group_newer_than(portal, s.revision) {
            log::info!("signal group state: an older revision ({}) came late, left out", s.revision);
            return;
        }
        let old_avatar = g["state"]["avatar_url"].as_str().unwrap_or_default().to_string();
        g["revision"] = json!(s.revision.max(g["revision"].as_u64().unwrap_or(0) as u32));
        g["title"] = json!(s.title);
        g["state"] = s.to_json();
        g["fetched"] = json!(crate::inbox::now_ms());
        g["left"] = json!(s.member(&me).is_none());
        if !endorsements.is_empty() {
            let ids: Vec<ServiceId> = s.members.iter().map(|m| m.id).collect();
            match Endorsements::receive(endorsements, &ids, now_s(), params, ServerPublic::production()) {
                Ok(e) => g["endorsements"] = json!(b64(&e.to_bytes())),
                Err(e) => log::warn!("signal group endorsements: {e}"),
            }
        }
        self.store.set_group(portal, &g);
        // The timer as the group has it (messages sent from here carry it).
        self.store.put(&format!("timer:{portal}"), json!([s.timer, 0]).to_string().as_bytes());

        let (room, _) = self.inbox.room_for(NET, &me, portal, false, if s.title.is_empty() { "Signal group" } else { &s.title });
        self.inbox.set_room_field(&room, "topic", &s.description);
        self.inbox.set_setting(&format!("disappear:{room}"), &(i64::from(s.timer) * 1000).to_string());
        if s.avatar_url != old_avatar || (!s.avatar_url.is_empty() && self.room_avatar(&room).is_empty()) {
            if s.avatar_url.is_empty() {
                let _ = self.inbox.db().execute("UPDATE room SET avatar='' WHERE room_id=?", [&room]);
            } else {
                match self.group_avatar(params, &s.avatar_url).await {
                    Ok(img) => {
                        if let Ok((uri, _)) = self.inbox.save_media("", &img, "image/jpeg", "group.jpg") {
                            self.inbox.set_room_field(&room, "avatar", &uri);
                        }
                    }
                    Err(e) => log::info!("signal group picture: {e}"),
                }
            }
        }
        // A newer state may have come during the picture's download: its members are the ones.
        if self.group_newer_than(portal, s.revision) {
            return;
        }
        // Members: joined, invited; the others left.
        let mut present = vec![];
        let set = |user: &str, state: &str| {
            let _ = self.inbox.db().execute("UPDATE member SET membership=? WHERE room_id=? AND user_id=?", rusqlite::params![state, room, user]);
        };
        for m in &s.members {
            let aci = m.id.text();
            if aci == me {
                self.inbox.set_member(&room, ME, "", "");
                set(ME, "join");
                present.push(ME.to_string());
                continue;
            }
            if let Some(pk) = m.profile_key {
                self.learn_profile_key_if_missing(&aci, &pk);
            }
            let user = Inbox::user_id(NET, &aci);
            let avatar = self.store.contact(&aci)["avatar"].as_str().unwrap_or_default().to_string();
            self.inbox.set_member(&room, &user, &self.name_of(&aci), &avatar);
            set(&user, "join");
            present.push(user);
        }
        for p in &s.pending {
            let user = Inbox::user_id(NET, &p.text());
            let name = if p.pni { String::new() } else { self.name_of(&p.text()) };
            self.inbox.set_member(&room, &user, &name, "");
            set(&user, "invite");
            present.push(user);
        }
        {
            let db = self.inbox.db();
            let placeholders = vec!["?"; present.len()].join(",");
            let sql = if present.is_empty() {
                "UPDATE member SET membership='leave' WHERE room_id=?".to_string()
            } else {
                format!("UPDATE member SET membership='leave' WHERE room_id=? AND user_id NOT IN ({placeholders})")
            };
            let mut args: Vec<&dyn rusqlite::ToSql> = vec![&room];
            for p in &present {
                args.push(p);
            }
            let _ = db.execute(&sql, args.as_slice());
        }
        self.inbox.emit("room", &room, "", NET, None);
    }

    fn room_avatar(&self, room: &str) -> String {
        self.inbox.db().query_row("SELECT avatar FROM room WHERE room_id=?", [room], |r| r.get(0)).unwrap_or_default()
    }

    /// A group's picture: downloaded from the CDN, then decrypted with the group's blob key.
    async fn group_avatar(&self, params: &GroupParams, path: &str) -> Res<Vec<u8>> {
        let resp = super::net::shared_http().get(format!("https://cdn.signal.org/{path}")).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        let data = resp.bytes().await.map_err(|e| e.to_string())?;
        attribute(params, &data, 2)?.filter(|b| !b.is_empty()).ok_or_else(|| "empty group picture".to_string())
    }

    // ---- Changes ----

    /// Applies a change to a group on the group server, then tells the members (the signed
    /// change goes inside a message to each of them) and shows the new state. A change made
    /// meanwhile by someone else (409) is retried once on the new revision.
    pub(super) async fn change_group(&self, portal: &str, build: impl Fn(&GroupParams, &State) -> Res<Actions>) -> Res<()> {
        let params = self.group_params(portal)?;
        let mut state = match self.group_state(portal) {
            Some(s) => s,
            None => self.fetch_group(portal).await?,
        };
        for attempt in 0..2 {
            let actions = build(&params, &state)?;
            if actions.is_empty() {
                return Ok(());
            }
            let r = self.storage(reqwest::Method::PATCH, "/v2/groups/", &params, Some(actions.encode(state.revision))).await?;
            match r.status {
                200 => {
                    let change = signed_change(&r.body).to_vec();
                    let new = match self.fetch_group(portal).await {
                        Ok(s) => s,
                        Err(e) => {
                            log::info!("signal group state after a change: {e}");
                            state.clone()
                        }
                    };
                    // Everyone who was or is in the group hears of it (someone removed too).
                    let mut to: Vec<String> = state.members.iter().chain(new.members.iter()).map(|m| m.id.text()).collect();
                    to.extend(new.pending.iter().filter(|p| !p.pni).map(ServiceId::text));
                    to.sort();
                    to.dedup();
                    let revision = new.revision.max(state.revision + 1);
                    if let Err(e) = self.announce_change(&params, revision, &change, &to).await {
                        log::info!("signal group change message: {e}");
                    }
                    return Ok(());
                }
                409 if attempt == 0 => state = self.fetch_group(portal).await?,
                400 => return Err("Signal refused this change to the group.".into()),
                403 => return Err("Only the group's admins can do this in Signal.".into()),
                s => return Err(format!("Signal group server: HTTP {s}")),
            }
        }
        Err("The group changed meanwhile; try again.".into())
    }

    /// Our ACI as the group knows it.
    pub(super) fn my_service_id(&self) -> Res<ServiceId> {
        let me = self.me().ok_or("not linked")?;
        Ok(ServiceId::aci(uuid_bytes(&me).ok_or("bad account ID")?))
    }

    pub async fn rename_group(&self, portal: &str, title: &str) -> Res<()> {
        let title = title.trim().to_string();
        if title.is_empty() {
            return Err("A Signal group needs a name.".into());
        }
        let me = self.me().unwrap_or_default();
        self.change_group(portal, |p, s| {
            if !s.may_edit(&me) {
                return Err("Only the group's admins can change its name in Signal.".into());
            }
            let mut a = Actions::default();
            if s.title != title {
                a.title(p, &title);
            }
            Ok(a)
        })
        .await
    }

    pub async fn set_group_description(&self, portal: &str, text: &str) -> Res<()> {
        let text = text.trim().to_string();
        let me = self.me().unwrap_or_default();
        self.change_group(portal, |p, s| {
            if !s.may_edit(&me) {
                return Err("Only the group's admins can change its description in Signal.".into());
            }
            let mut a = Actions::default();
            if s.description != text {
                a.description(p, &text);
            }
            Ok(a)
        })
        .await
    }

    /// The disappearing-messages timer of a group (seconds, 0: off).
    pub async fn set_group_timer(&self, portal: &str, secs: u32) -> Res<()> {
        let me = self.me().unwrap_or_default();
        self.change_group(portal, |p, s| {
            if !s.may_edit(&me) {
                return Err("Only the group's admins can change this in Signal.".into());
            }
            let mut a = Actions::default();
            if s.timer != secs {
                a.timer(p, secs);
            }
            Ok(a)
        })
        .await
    }

    /// A new picture for a group: encrypted, uploaded with the form the group server gives,
    /// then set by its key.
    pub async fn set_group_avatar(&self, portal: &str, image: Vec<u8>) -> Res<()> {
        let params = self.group_params(portal)?;
        let me = self.me().unwrap_or_default();
        if let Some(s) = self.group_state(portal)
            && !s.may_edit(&me) {
                return Err("Only the group's admins can change its picture in Signal.".into());
            }
        let r = self.storage(reqwest::Method::GET, "/v2/groups/avatar/form", &params, None).await?;
        if r.status != 200 {
            return Err(format!("Signal group picture: HTTP {}", r.status));
        }
        let form = pb::Msg::parse(&r.body);
        let key = form.str(1);
        upload_cdn0(&form, encrypt_attribute(&params, 2, &image)).await?;
        self.change_group(portal, |_, _| {
            let mut a = Actions::default();
            a.avatar(&key);
            Ok(a)
        })
        .await
    }

    /// Adds someone: they are invited, and join from their own app.
    pub async fn add_group_member(&self, portal: &str, aci: &str) -> Res<()> {
        let who = ServiceId::aci(uuid_bytes(aci).ok_or("This isn't a Signal user.")?);
        let me = self.me().unwrap_or_default();
        self.change_group(portal, |p, s| {
            if !s.may_add(&me) {
                return Err("Only the group's admins can add people in Signal.".into());
            }
            let mut a = Actions::default();
            if s.members.iter().all(|m| m.id != who) && !s.pending.contains(&who) {
                a.invite(p, &who);
            }
            Ok(a)
        })
        .await
    }

    /// Removes a member (or takes back an invitation): admins only.
    pub async fn remove_group_member(&self, portal: &str, id: &str) -> Res<()> {
        let who = ServiceId::parse(id).ok_or("This isn't a Signal user.")?;
        let me = self.me().unwrap_or_default();
        self.change_group(portal, |p, s| {
            if !s.is_admin(&me) {
                return Err("Only the group's admins can remove people in Signal.".into());
            }
            let mut a = Actions::default();
            if s.members.iter().any(|m| m.id == who) {
                a.remove(p, &who);
            } else if s.pending.contains(&who) {
                a.cancel_invite(p, &who);
            }
            Ok(a)
        })
        .await
    }

    /// Leaves a group. Signal wants a group to keep an admin: the last one has to name another
    /// first (from the phone).
    pub async fn leave_group(&self, portal: &str) -> Res<()> {
        let my_id = self.my_service_id()?;
        let me = my_id.text();
        self.change_group(portal, |p, s| {
            let mut a = Actions::default();
            if s.members.iter().any(|m| m.id == my_id) {
                let others_admin = s.members.iter().any(|m| m.role == ROLE_ADMIN && m.id != my_id);
                if s.is_admin(&me) && !others_admin && s.members.len() > 1 {
                    return Err("You're this group's only admin: make someone else an admin from Signal on your phone first.".into());
                }
                a.remove(p, &my_id);
            } else if s.pending.contains(&my_id) {
                a.cancel_invite(p, &my_id);
            }
            Ok(a)
        })
        .await?;
        self.not_a_member(portal);
        Ok(())
    }

    /// What a group's chat allows here, from our role in it.
    /// Whether we are an admin of a group (who may delete others' messages for everyone).
    pub fn is_group_admin(&self, portal: &str) -> bool {
        let me = self.me().unwrap_or_default();
        !self.store.group(portal)["left"].as_bool().unwrap_or(false) && self.group_state(portal).is_some_and(|s| s.is_admin(&me))
    }

    pub fn group_caps(&self, portal: &str) -> Value {
        let me = self.me().unwrap_or_default();
        let left = self.store.group(portal)["left"].as_bool().unwrap_or(false);
        let s = self.group_state(portal).filter(|_| !left);
        let edit = s.as_ref().is_some_and(|s| s.may_edit(&me));
        let admin = s.as_ref().is_some_and(|s| s.is_admin(&me));
        let send = s.as_ref().is_some_and(|s| s.member(&me).is_some() && !s.terminated && (!s.announcements_only || s.is_admin(&me)));
        json!({
            "mute": true, "mark_unread": true, "delete": true, "send_text": send, "send_media": send,
            "send_file": send, "send_voice": send, "send_sticker": send, "location": send, "view_once": send,
            "reply": send, "edit": send, "react": send, "unsend": send, "polls": false,
            "rename": edit, "topic": edit, "avatar": edit, "disappear": edit, "members": admin, "leave": s.is_some(),
            // An admin may delete anyone's message for everyone (AdminDelete).
            "delete_others": admin,
        })
    }
}

/// The Group and the endorsements of a GroupResponse { group 1, endorsements 2 } (an answer
/// that is the Group itself, without endorsements, is taken too).
fn split_group_response(body: &[u8]) -> (&[u8], &[u8]) {
    let m = pb::Msg::parse(body);
    // A Group's field 1 is its public key, which starts with a version byte (0); a wrapped
    // Group starts with the tag of its own field 1 (0x0a).
    let inner = m.bytes(1);
    if inner.first() == Some(&0x0a) && !pb::Msg::parse(inner).bytes(1).is_empty() {
        (inner, m.bytes(2))
    } else {
        (body, &[])
    }
}

/// The signed GroupChange of a GroupChangeResponse { group_change 1, endorsements 2 } (or the
/// GroupChange itself): a GroupChange has its server signature in field 2, Actions has the
/// revision there.
fn signed_change(body: &[u8]) -> &[u8] {
    let inner = pb::Msg::parse(body).bytes(1);
    if !pb::Msg::parse(inner).bytes(2).is_empty() { inner } else { body }
}

/// Uploads a group picture with the group server's form (an S3-style POST policy).
async fn upload_cdn0(form: &pb::Msg<'_>, data: Vec<u8>) -> Res<()> {
    let boundary = format!("----mosaik{}", crypto::random::<8>().iter().map(|b| format!("{b:02x}")).collect::<String>());
    let mut body = Vec::new();
    let mut field = |name: &str, value: &[u8]| {
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes());
        body.extend_from_slice(value);
        body.extend_from_slice(b"\r\n");
    };
    // AvatarUploadAttributes: key 1, credential 2, acl 3, algorithm 4, date 5, policy 6, signature 7.
    field("key", form.bytes(1));
    field("x-amz-credential", form.bytes(2));
    field("acl", form.bytes(3));
    field("x-amz-algorithm", form.bytes(4));
    field("x-amz-date", form.bytes(5));
    field("policy", form.bytes(6));
    field("x-amz-signature", form.bytes(7));
    field("Content-Type", b"application/octet-stream");
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"file\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes());
    body.extend_from_slice(&data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let resp = super::net::shared_http()
        .post("https://cdn.signal.org/")
        .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
        .body(body)
        .send()
        .await
        .map_err(|e| format!("Signal group picture upload: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Signal group picture upload: HTTP {}", resp.status()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group_bytes(p: &GroupParams, members: &[(ServiceId, u64, [u8; 32])], pending: &[ServiceId]) -> Vec<u8> {
        let mut g = Vec::new();
        pb::bytes(&mut g, 1, &p.public_params());
        pb::bytes(&mut g, 2, &encrypt_attribute(p, 1, b"Hiking club"));
        pb::bytes(&mut g, 3, b"groups/abc");
        pb::bytes(&mut g, 4, &encrypt_attribute(p, 3, &604_800u32.to_be_bytes()));
        let mut access = Vec::new();
        pb::num(&mut access, 1, ACCESS_ADMIN);
        pb::num(&mut access, 2, 2);
        pb::bytes(&mut g, 5, &access);
        pb::num(&mut g, 6, 12);
        for (id, role, pk) in members {
            let mut m = Vec::new();
            pb::bytes(&mut m, 1, &p.encrypt_uid(id));
            pb::num(&mut m, 2, *role);
            pb::bytes(&mut m, 3, &p.encrypt_profile_key(pk, &id.uuid));
            pb::bytes(&mut g, 7, &m);
        }
        for id in pending {
            let mut m = Vec::new();
            pb::bytes(&mut m, 1, &p.encrypt_uid(id));
            let mut pm = Vec::new();
            pb::bytes(&mut pm, 1, &m);
            pb::bytes(&mut g, 8, &pm);
        }
        pb::bytes(&mut g, 11, &encrypt_attribute(p, 4, b"Sundays at 9"));
        g
    }

    #[test]
    fn group_state_decrypts() {
        let p = GroupParams::derive(&[9u8; 32]).unwrap();
        let alice = ServiceId::aci([1; 16]);
        let bob = ServiceId::aci([2; 16]);
        let carol = ServiceId { uuid: [3; 16], pni: true };
        let s = parse_group(&p, &group_bytes(&p, &[(alice, ROLE_ADMIN, [7; 32]), (bob, 1, [8; 32])], &[carol]));
        assert_eq!(s.title, "Hiking club");
        assert_eq!(s.description, "Sundays at 9");
        assert_eq!(s.timer, 604_800);
        assert_eq!(s.revision, 12);
        assert_eq!(s.avatar_url, "groups/abc");
        assert_eq!(s.members.len(), 2);
        assert_eq!(s.members[1].profile_key, Some([8; 32]));
        assert_eq!(s.pending, vec![carol]);
        let (a, b) = (alice.text(), bob.text());
        assert!(s.is_admin(&a) && !s.is_admin(&b));
        assert!(s.may_edit(&a) && !s.may_edit(&b));
        assert!(s.may_add(&b));
        assert_eq!(State::from_json(&s.to_json()).unwrap(), s);
    }

    /// A group without a description has none to decrypt (37d3329): an empty field is no
    /// description, not an error, and the rest of the group still reads.
    #[test]
    fn empty_description_is_not_decrypted() {
        let p = GroupParams::derive(&[9u8; 32]).unwrap();
        assert_eq!(attribute(&p, &[], 4).unwrap(), None);
        let mut g = Vec::new();
        pb::bytes(&mut g, 2, &encrypt_attribute(&p, 1, b"No topic"));
        pb::num(&mut g, 6, 3);
        let s = parse_group(&p, &g);
        assert_eq!((s.title.as_str(), s.description.as_str(), s.revision), ("No topic", "", 3));
    }

    #[test]
    fn actions_encode() {
        let p = GroupParams::derive(&[9u8; 32]).unwrap();
        let bob = ServiceId::aci([2; 16]);
        let mut a = Actions::default();
        a.title(&p, "New").remove(&p, &bob).invite(&p, &ServiceId::aci([4; 16])).timer(&p, 3600);
        let enc = a.encode(12);
        let m = pb::Msg::parse(&enc);
        assert_eq!(m.num(2), 13);
        assert_eq!(attribute(&p, m.msg(10).bytes(1), 1).unwrap().unwrap(), b"New");
        assert_eq!(attribute(&p, m.msg(12).bytes(1), 3).unwrap().unwrap(), 3600u32.to_be_bytes());
        assert_eq!(p.decrypt_uid(m.msg(4).bytes(1)).unwrap(), bob);
        assert_eq!(p.decrypt_uid(m.msg(7).msg(1).msg(1).bytes(1)).unwrap(), ServiceId::aci([4; 16]));
        assert!(Actions::default().is_empty());
    }

    #[test]
    fn group_responses() {
        let p = GroupParams::derive(&[9u8; 32]).unwrap();
        let g = group_bytes(&p, &[(ServiceId::aci([1; 16]), ROLE_ADMIN, [7; 32])], &[]);
        let mut wrapped = Vec::new();
        pb::bytes(&mut wrapped, 1, &g);
        pb::bytes(&mut wrapped, 2, b"endorsements");
        assert_eq!(split_group_response(&wrapped), (&g[..], &b"endorsements"[..]));
        assert_eq!(split_group_response(&g), (&g[..], &[][..]));
        let mut change = Vec::new();
        pb::bytes(&mut change, 1, &Actions::default().encode(3));
        pb::bytes(&mut change, 2, &[1u8; 64]);
        let mut resp = Vec::new();
        pb::bytes(&mut resp, 1, &change);
        assert_eq!(signed_change(&resp), &change[..]);
        assert_eq!(signed_change(&change), &change[..]);
    }

    #[test]
    fn auth_header_shape() {
        let p = GroupParams::derive(&[9u8; 32]).unwrap();
        let h = auth_header(&p, &[0xab, 0xcd]);
        let raw = base64::engine::general_purpose::STANDARD.decode(h.strip_prefix("Basic ").unwrap()).unwrap();
        let s = String::from_utf8(raw).unwrap();
        let (user, pass) = s.split_once(':').unwrap();
        assert_eq!(user.len(), 97 * 2);
        assert_eq!(pass, "abcd");
    }
}
