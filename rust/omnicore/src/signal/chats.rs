//! The chat list of the linked account, kept the same as on the phone: the chats it has
//! (its contact sync says which people are in its chat list; every group of the storage
//! service), with what the storage service says of each (pinned, archived, muted, marked
//! unread, blocked), both ways: a change made here is written to the storage service, and the
//! phone told to read it again.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use reqwest::Method;
use rusqlite::params;
use serde_json::json;

use super::content;
use super::crypto::{self, Res};
use super::recv::group_portal;
use super::storage::{self, Change, Local, Manifest, Pin, Record};
use super::store::{b64, unb64};
use super::{NET, Signal, zk};

const TAG_FAVOURITE: &str = "m.favourite";
const TAG_ARCHIVED: &str = "fi.omnichat.archived";

/// A write refused because another device wrote first is tried again this many times.
const WRITE_TRIES: usize = 3;

/// Signal's mute time as the inbox keeps it (-1 always, 0 not muted, else until when in ms).
pub fn muted_from(until: u64) -> i64 {
    if until == 0 {
        0
    } else if until >= storage::MUTED_FOREVER / 2 {
        -1
    } else if (until as i64) < crate::inbox::now_ms() {
        0
    } else {
        until as i64
    }
}

pub fn muted_to(until: i64) -> u64 {
    match until {
        u if u < 0 => storage::MUTED_FOREVER,
        0 => 0,
        u => u as u64,
    }
}

impl Signal {
    /// The account's master key (from its entropy pool), when the phone gave it.
    fn master_key(&self) -> Option<[u8; 32]> {
        let a = self.store.account()?;
        storage::master_key_from_pool(&a.account_entropy_pool)
    }

    /// The chat of a portal, when there is one (none is made).
    pub(super) fn room_of_portal(&self, portal: &str) -> Option<String> {
        let me = self.me()?;
        self.inbox
            .db()
            .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", params![NET, me, portal], |r| r.get(0))
            .ok()
    }

    /// A chat in the list even before its first message here (a chat of the phone's list);
    /// `position`: its place in the phone's list (those without a message yet keep that order).
    pub(super) fn list_room(&self, room: &str, position: Option<u32>) {
        let key = format!("listed.{room}");
        let value = position.map(|p| p.to_string()).unwrap_or_else(|| "100000".into());
        let had = self.inbox.setting(&key);
        if had.is_none() || (position.is_some() && had.as_deref() != Some(value.as_str())) {
            self.inbox.set_setting(&key, &value);
            self.inbox.emit("room", room, "", NET, None);
        }
    }

    /// A group of the storage service: its key kept (its record is written with it), and its
    /// chat made when its name is known. Its name and picture are on Signal's group server,
    /// read with zero-knowledge credentials this version doesn't make yet: a group without
    /// a message here yet (one that carries its name) isn't listed rather than listed nameless.
    fn known_group_room(&self, master_key: &[u8]) -> Option<String> {
        let portal = group_portal(&zk::group_keys(master_key).0);
        let mut g = self.store.group(&portal);
        if g.is_null() {
            g = json!({ "master": b64(master_key), "revision": 0 });
            self.store.set_group(&portal, &g);
        }
        if g["title"].as_str().is_none_or(str::is_empty) {
            return None;
        }
        self.group_room(master_key, 0)
    }

    fn set_tag(&self, room: &str, tag: &str, on: bool) {
        let db = self.inbox.db();
        let changed = if on {
            db.execute(
                "UPDATE room SET tags=json_insert(CASE WHEN json_valid(tags) THEN tags ELSE '[]' END, '$[#]', ?1)
                 WHERE room_id=?2 AND NOT EXISTS (SELECT 1 FROM json_each(CASE WHEN json_valid(room.tags) THEN room.tags ELSE '[]' END) WHERE value=?1)",
                params![tag, room],
            )
        } else {
            db.execute(
                "UPDATE room SET tags=(SELECT COALESCE(json_group_array(value), '[]') FROM json_each(room.tags) WHERE value<>?1)
                 WHERE room_id=?2 AND json_valid(tags) AND EXISTS (SELECT 1 FROM json_each(room.tags) WHERE value=?1)",
                params![tag, room],
            )
        }
        .unwrap_or(0);
        drop(db);
        if changed > 0 {
            self.inbox.emit("room", room, "", NET, None);
        }
    }

