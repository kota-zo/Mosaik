//! What the Signal linked device keeps on the phone (signal.sqlite in the engine's directory):
//! the account (identity keys, device ID, password), our pre-keys, the sessions with each
//! peer device and the peers' identity keys.

use std::path::Path;
use std::sync::Mutex;

use base64::Engine as _;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::crypto::Res;

/// How the errors of writes that keys depend on start (a message they concern stays on the
/// server, to be opened again).
pub const NOT_SAVED: &str = "couldn't save";

pub fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

pub fn unb64(s: &str) -> Vec<u8> {
    let s = s.trim();
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(s.trim_end_matches('=')))
        .or_else(|_| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')))
        .unwrap_or_default()
}

/// The linked account. Keys are base64 (private keys: 32 raw bytes; public: 0x05 ‖ 32).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Account {
    pub aci: String,
    #[serde(default)]
    pub pni: String,
    #[serde(default)]
    pub number: String,
    pub device_id: u32,
    pub password: String,
    pub aci_private: String,
    pub aci_public: String,
    #[serde(default)]
    pub pni_private: String,
    #[serde(default)]
    pub pni_public: String,
    pub aci_registration_id: u32,
    #[serde(default)]
    pub pni_registration_id: u32,
    #[serde(default)]
    pub profile_key: String,
    #[serde(default)]
    pub account_entropy_pool: String,
    #[serde(default)]
    pub read_receipts: bool,
    /// Our own profile name, once known.
    #[serde(default)]
    pub name: String,
}

impl Account {
    /// The chat connection's user name: ACI.deviceId.
    pub fn login(&self) -> String {
        format!("{}.{}", self.aci, self.device_id)
    }
}

/// Which of our two identities a key belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ident {
    Aci,
    Pni,
}

impl Ident {
    pub fn as_str(self) -> &'static str {
        match self {
            Ident::Aci => "aci",
            Ident::Pni => "pni",
        }
    }
}

/// Pre-key kinds: one-time EC, signed EC, Kyber (one-time or last resort).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Ec,
    Signed,
    Kyber,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Ec => "ec",
            Kind::Signed => "signed",
            Kind::Kyber => "kyber",
        }
    }
}

pub struct Store {
    db: Mutex<Connection>,
}

impl Store {
    /// The store in `path` ("signal.sqlite" in the engine's directory for the first account).
    pub fn open(path: &Path) -> Res<Store> {
        let db = crate::at_rest::open_db(path).map_err(|e| e.to_string())?;
        Self::init(db)
    }

    pub fn memory() -> Store {
        Self::init(Connection::open_in_memory().expect("sqlite")).expect("schema")
    }

