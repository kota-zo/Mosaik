//! Signal's storage service (storage.signal.org): where the account keeps, end-to-end
//! encrypted, what every device of it shares about its chats: the contacts and groups (names,
//! profile keys, blocked, archived, muted, marked unread, hidden), and the account's own
//! settings (pinned chats, read receipts, typing indicators, link previews).
//!
//! The service holds a manifest (its version and the list of record identifiers) and one item
//! per record. Everything is AES-256-GCM (12-byte nonce first, no associated data) with keys
//! from the account's master key: storage key = HMAC-SHA256(master, "Storage Service
//! Encryption"); the manifest's key = HMAC(storage key, "Manifest_<version>"); an item's key =
//! HKDF-SHA256 of the manifest's record key with the item's raw ID (or, for manifests without
//! one, HMAC(storage key, "Item_<base64 ID>")). The master key itself comes from the account
//! entropy pool the phone sends when linking (or in a Keys sync message).
//!
//! A change made here is written as a new item (records are immutable: a changed record gets
//! a new random ID, the old one is deleted) with a manifest one version up; the server refuses
//! it (409) when another device wrote first, and it is tried again on the newer manifest. The
//! record's fields this device doesn't know are kept as they were, byte for byte.
//!
//! Written for Mosaik from the fields of Signal's public StorageService.proto and the observed
//! behaviour of its apps; no code taken from Signal's libraries.

use serde_json::{Value, json};

use super::content::{service_id, uuid_bytes};
use super::crypto::{self, Res};
use super::store::{Store, b64, unb64};
use crate::tt::pb::{self, Msg};

pub const HOST: &str = "https://storage.signal.org";
/// At most this many items per read request (what Signal's apps use).
pub const READ_CHUNK: usize = 2500;

/// Identifier types of the manifest.
pub const T_CONTACT: u64 = 1;
pub const T_GROUPV2: u64 = 3;
pub const T_ACCOUNT: u64 = 4;

/// "Always" for a mute (Signal's apps write the largest signed 64-bit time).
pub const MUTED_FOREVER: u64 = i64::MAX as u64;

// ---- Keys and encryption ----

/// The master key from the account entropy pool (its 64 characters as given).
pub fn master_key_from_pool(pool: &str) -> Option<[u8; 32]> {
    if pool.len() != 64 || !pool.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    crypto::hkdf(None, pool.as_bytes(), b"20240801_SIGNAL_SVR_MASTER_KEY", 32).try_into().ok()
}

pub fn storage_key(master: &[u8]) -> [u8; 32] {
    crypto::hmac256(master, &[b"Storage Service Encryption"])
}

pub fn manifest_key(storage_key: &[u8], version: u64) -> [u8; 32] {
    crypto::hmac256(storage_key, &[format!("Manifest_{version}").as_bytes()])
}

pub fn item_key(storage_key: &[u8], record_ikm: &[u8], raw_id: &[u8]) -> [u8; 32] {
    if record_ikm.is_empty() {
        return crypto::hmac256(storage_key, &[format!("Item_{}", b64(raw_id)).as_bytes()]);
    }
    let mut info = b"20240801_SIGNAL_STORAGE_SERVICE_ITEM_".to_vec();
    info.extend_from_slice(raw_id);
    crypto::hkdf(None, record_ikm, &info, 32).try_into().expect("32 bytes")
}

pub fn open(key: &[u8], data: &[u8]) -> Res<Vec<u8>> {
    use aes_gcm::aead::Aead;
    if data.len() < 12 + 16 {
        return Err("storage: record cut short".into());
    }
    let cipher = <aes_gcm::Aes256Gcm as aes_gcm::KeyInit>::new_from_slice(key).map_err(|_| "storage: bad key")?;
    let (nonce, ct) = data.split_at(12);
    let nonce: [u8; 12] = nonce.try_into().expect("12 bytes");
    cipher.decrypt((&nonce).into(), ct).map_err(|_| "storage: record doesn't open".to_string())
}