    /// What the storage service says of a chat, applied to it here.
    fn apply_state(&self, room: &str, archived: bool, unread: bool, muted_until: u64, blocked: bool) {
        self.set_tag(room, TAG_ARCHIVED, archived);
        let muted = muted_from(muted_until);
        let n = self
            .inbox
            .db()
            .execute(
                "UPDATE room SET muted_until=?2, marked_unread=?3 WHERE room_id=?1 AND (muted_until<>?2 OR marked_unread<>?3)",
                params![room, muted, unread],
            )
            .unwrap_or(0);
        let key = format!("blocked.{room}");
        if (self.inbox.setting(&key).as_deref() == Some("1")) != blocked {
            self.inbox.set_setting(&key, if blocked { "1" } else { "" });
            self.inbox.emit("room", room, "", NET, None);
        } else if n > 0 {
            self.inbox.emit("room", room, "", NET, None);
        }
    }

    // ---- Reading the storage service ----

    /// Reads the storage service again in the background (once at a time; asks made meanwhile
    /// make one more read after it).
    pub(super) fn queue_storage_sync(&self) {
        if self.storage_queued.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let _held = me.storage_lock.lock().await;
                me.storage_queued.store(false, Ordering::SeqCst);
                if let Err(e) = me.storage_sync_locked().await {
                    log::warn!("signal storage: {e}");
                }
            });
        } else {
            // Nothing will run it: the next call queues it again.
            self.storage_queued.store(false, Ordering::SeqCst);
        }
    }

    async fn storage_auth(&self) -> Res<String> {
        let r = self.conn()?.request("GET", "/v1/storage/auth", None, &[]).await?.check("storage auth")?.json();
        let (u, p) = (r["username"].as_str().unwrap_or_default(), r["password"].as_str().unwrap_or_default());
        if u.is_empty() {
            return Err("storage auth: no credentials".into());
        }
        Ok(super::net::basic_auth(u, p))
    }

    /// Reads what changed on the storage service since the last read, and applies it. Called
    /// with `storage_lock` held.
    async fn storage_sync_locked(&self) -> Res<()> {
        let Some(master) = self.master_key() else {
            log::info!("signal storage: no master key from the phone yet");
            return Ok(());
        };
        let auth = self.storage_auth().await?;
        self.storage_fetch(&master, &auth).await
    }

    async fn storage_fetch(&self, master: &[u8; 32], auth: &str) -> Res<()> {
        let local = Local(&self.store);
        let cur = local.manifest();
        let path = if cur.version > 0 { format!("/v1/storage/manifest/version/{}", cur.version) } else { "/v1/storage/manifest".to_string() };
        let (status, body) = storage::request(Method::GET, &path, auth, None).await?;
        match status {
            200 => {}
            // Up to date, or nothing kept there yet.
            204 | 404 => return Ok(()),
            s => return Err(format!("storage manifest: HTTP {s}")),
        }
        let sk = storage::storage_key(master);
        let (version, enc) = storage::parse_storage_manifest(&body);
        if version < cur.version {
            // An older manifest (an old answer replayed): what changed since would be undone.
            return Err(format!("storage manifest {version} is older than ours ({})", cur.version));
        }
        let plain = storage::open(&storage::manifest_key(&sk, version), &enc)?;
        let m = Manifest::parse(&plain, version);
        let now: HashSet<&Vec<u8>> = m.ids.iter().map(|(r, _)| r).collect();
        let missing: Vec<Vec<u8>> = m.ids.iter().filter(|(r, _)| local.item(r).is_none_or(|i| i.is_empty())).map(|(r, _)| r.clone()).collect();
        let mut records = Vec::new();
        for chunk in missing.chunks(storage::READ_CHUNK) {
            let (status, body) = storage::request(Method::PUT, "/v1/storage/read", auth, Some(storage::read_operation(chunk))).await?;
            if status != 200 {
                return Err(format!("storage read: HTTP {status}"));
            }
            for (key, value) in storage::parse_items(&body) {
                if !chunk.contains(&key) {
                    continue;
                }
                match storage::open(&storage::item_key(&sk, &m.record_ikm, &key), &value) {
                    Ok(rec) => records.push((key, rec)),
                    Err(e) => log::warn!("signal storage item: {e}"),
                }
            }
        }
        log::info!("signal storage: version {version}, {} records read", records.len());
        // People and groups first: the account's pinned chats point at them.
        let mut account = None;
        for (_, rec) in &records {
            match storage::parse_record(rec) {
                Record::Account(a) => account = Some(a),
                r => self.apply_record(&r),
            }
        }
        if let Some(a) = account {
            self.apply_account(&a);
        }
        // Kept only once every chunk was read and applied: an item stored before a later chunk
        // fails would count as already known on the retry, and never be applied.
        for (key, rec) in &records {
            local.put_item(key, rec);
        }
        for (r, _) in &cur.ids {
            if !now.contains(r) {
                local.remove_item(r);
            }
        }
        // An item the server left out (or that could not be opened) keeps the old version, so the
        // next sync asks for it again instead of being told nothing changed.
        if records.len() < missing.len() {
            log::warn!("signal storage: {} of {} records missing, version {version} not kept yet", missing.len() - records.len(), missing.len());
            return Ok(());
        }
        local.set_manifest(&m);
        Ok(())
    }

    fn apply_record(&self, r: &Record) {
        match r {
            Record::Contact(c) if !c.aci.is_empty() => {
                let mut k = self.store.contact(&c.aci);
                if k.is_null() {
                    k = json!({});
                }
                let before = k.clone();
                if !c.name.is_empty() {
                    k["name"] = json!(c.name);
                }
                if !c.profile_name.is_empty() && k["profile"].as_str().is_none_or(str::is_empty) {
                    k["profile"] = json!(c.profile_name);
                }
                if !c.e164.is_empty() {
                    k["number"] = json!(c.e164);
                }
                if c.profile_key.len() == 32 && k["pk"].as_str() != Some(b64(&c.profile_key).as_str()) {
                    k["pk"] = json!(b64(&c.profile_key));
                    k["pf"] = json!(0);
                }
                k["accepted"] = json!(c.whitelisted);
                k["blocked"] = json!(c.blocked);
                if k != before {
                    self.store.set_contact(&c.aci, &k);
                }
                // A chat the phone shows a state for is one of its chats.
                let listed = (c.archived || c.marked_unread || c.muted_until > 0) && !c.hidden && !c.blocked;
                let room = match self.room_of_portal(&c.aci) {
                    Some(r) => Some(r),
                    None if listed => self.dm_room(&c.aci),
                    None => None,
                };
                if let Some(room) = room {
                    if listed {
                        self.list_room(&room, None);
                    }
                    if c.whitelisted {
                        self.inbox.set_request(&room, false);
                    }
                    self.apply_state(&room, c.archived, c.marked_unread, c.muted_until, c.blocked);
                    if k != before {
                        self.person_changed(&c.aci);
                    }
                    self.want_profile(&c.aci);
                }
            }
            Record::Group(g) if g.master_key.len() == 32 => {
                let portal = group_portal(&zk::group_keys(&g.master_key).0);
                let room = match self.room_of_portal(&portal) {
                    Some(r) => Some(r),
                    None if !g.blocked => self.known_group_room(&g.master_key),
                    None => None,
                };
                if let Some(room) = room {
                    if !g.blocked {
                        self.list_room(&room, None);
                    }
                    self.apply_state(&room, g.archived, g.marked_unread, g.muted_until, g.blocked);
                }
            }
            _ => {}
        }
    }

    fn apply_account(&self, a: &storage::AccountRec) {
        if let Some(mut acc) = self.store.account() {
            let mut changed = acc.read_receipts != a.read_receipts;
            acc.read_receipts = a.read_receipts;
            if acc.name.is_empty() && !a.name.is_empty() {
                acc.name = a.name.clone();
                changed = true;
            }
            if changed {
                self.store.set_account(&acc);
            }
        }
        self.store.put("cfg.typing", if a.typing_indicators { b"1" } else { b"0" });
        self.store.put("cfg.previews", if a.link_previews { b"1" } else { b"0" });
        self.store.put("cfg.timer", a.universal_timer.to_string().as_bytes());
        // Pinned: those of the account, in its order; no other Signal chat.
        let mut pinned = HashSet::new();
        for p in &a.pinned {
            let room = match p {
                Pin::Contact(aci) if !aci.is_empty() => self.room_of_portal(aci).or_else(|| self.dm_room(aci)),
                Pin::Group(mk) if mk.len() == 32 => {
                    let portal = group_portal(&zk::group_keys(mk).0);
                    self.room_of_portal(&portal).or_else(|| self.known_group_room(mk))
                }
                _ => None,
            };
            if let Some(room) = room {
                self.list_room(&room, None);
                self.set_tag(&room, TAG_FAVOURITE, true);
                pinned.insert(room);
            }
        }
        let Some(me) = self.me() else { return };
        let rooms: Vec<String> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare("SELECT room_id FROM room WHERE network=? AND login_id=?") else { return };
            st.query_map(params![NET, me], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
        };
        for room in rooms.iter().filter(|r| !pinned.contains(*r)) {
            self.set_tag(room, TAG_FAVOURITE, false);
        }
    }

    // ---- Writing to it ----

    /// A chat's state changed here (archived, muted…): written to its record, then the
    /// phone told. `portal`: a person's ACI or a group's portal.
    pub async fn storage_change(&self, portal: &str, changes: &[Change]) -> Res<()> {
        let index = self.record_index(portal)?;
        let fresh = if portal.starts_with("group:") {
            let master = unb64(self.store.group(portal)["master"].as_str().unwrap_or_default());
            if master.len() != 32 {
                return Err("storage: this group's key isn't known".into());
            }
            storage::new_group(&master)
        } else {
            storage::new_contact(portal)
        };
        let kind = if portal.starts_with("group:") { storage::T_GROUPV2 } else { storage::T_CONTACT };
        let changes = changes.to_vec();
        self.storage_write(&index, kind, Some(fresh), move |rec| storage::change_record(rec, &changes)).await
    }

    /// A chat pinned or unpinned here: the account's record lists it (or no more).
    pub async fn storage_pin(&self, portal: &str, on: bool) -> Res<()> {
        let pin = if portal.starts_with("group:") {
            let master = unb64(self.store.group(portal)["master"].as_str().unwrap_or_default());
            if master.len() != 32 {
                return Err("storage: this group's key isn't known".into());
            }
            Pin::Group(master)
        } else {
            Pin::Contact(portal.to_string())
        };
        self.storage_write("st.account", storage::T_ACCOUNT, None, move |rec| storage::change_pin(rec, &pin, on)).await
    }

    fn record_index(&self, portal: &str) -> Res<String> {
        if portal.starts_with("group:") {
            let master = unb64(self.store.group(portal)["master"].as_str().unwrap_or_default());
            if master.len() != 32 {
                return Err("storage: this group's key isn't known".into());
            }
            Ok(format!("st.group.{}", b64(&master)))
        } else {
            Ok(format!("st.contact.{portal}"))
        }
    }

    /// Writes one record changed by `change` (made from `fresh` when the service has none),
    /// on the newest manifest; tried again when another device wrote first.
    async fn storage_write(&self, index: &str, kind: u64, fresh: Option<Vec<u8>>, change: impl Fn(&[u8]) -> Res<Vec<u8>>) -> Res<()> {
        let master = self.master_key().ok_or("Signal's storage key isn't known on this device yet.")?;
        let device = self.store.account().map(|a| a.device_id).unwrap_or(0);
        let _held = self.storage_lock.lock().await;
        let auth = self.storage_auth().await?;
        let sk = storage::storage_key(&master);
        let local = Local(&self.store);
        for _ in 0..WRITE_TRIES {
            self.storage_fetch(&master, &auth).await?;
            let base = local.manifest();
            if base.version == 0 {
                return Err("storage: nothing kept on Signal's storage service yet".into());
            }
            let (old_id, old) = match local.find(index) {
                Some((id, rec)) => (Some(id), rec),
                None => (None, fresh.clone().ok_or("storage: no such record")?),
            };
            let record = change(&old)?;
            if record == old && old_id.is_some() {
                return Ok(());
            }
            let new_id = crypto::random::<16>().to_vec();
            let mut next = base.clone();
            next.version = base.version + 1;
            next.ids.retain(|(r, _)| Some(r) != old_id.as_ref());
            next.ids.push((new_id.clone(), kind));
            let manifest = storage::seal(&storage::manifest_key(&sk, next.version), &next.encode(device));
            let item = storage::seal(&storage::item_key(&sk, &next.record_ikm, &new_id), &record);
            let delete: Vec<Vec<u8>> = old_id.iter().cloned().collect();
            let op = storage::write_operation(next.version, &manifest, &[(new_id.clone(), item)], &delete);
            let (status, _) = storage::request(Method::PUT, "/v1/storage", &auth, Some(op)).await?;
            match status {
                200..=299 => {
                    if let Some(id) = &old_id {
                        local.remove_item(id);
                    }
                    local.put_item(&new_id, &record);
                    local.set_manifest(&next);
                    // What was written is what shows here (a read meanwhile may have put back
                    // the record's older state).
                    match storage::parse_record(&record) {
                        Record::Account(a) => self.apply_account(&a),
                        r => self.apply_record(&r),
                    }
                    self.tell_phone_storage_changed().await;
                    return Ok(());
                }
                // Another device wrote first: again, on its manifest.
                409 => continue,
                s => return Err(format!("storage write: HTTP {s}")),
            }
        }
        Err("Signal's storage service kept changing; try again.".into())
    }

    /// FetchLatest(storage manifest) to the account's other devices.
    async fn tell_phone_storage_changed(&self) {
        let Some(me) = self.me() else { return };
        let mut f = Vec::new();
        crate::tt::pb::num(&mut f, 1, 2);
        let ts = super::send::now();
        if let Err(e) = self.send_content(&me, &content::content_sync(12, &f), ts, false).await {
            log::info!("signal: storage change not told to the phone: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mute_times() {
        assert_eq!(muted_from(0), 0);
        assert_eq!(muted_from(storage::MUTED_FOREVER), -1);
        assert_eq!(muted_from(5), 0);
        let later = (crate::inbox::now_ms() + 60_000) as u64;
        assert_eq!(muted_from(later), later as i64);
        assert_eq!(muted_to(-1), storage::MUTED_FOREVER);
        assert_eq!(muted_to(0), 0);
        assert_eq!(muted_to(1234), 1234);
    }
}