    fn init(db: Connection) -> Res<Store> {
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS kv (k TEXT PRIMARY KEY, v BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS prekey (ident TEXT NOT NULL, kind TEXT NOT NULL, id INTEGER NOT NULL,
                 data BLOB NOT NULL, last_resort INTEGER NOT NULL DEFAULT 0, used INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (ident, kind, id));
             CREATE TABLE IF NOT EXISTS session (addr TEXT PRIMARY KEY, data BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS identity (service TEXT PRIMARY KEY, key BLOB NOT NULL);
             CREATE TABLE IF NOT EXISTS expiring (room TEXT NOT NULL, remote TEXT NOT NULL, secs INTEGER NOT NULL,
                 mine INTEGER NOT NULL, ts INTEGER NOT NULL, started INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (room, remote));
             CREATE INDEX IF NOT EXISTS expiring_due ON expiring (started, secs);",
        )
        .map_err(|e| e.to_string())?;
        Ok(Store { db: Mutex::new(db) })
    }

    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn get(&self, k: &str) -> Option<Vec<u8>> {
        self.db().query_row("SELECT v FROM kv WHERE k=?1", [k], |r| r.get(0)).optional().ok().flatten()
    }

    pub fn put(&self, k: &str, v: &[u8]) {
        if let Err(e) = self.try_put(k, v) {
            log::warn!("signal store: couldn't save {k}: {e}");
        }
    }

    /// Saves a value, or says why it couldn't be (what keys depend on must not go unsaved).
    pub fn try_put(&self, k: &str, v: &[u8]) -> Res<()> {
        self.db().execute("INSERT OR REPLACE INTO kv (k, v) VALUES (?1, ?2)", params![k, v]).map(drop).map_err(|e| e.to_string())
    }

    pub fn get_str(&self, k: &str) -> Option<String> {
        self.get(k).and_then(|v| String::from_utf8(v).ok())
    }

    pub fn account(&self) -> Option<Account> {
        serde_json::from_slice(&self.get("account")?).ok()
    }

    pub fn set_account(&self, a: &Account) {
        self.put("account", &serde_json::to_vec(a).unwrap_or_default());
    }

    /// The next free ID of a pre-key kind (IDs are 24-bit and wrap).
    pub fn next_id(&self, ident: Ident, kind: Kind) -> u32 {
        let k = format!("next.{}.{}", ident.as_str(), kind.as_str());
        let n: u32 = self.get_str(&k).and_then(|s| s.parse().ok()).unwrap_or(2);
        n.clamp(1, 0xFF_FFFF)
    }

    pub fn set_next_id(&self, ident: Ident, kind: Kind, n: u32) -> Res<()> {
        let n = if n > 0xFF_FFFF { 1 } else { n };
        self.try_put(&format!("next.{}.{}", ident.as_str(), kind.as_str()), n.to_string().as_bytes())
    }

    pub fn put_prekey(&self, ident: Ident, kind: Kind, id: u32, data: &[u8], last_resort: bool) -> Res<()> {
        self.db()
            .execute(
                "INSERT OR REPLACE INTO prekey (ident, kind, id, data, last_resort) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![ident.as_str(), kind.as_str(), id, data, last_resort],
            )
            .map(drop)
            .map_err(|e| e.to_string())
    }

    pub fn prekey(&self, ident: Ident, kind: Kind, id: u32) -> Option<(Vec<u8>, bool)> {
        self.db()
            .query_row(
                "SELECT data, last_resort FROM prekey WHERE ident=?1 AND kind=?2 AND id=?3",
                params![ident.as_str(), kind.as_str(), id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten()
    }

    /// A one-time pre-key is gone once a session was built with it (last-resort ones stay).
    pub fn remove_prekey(&self, ident: Ident, kind: Kind, id: u32) -> Res<()> {
        self.db()
            .execute("DELETE FROM prekey WHERE ident=?1 AND kind=?2 AND id=?3 AND last_resort=0", params![ident.as_str(), kind.as_str(), id])
            .map(drop)
            .map_err(|e| e.to_string())
    }

    pub fn session(&self, addr: &str) -> Option<Vec<u8>> {
        self.db().query_row("SELECT data FROM session WHERE addr=?1", [addr], |r| r.get(0)).optional().ok().flatten()
    }

    /// Saves a session. A session's chains move on with each message: a message must not
    /// leave before its session is saved, or a later one would reuse its keys.
    pub fn put_session(&self, addr: &str, data: &[u8]) -> Res<()> {
        self.db()
            .execute("INSERT OR REPLACE INTO session (addr, data) VALUES (?1, ?2)", params![addr, data])
            .map(drop)
            .map_err(|e| format!("couldn't save a Signal session: {e}"))
    }

    pub fn remove_session(&self, addr: &str) {
        if let Err(e) = self.db().execute("DELETE FROM session WHERE addr=?1", [addr]) {
            log::warn!("signal store: couldn't forget a session: {e}");
        }
    }

    /// The device IDs we hold a session with, for one service ID.
    pub fn session_devices(&self, service: &str) -> Vec<u32> {
        let db = self.db();
        let Ok(mut st) = db.prepare("SELECT addr FROM session WHERE addr LIKE ?1") else { return vec![] };
        st.query_map([format!("{service}.%")], |r| r.get::<_, String>(0))
            .map(|rows| rows.flatten().filter_map(|a| a.rsplit('.').next()?.parse().ok()).collect())
            .unwrap_or_default()
    }

    pub fn identity(&self, service: &str) -> Option<Vec<u8>> {
        self.db().query_row("SELECT key FROM identity WHERE service=?1", [service], |r| r.get(0)).optional().ok().flatten()
    }

    /// Saves a peer's identity key; true when it replaced a different one.
    pub fn set_identity(&self, service: &str, key: &[u8]) -> Res<bool> {
        let db = self.db();
        let old: Option<Vec<u8>> =
            db.query_row("SELECT key FROM identity WHERE service=?1", [service], |r| r.get(0)).optional().map_err(|e| format!("couldn't save a Signal identity: {e}"))?;
        if old.as_deref() == Some(key) {
            return Ok(false);
        }
        db.execute("INSERT OR REPLACE INTO identity (service, key) VALUES (?1, ?2)", params![service, key])
            .map_err(|e| format!("couldn't save a Signal identity: {e}"))?;
        Ok(old.is_some())
    }

    /// What we know of a person (by ACI): {name (the phone's contacts), profile (their
    /// profile name), number, pk (profile key, base64), avatar (media URI)}; null if nothing.
    pub fn contact(&self, aci: &str) -> serde_json::Value {
        self.get(&format!("contact.{aci}")).and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or(serde_json::Value::Null)
    }

    /// Every person known here: (service ID, what is kept about them).
    pub fn contacts(&self) -> Vec<(String, serde_json::Value)> {
        let db = self.db();
        let Ok(mut st) = db.prepare("SELECT substr(k, 9), v FROM kv WHERE k LIKE 'contact.%'") else { return vec![] };
        st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)))
            .map(|rows| rows.flatten().filter_map(|(id, v)| Some((id, serde_json::from_slice(&v).ok()?))).collect())
            .unwrap_or_default()
    }