pub fn seal(key: &[u8], plain: &[u8]) -> Vec<u8> {
    use aes_gcm::aead::Aead;
    let cipher = <aes_gcm::Aes256Gcm as aes_gcm::KeyInit>::new_from_slice(key).expect("32-byte key");
    let nonce = crypto::random::<12>();
    let mut out = nonce.to_vec();
    out.extend(cipher.encrypt((&nonce).into(), plain).expect("gcm"));
    out
}

// ---- The manifest ----

/// What is kept of the manifest here (the version and every identifier, even those of records
/// this device doesn't read, so a manifest written from here lists them all again).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Manifest {
    pub version: u64,
    pub record_ikm: Vec<u8>,
    /// (raw ID, type)
    pub ids: Vec<(Vec<u8>, u64)>,
}

impl Manifest {
    /// From the decrypted ManifestRecord.
    pub fn parse(b: &[u8], version: u64) -> Manifest {
        let m = Msg::parse(b);
        let ids = m.all(2).into_iter().map(|i| { let i = Msg::parse(i); (i.bytes(1).to_vec(), i.num(2)) }).collect();
        Manifest { version, record_ikm: m.bytes(4).to_vec(), ids }
    }

    /// The ManifestRecord, written by device `device`.
    pub fn encode(&self, device: u32) -> Vec<u8> {
        let mut o = Vec::new();
        pb::num(&mut o, 1, self.version);
        for (raw, kind) in &self.ids {
            let mut i = Vec::new();
            pb::bytes(&mut i, 1, raw);
            pb::num(&mut i, 2, *kind);
            pb::bytes(&mut o, 2, &i);
        }
        pb::num(&mut o, 3, u64::from(device));
        if !self.record_ikm.is_empty() {
            pb::bytes(&mut o, 4, &self.record_ikm);
        }
        o
    }

    fn to_json(&self) -> Value {
        json!({ "v": self.version, "ikm": b64(&self.record_ikm), "ids": self.ids.iter().map(|(r, t)| json!([b64(r), t])).collect::<Vec<_>>() })
    }

    fn from_json(v: &Value) -> Manifest {
        let ids = v["ids"].as_array().map(|a| a.iter().map(|i| (unb64(i[0].as_str().unwrap_or_default()), i[1].as_u64().unwrap_or(0))).collect()).unwrap_or_default();
        Manifest { version: v["v"].as_u64().unwrap_or(0), record_ikm: unb64(v["ikm"].as_str().unwrap_or_default()), ids }
    }
}

/// The StorageManifest the server keeps: (version, encrypted ManifestRecord).
pub fn parse_storage_manifest(b: &[u8]) -> (u64, Vec<u8>) {
    let m = Msg::parse(b);
    (m.num(1), m.bytes(2).to_vec())
}

// ---- Records ----

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContactRec {
    pub aci: String,
    pub pni: String,
    pub e164: String,
    pub profile_key: Vec<u8>,
    /// The name the user gave them (nickname, else the phone's contact).
    pub name: String,
    /// The name of their profile, as the record has it.
    pub profile_name: String,
    pub blocked: bool,
    /// Messages from them accepted (their message request answered, or a chat started).
    pub whitelisted: bool,
    pub archived: bool,
    pub marked_unread: bool,
    pub muted_until: u64,
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupRec {
    pub master_key: Vec<u8>,
    pub blocked: bool,
    pub whitelisted: bool,
    pub archived: bool,
    pub marked_unread: bool,
    pub muted_until: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Pin {
    /// A person, by ACI.
    Contact(String),
    /// A group, by master key.
    Group(Vec<u8>),
    Other,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccountRec {
    pub profile_key: Vec<u8>,
    pub name: String,
    pub read_receipts: bool,
    pub typing_indicators: bool,
    pub link_previews: bool,
    pub pinned: Vec<Pin>,
    /// The timer new chats start with (seconds, 0 off).
    pub universal_timer: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Record {
    Contact(ContactRec),
    Group(GroupRec),
    Account(AccountRec),
    Other,
}

fn joined(a: String, b: String) -> String {
    [a, b].into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

/// A StorageRecord, decrypted.
pub fn parse_record(b: &[u8]) -> Record {
    let m = Msg::parse(b);
    if has(&m, 1) {
        let c = m.msg(1);
        let nick = c.msg(22);
        let name = [joined(nick.str(1), nick.str(2)), joined(c.str(17), c.str(18)), c.str(19)].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
        return Record::Contact(ContactRec {
            aci: service_id(&c.str(1), c.bytes(25)),
            pni: { let p = service_id(&c.str(15), c.bytes(26)); p.trim_start_matches("PNI:").to_string() },
            e164: c.str(2),
            profile_key: c.bytes(3).to_vec(),
            name,
            profile_name: joined(c.str(6), c.str(7)),
            blocked: c.num(9) != 0,
            whitelisted: c.num(10) != 0,
            archived: c.num(11) != 0,
            marked_unread: c.num(12) != 0,
            muted_until: c.num(13),
            hidden: c.num(20) != 0,
        });
    }
    if has(&m, 3) {
        let g = m.msg(3);
        return Record::Group(GroupRec {
            master_key: g.bytes(1).to_vec(),
            blocked: g.num(2) != 0,
            whitelisted: g.num(3) != 0,
            archived: g.num(4) != 0,
            marked_unread: g.num(5) != 0,
            muted_until: g.num(6),
        });
    }
    if has(&m, 4) {
        let a = m.msg(4);
        let pinned = a
            .all(14)
            .into_iter()
            .map(|p| {
                let p = Msg::parse(p);
                if has(&p, 1) {
                    let c = p.msg(1);
                    Pin::Contact(service_id(&c.str(1), c.bytes(3)))
                } else if has(&p, 4) {
                    Pin::Group(p.bytes(4).to_vec())
                } else {
                    Pin::Other
                }
            })
            .collect();
        return Record::Account(AccountRec {
            profile_key: a.bytes(1).to_vec(),
            name: joined(a.str(2), a.str(3)),
            read_receipts: a.num(6) != 0,
            typing_indicators: a.num(8) != 0,
            link_previews: a.num(11) != 0,
            pinned,
            universal_timer: a.num(17) as u32,
        });
    }
    Record::Other
}

fn has(m: &Msg, f: u32) -> bool {
    m.0.iter().any(|(n, _)| *n == f)
}

// ---- Changing a record, keeping what this device doesn't read ----

fn read_varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let (mut v, mut shift) = (0u64, 0u32);
    loop {
        let c = *b.get(*i)?;
        *i += 1;
        if shift < 64 {
            v |= u64::from(c & 0x7f) << shift;
        }
        if c < 0x80 {
            return Some(v);
        }
        shift += 7;
        if shift > 70 {
            return None;
        }
    }
}

/// A message's fields as they are written: (number, the field's bytes, key included).
fn raw_fields(b: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let key = read_varint(b, &mut i)?;
        let (f, w) = ((key >> 3) as u32, key & 7);
        match w {
            0 => {
                read_varint(b, &mut i)?;
            }
            1 => i += 8,
            5 => i += 4,
            2 => {
                let n = read_varint(b, &mut i)? as usize;
                i = i.checked_add(n)?;
            }
            _ => return None,
        }
        if i > b.len() || f == 0 {
            return None;
        }
        out.push((f, &b[start..i]));
    }
    Some(out)
}

/// The message with the fields `remove` taken out and `add` (encoded fields) added at the end;
/// every other field as it was.
pub fn rewrite(b: &[u8], remove: &[u32], add: &[u8]) -> Res<Vec<u8>> {
    let fields = raw_fields(b).ok_or("storage: record isn't readable")?;
    let mut out = Vec::with_capacity(b.len() + add.len());
    for (f, raw) in fields {
        if !remove.contains(&f) {
            out.extend_from_slice(raw);
        }
    }
    out.extend_from_slice(add);
    Ok(out)
}

/// A change to a chat's record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    Archived(bool),
    MarkedUnread(bool),
    /// Until when (ms; MUTED_FOREVER: always; 0: not muted).
    Muted(u64),
    Blocked(bool),
    Whitelisted(bool),
}

/// The record's field a change sets (contact, group).
fn field_of(c: Change, contact: bool) -> u32 {
    match (c, contact) {
        (Change::Blocked(_), true) => 9,
        (Change::Blocked(_), false) => 2,
        (Change::Whitelisted(_), true) => 10,
        (Change::Whitelisted(_), false) => 3,
        (Change::Archived(_), true) => 11,
        (Change::Archived(_), false) => 4,
        (Change::MarkedUnread(_), true) => 12,
        (Change::MarkedUnread(_), false) => 5,
        (Change::Muted(_), true) => 13,
        (Change::Muted(_), false) => 6,
    }
}

/// A contact's or group's record (`record_field` 1 or 3 of StorageRecord) with a change made.
pub fn change_record(record: &[u8], changes: &[Change]) -> Res<Vec<u8>> {
    let outer = raw_fields(record).ok_or("storage: record isn't readable")?;
    let (field, inner) = outer
        .iter()
        .find_map(|(f, raw)| (*f == 1 || *f == 3).then(|| (*f, Msg::parse(raw).bytes(*f).to_vec())))
        .ok_or("storage: not a chat's record")?;
    let contact = field == 1;
    let mut inner = inner;
    for c in changes {
        let f = field_of(*c, contact);
        let v = match *c {
            Change::Archived(b) | Change::MarkedUnread(b) | Change::Blocked(b) | Change::Whitelisted(b) => u64::from(b),
            Change::Muted(t) => t,
        };
        let mut add = Vec::new();
        if v != 0 {
            pb::num(&mut add, f, v);
        }
        // Blocking: when, too (unknown is 0).
        let blocked_at = if contact { 27 } else { 13 };
        let mut remove = vec![f];
        if let Change::Blocked(b) = *c {
            remove.push(blocked_at);
            if b {
                pb::num(&mut add, blocked_at, crate::inbox::now_ms() as u64);
            }
        }
        inner = rewrite(&inner, &remove, &add)?;
    }
    let mut add = Vec::new();
    pb::bytes(&mut add, field, &inner);
    rewrite(record, &[field], &add)
}

/// A new contact record (for a person the service had no record of).
pub fn new_contact(aci: &str) -> Vec<u8> {
    let mut c = Vec::new();
    pb::bytes(&mut c, 1, aci.as_bytes());
    pb::bytes(&mut c, 25, &uuid_bytes(aci));
    let mut r = Vec::new();
    pb::bytes(&mut r, 1, &c);
    r
}

/// A new group record.
pub fn new_group(master_key: &[u8]) -> Vec<u8> {
    let mut g = Vec::new();
    pb::bytes(&mut g, 1, master_key);
    let mut r = Vec::new();
    pb::bytes(&mut r, 3, &g);
    r
}

/// The account record with a chat pinned (at the end of the pinned list) or unpinned.
pub fn change_pin(record: &[u8], pin: &Pin, on: bool) -> Res<Vec<u8>> {
    let outer = raw_fields(record).ok_or("storage: record isn't readable")?;
    let inner = outer.iter().find_map(|(f, raw)| (*f == 4).then(|| Msg::parse(raw).bytes(4).to_vec())).ok_or("storage: not the account's record")?;
    let fields = raw_fields(&inner).ok_or("storage: record isn't readable")?;
    let same = |raw: &[u8]| -> bool {
        let entry = Msg::parse(raw).bytes(14).to_vec();
        let p = Msg::parse(&entry);
        match pin {
            Pin::Contact(aci) => has(&p, 1) && service_id(&p.msg(1).str(1), p.msg(1).bytes(3)) == *aci,
            Pin::Group(mk) => p.bytes(4) == mk.as_slice(),
            Pin::Other => false,
        }
    };
    let mut out = Vec::new();
    for (f, raw) in &fields {
        if *f == 14 && same(raw) {
            continue;
        }
        out.extend_from_slice(raw);
    }
    if on {
        let mut p = Vec::new();
        match pin {
            Pin::Contact(aci) => {
                let mut c = Vec::new();
                pb::bytes(&mut c, 1, aci.as_bytes());
                pb::bytes(&mut c, 3, &uuid_bytes(aci));
                pb::bytes(&mut p, 1, &c);
            }
            Pin::Group(mk) => pb::bytes(&mut p, 4, mk),
            Pin::Other => return Err("storage: nothing to pin".into()),
        }
        pb::bytes(&mut out, 14, &p);
    }
    let mut add = Vec::new();
    pb::bytes(&mut add, 4, &out);
    rewrite(record, &[4], &add)
}

// ---- Requests ----

pub fn read_operation(keys: &[Vec<u8>]) -> Vec<u8> {
    let mut o = Vec::new();
    for k in keys {
        pb::bytes(&mut o, 1, k);
    }
    o
}

/// StorageItems: (key, encrypted value).
pub fn parse_items(b: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    Msg::parse(b).all(1).into_iter().map(|i| { let i = Msg::parse(i); (i.bytes(1).to_vec(), i.bytes(2).to_vec()) }).collect()
}

/// WriteOperation: the new manifest (version, encrypted), the items added, the keys deleted.
pub fn write_operation(version: u64, manifest: &[u8], insert: &[(Vec<u8>, Vec<u8>)], delete: &[Vec<u8>]) -> Vec<u8> {
    let mut m = Vec::new();
    pb::num(&mut m, 1, version);
    pb::bytes(&mut m, 2, manifest);
    let mut o = Vec::new();
    pb::bytes(&mut o, 1, &m);
    for (k, v) in insert {
        let mut i = Vec::new();
        pb::bytes(&mut i, 1, k);
        pb::bytes(&mut i, 2, v);
        pb::bytes(&mut o, 2, &i);
    }
    for k in delete {
        pb::bytes(&mut o, 3, k);
    }
    o
}

/// One HTTPS request to the storage service. (status, body)
pub async fn request(method: reqwest::Method, path: &str, auth: &str, body: Option<Vec<u8>>) -> Res<(u16, Vec<u8>)> {
    let mut r = super::net::shared_http()
        .request(method, format!("{HOST}{path}"))
        .header("Authorization", auth)
        .header("Accept", "application/x-protobuf");
    if let Some(b) = body {
        r = r.header("Content-Type", "application/x-protobuf").body(b);
    }
    let resp = r.send().await.map_err(|e| format!("storage: {e}"))?;
    let status = resp.status().as_u16();
    let body = resp.bytes().await.map_err(|e| format!("storage: {e}"))?.to_vec();
    Ok((status, body))
}

// ---- What is kept here ----

/// The manifest and records as last read, in the Signal store.
pub struct Local<'a>(pub &'a Store);

impl Local<'_> {
    pub fn manifest(&self) -> Manifest {
        self.0.get("st.manifest").and_then(|b| serde_json::from_slice(&b).ok()).map(|v| Manifest::from_json(&v)).unwrap_or_default()
    }

    pub fn set_manifest(&self, m: &Manifest) {
        self.0.put("st.manifest", m.to_json().to_string().as_bytes());
    }

    pub fn item(&self, raw_id: &[u8]) -> Option<Vec<u8>> {
        self.0.get(&format!("st.item.{}", b64(raw_id)))
    }

    /// Keeps a record and where it is found (a contact by ACI, a group by master key, the
    /// account).
    pub fn put_item(&self, raw_id: &[u8], record: &[u8]) {
        self.0.put(&format!("st.item.{}", b64(raw_id)), record);
        if let Some(k) = index_key(&parse_record(record)) {
            self.0.put(&k, b64(raw_id).as_bytes());
        }
    }

    pub fn remove_item(&self, raw_id: &[u8]) {
        if let Some(rec) = self.item(raw_id)
            && let Some(k) = index_key(&parse_record(&rec))
            && self.0.get_str(&k).as_deref() == Some(b64(raw_id).as_str()) {
                self.0.put(&k, b"");
            }
        self.0.put(&format!("st.item.{}", b64(raw_id)), b"");
    }

    /// The record of a contact, a group or the account: (raw ID, record).
    pub fn find(&self, index: &str) -> Option<(Vec<u8>, Vec<u8>)> {
        let id = unb64(&self.0.get_str(index)?);
        let rec = self.item(&id).filter(|r| !r.is_empty())?;
        Some((id, rec))
    }
}