    pub fn set_contact(&self, aci: &str, c: &serde_json::Value) {
        self.put(&format!("contact.{aci}"), c.to_string().as_bytes());
    }

    /// A group by portal: {master (base64), revision, title}; null if unknown.
    pub fn group(&self, portal: &str) -> serde_json::Value {
        self.get(&format!("group.{portal}")).and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or(serde_json::Value::Null)
    }

    pub fn set_group(&self, portal: &str, g: &serde_json::Value) {
        self.put(&format!("group.{portal}"), g.to_string().as_bytes());
    }

    /// Everything forgotten (logout), all tables or none: a failure halfway leaves the account
    /// as it was, so forgetting it can be tried again.
    pub fn wipe(&self) -> Res<()> {
        let db = self.db();
        let tx = db.unchecked_transaction().map_err(|e| format!("Signal store: {e}"))?;
        tx.execute_batch("DELETE FROM kv; DELETE FROM prekey; DELETE FROM session; DELETE FROM identity; DELETE FROM expiring;")
            .map_err(|e| format!("Signal store: {e}"))?;
        tx.commit().map_err(|e| format!("Signal store: {e}"))
    }

    // ---- Disappearing messages (expire.rs) ----

    /// A message that disappears `secs` after its timer starts (`started`, ms; 0: not yet).
    pub fn put_expiring(&self, room: &str, remote: &str, secs: u32, mine: bool, ts: i64, started: i64) {
        let _ = self.db().execute(
            "INSERT INTO expiring (room, remote, secs, mine, ts, started) VALUES (?1,?2,?3,?4,?5,?6)
             ON CONFLICT (room, remote) DO UPDATE SET secs=excluded.secs, started=MAX(expiring.started, excluded.started)",
            params![room, remote, secs, mine, ts, started],
        );
    }

    /// The timers of a chat's messages from others sent up to `upto` start at `at` (they were
    /// read then). Returns how many started.
    pub fn start_expiring(&self, room: &str, upto: i64, at: i64) -> usize {
        self.db().execute("UPDATE expiring SET started=?3 WHERE room=?1 AND started=0 AND mine=0 AND ts<=?2", params![room, upto, at]).unwrap_or(0)
    }