/// Where a record is found by what it is about.
pub fn index_key(r: &Record) -> Option<String> {
    match r {
        Record::Contact(c) if !c.aci.is_empty() => Some(format!("st.contact.{}", c.aci)),
        Record::Group(g) if g.master_key.len() == 32 => Some(format!("st.group.{}", b64(&g.master_key))),
        Record::Account(_) => Some("st.account".into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(h: &str) -> Vec<u8> {
        (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn storage_key_known_answer() {
        // The published known answer for a master key of 32 0x2a bytes.
        assert_eq!(storage_key(&[0x2a; 32]).to_vec(), unhex("3f31b618172a9f8ad45e290788e6176736e6161d4ea0e8050f8553521f59c200"));
        assert!(master_key_from_pool("short").is_none());
        let pool = "a".repeat(64);
        assert_eq!(master_key_from_pool(&pool).unwrap().len(), 32);
        assert_ne!(item_key(&[1; 32], &[], b"id"), item_key(&[1; 32], &[2; 32], b"id"));
    }

    #[test]
    fn seal_and_open() {
        let k = manifest_key(&[3; 32], 7);
        let sealed = seal(&k, b"hello");
        assert_eq!(open(&k, &sealed).unwrap(), b"hello");
        assert!(open(&manifest_key(&[3; 32], 8), &sealed).is_err());
    }

    fn contact_record() -> Vec<u8> {
        let mut c = Vec::new();
        pb::bytes(&mut c, 1, b"11111111-1111-1111-1111-111111111111");
        pb::bytes(&mut c, 3, &[9; 32]);
        pb::bytes(&mut c, 6, b"Ana");
        pb::bytes(&mut c, 17, b"Ana");
        pb::bytes(&mut c, 18, b"Lopez");
        pb::num(&mut c, 10, 1);
        pb::num(&mut c, 13, 5000);
        // A field this device doesn't read: kept.
        pb::bytes(&mut c, 23, b"a note");
        pb::bytes(&mut c, 99, b"future");
        let mut r = Vec::new();
        pb::bytes(&mut r, 1, &c);
        r
    }

    #[test]
    fn records_read_and_changed() {
        let r = contact_record();
        let Record::Contact(c) = parse_record(&r) else { panic!() };
        assert_eq!((c.aci.as_str(), c.name.as_str(), c.profile_name.as_str(), c.whitelisted, c.muted_until, c.archived), ("11111111-1111-1111-1111-111111111111", "Ana Lopez", "Ana", true, 5000, false));
        let changed = change_record(&r, &[Change::Archived(true), Change::Muted(0), Change::Blocked(true)]).unwrap();
        let Record::Contact(c2) = parse_record(&changed) else { panic!() };
        assert!(c2.archived && c2.blocked && c2.muted_until == 0);
        assert_eq!((c2.name.as_str(), c2.profile_key.len()), ("Ana Lopez", 32));
        let inner = Msg::parse(&changed).bytes(1).to_vec();
        assert_eq!(Msg::parse(&inner).str(99), "future");
        assert_eq!(Msg::parse(&inner).str(23), "a note");
        assert!(Msg::parse(&inner).num(27) > 0);
        let back = change_record(&changed, &[Change::Archived(false), Change::Blocked(false)]).unwrap();
        let Record::Contact(c3) = parse_record(&back) else { panic!() };
        assert!(!c3.archived && !c3.blocked);
        assert_eq!(Msg::parse(&Msg::parse(&back).bytes(1).to_vec()).num(27), 0);

        let g = new_group(&[4; 32]);
        let g2 = change_record(&g, &[Change::MarkedUnread(true), Change::Muted(MUTED_FOREVER)]).unwrap();
        let Record::Group(gr) = parse_record(&g2) else { panic!() };
        assert_eq!((gr.master_key, gr.marked_unread, gr.muted_until), (vec![4; 32], true, MUTED_FOREVER));
        let Record::Contact(nc) = parse_record(&new_contact("22222222-2222-2222-2222-222222222222")) else { panic!() };
        assert_eq!(nc.aci, "22222222-2222-2222-2222-222222222222");
    }

    #[test]
    fn pins() {
        let mut a = Vec::new();
        pb::num(&mut a, 6, 1);
        let mut p = Vec::new();
        pb::bytes(&mut p, 4, &[5; 32]);
        pb::bytes(&mut a, 14, &p);
        pb::bytes(&mut a, 33, b"user.01");
        let mut r = Vec::new();
        pb::bytes(&mut r, 4, &a);
        let aci = "33333333-3333-3333-3333-333333333333".to_string();
        let r2 = change_pin(&r, &Pin::Contact(aci.clone()), true).unwrap();
        let Record::Account(acc) = parse_record(&r2) else { panic!() };
        assert_eq!(acc.pinned, vec![Pin::Group(vec![5; 32]), Pin::Contact(aci.clone())]);
        assert!(acc.read_receipts);
        let r3 = change_pin(&r2, &Pin::Group(vec![5; 32]), false).unwrap();
        let Record::Account(acc) = parse_record(&r3) else { panic!() };
        assert_eq!(acc.pinned, vec![Pin::Contact(aci)]);
        assert_eq!(Msg::parse(&Msg::parse(&r3).bytes(4).to_vec()).str(33), "user.01");
    }

    #[test]
    fn manifest_round_trip() {
        let m = Manifest { version: 12, record_ikm: vec![7; 32], ids: vec![(vec![1; 16], T_CONTACT), (vec![2; 16], 9)] };
        let enc = m.encode(3);
        assert_eq!(Manifest::parse(&enc, 12), m);
        assert_eq!(Manifest::from_json(&m.to_json()), m);
        let op = write_operation(13, &[1, 2], &[(vec![3], vec![4])], &[vec![5]]);
        let w = Msg::parse(&op);
        assert_eq!(parse_storage_manifest(w.bytes(1)), (13, vec![1, 2]));
        assert_eq!(parse_items(&{ let mut s = Vec::new(); pb::bytes(&mut s, 1, w.bytes(2)); s }), vec![(vec![3], vec![4])]);
        assert_eq!(w.bytes(3), &[5]);
        let s = Store::memory();
        let l = Local(&s);
        l.put_item(&[1; 16], &contact_record());
        assert_eq!(l.find("st.contact.11111111-1111-1111-1111-111111111111").unwrap().0, vec![1; 16]);
        l.remove_item(&[1; 16]);
        assert!(l.find("st.contact.11111111-1111-1111-1111-111111111111").is_none());
    }
}