    /// The messages whose time is up at `now`: (room, remote ID).
    pub fn due_expiring(&self, now: i64) -> Vec<(String, String)> {
        let db = self.db();
        let Ok(mut st) = db.prepare("SELECT room, remote FROM expiring WHERE started>0 AND started + secs*1000 <= ?1 LIMIT 200") else { return vec![] };
        st.query_map([now], |r| Ok((r.get(0)?, r.get(1)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// When the next message disappears (ms), if one's timer runs.
    pub fn next_expiry(&self) -> Option<i64> {
        self.db().query_row("SELECT MIN(started + secs*1000) FROM expiring WHERE started>0", [], |r| r.get::<_, Option<i64>>(0)).ok().flatten()
    }

    pub fn remove_expiring(&self, room: &str, remote: &str) {
        let _ = self.db().execute("DELETE FROM expiring WHERE room=?1 AND remote=?2", params![room, remote]);
    }

    /// When a message's timer started (ms; 0: not yet), with its length (s), if it has one.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn expiring(&self, room: &str, remote: &str) -> Option<(u32, i64)> {
        self.db().query_row("SELECT secs, started FROM expiring WHERE room=?1 AND remote=?2", params![room, remote], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prekeys_and_sessions() {
        let s = Store::memory();
        s.put_prekey(Ident::Aci, Kind::Kyber, 1, b"lr", true).unwrap();
        s.put_prekey(Ident::Aci, Kind::Kyber, 2, b"ot", false).unwrap();
        s.remove_prekey(Ident::Aci, Kind::Kyber, 1).unwrap();
        s.remove_prekey(Ident::Aci, Kind::Kyber, 2).unwrap();
        assert_eq!(s.prekey(Ident::Aci, Kind::Kyber, 1), Some((b"lr".to_vec(), true)));
        assert_eq!(s.prekey(Ident::Aci, Kind::Kyber, 2), None);
        s.put_session("abc.1", b"x").unwrap();
        s.put_session("abc.3", b"y").unwrap();
        let mut d = s.session_devices("abc");
        d.sort();
        assert_eq!(d, vec![1, 3]);
        assert!(!s.set_identity("abc", b"k1").unwrap());
        assert!(!s.set_identity("abc", b"k1").unwrap());
        assert!(s.set_identity("abc", b"k2").unwrap());
        assert_eq!(s.next_id(Ident::Pni, Kind::Ec), 2);
    }

    /// A store that can't write says so: nothing that keys depend on is lost in silence.
    #[test]
    fn failed_writes_are_errors() {
        let s = Store::memory();
        s.db().execute_batch("PRAGMA query_only=ON;").unwrap();
        assert!(s.put_session("abc.1", b"x").is_err());
        assert!(s.put_prekey(Ident::Aci, Kind::Ec, 1, b"k", false).is_err());
        assert!(s.set_identity("abc", b"k1").is_err());
        assert!(s.try_put("k", b"v").is_err());
        assert!(s.set_next_id(Ident::Aci, Kind::Ec, 5).is_err());
    }

    /// A wipe that fails halfway erases nothing: the account is still there to retry with.
    #[test]
    fn a_failed_wipe_keeps_everything() {
        let s = Store::memory();
        s.put("account", b"a");
        s.put_session("abc.1", b"x").unwrap();
        // The last table can't be emptied: everything before it must come back.
        s.db().execute_batch("ALTER TABLE expiring RENAME TO expiring_away;").unwrap();
        assert!(s.wipe().is_err());
        assert_eq!(s.get("account").as_deref(), Some(&b"a"[..]));
        assert_eq!(s.session_devices("abc"), vec![1]);
        s.db().execute_batch("ALTER TABLE expiring_away RENAME TO expiring;").unwrap();
        s.wipe().unwrap();
        assert!(s.get("account").is_none() && s.session_devices("abc").is_empty());
    }
}
