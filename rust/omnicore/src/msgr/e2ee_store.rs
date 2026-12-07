//! Persistent state of Messenger's encrypted half: the registered device (identity key,
//! registration ID, signed pre-key, Noise static key, device UUID and the `wa_device_id` Meta
//! gave it) and the Signal stores (sessions, identities, one-time pre-keys, sender keys), all in
//! one SQLite file in the engine's data dir, one file per Facebook account.

use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use wacore::libsignal::protocol::{
    Direction, IdentityChange, IdentityKey, IdentityKeyPair, IdentityKeyStore, KeyPair, PreKeyId, PreKeyRecord,
    PreKeyStore, PrivateKey, ProtocolAddress, SenderKeyName, SenderKeyRecord, SenderKeyStore, SessionRecord,
    SessionStore, SignalProtocolError, SignedPreKeyId, SignedPreKeyRecord, SignedPreKeyStore,
};
use whatsapp_rust::async_trait;

type SResult<T> = wacore::libsignal::protocol::error::Result<T>;

/// The device this client registered with Meta (fb_register_v2).
#[derive(Clone, Serialize, Deserialize)]
pub struct Device {
    pub fbid: String,
    /// Our device UUID (fb_register_v2 `device_id`, ClientPayload `fbDeviceId`).
    pub uuid: String,
    /// The device number Meta assigned (`wa_device_id` in the register answer).
    pub wa_device_id: Option<u16>,
    pub registration_id: u32,
    pub identity_private: Vec<u8>,
    pub signed_prekey_id: u32,
    pub signed_prekey_private: Vec<u8>,
    pub signed_prekey_signature: Vec<u8>,
    pub noise_private: Vec<u8>,
    /// Next one-time pre-key ID to generate.
    pub next_prekey_id: u32,
    /// link_device answered OK.
    pub linked: bool,
}

impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Device").field("wa_device_id", &self.wa_device_id).field("linked", &self.linked).finish_non_exhaustive()
    }
}

fn rng() -> impl rand::Rng + rand::CryptoRng {
    rand::rng()
}

impl Device {
    /// A fresh device: new identity, registration ID, signed pre-key and Noise key.
    pub fn generate(fbid: &str) -> Self {
        let mut r = rng();
        let identity = IdentityKeyPair::generate(&mut r);
        let spk = KeyPair::generate(&mut r);
        let sig = identity
            .private_key()
            .calculate_signature(&spk.public_key.serialize(), &mut r)
            .expect("signing a fresh pre-key");
        let noise = KeyPair::generate(&mut r);
        let mut b = [0u8; 4];
        let _ = getrandom::getrandom(&mut b);
        // Signal registration IDs are 14 bits, never 0.
        let registration_id = (u32::from_be_bytes(b) & 0x3fff).max(1);
        let _ = getrandom::getrandom(&mut b);
        // Signed pre-key IDs travel on 3 bytes.
        let signed_prekey_id = (u32::from_be_bytes(b) & 0x00ff_ffff).max(1);
        Device {
            fbid: fbid.to_string(),
            uuid: crate::instagram::uuid4(),
            wa_device_id: None,
            registration_id,
            identity_private: identity.private_key().serialize().to_vec(),
            signed_prekey_id,
            signed_prekey_private: spk.private_key.serialize().to_vec(),
            signed_prekey_signature: sig.to_vec(),
            noise_private: noise.private_key.serialize().to_vec(),
            next_prekey_id: 1,
            linked: false,
        }
    }

    fn pair(private: &[u8]) -> KeyPair {
        let p = PrivateKey::deserialize(private).expect("stored private key");
        KeyPair::new(p.public_key().expect("public key"), p)
    }
    pub fn identity(&self) -> IdentityKeyPair {
        IdentityKeyPair::from(Self::pair(&self.identity_private))
    }
    pub fn signed_prekey(&self) -> KeyPair {
        Self::pair(&self.signed_prekey_private)
    }
    pub fn noise(&self) -> KeyPair {
        Self::pair(&self.noise_private)
    }
}

/// Makes [path] readable and writable by this user only ([create]: creating it empty first).
fn owner_only(path: &Path, create: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if create && !path.exists() {
            let _ = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(path);
        }
        if path.exists() {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
    }
    #[cfg(not(unix))]
    let _ = (path, create);
}

/// The SQLite file behind one account.
pub struct Db {
    conn: Mutex<rusqlite::Connection>,
}

impl Db {
    pub fn open(dir: &Path, fbid: &str) -> anyhow::Result<Arc<Self>> {
        std::fs::create_dir_all(dir)?;
        let safe: String = fbid.chars().filter(|c| c.is_ascii_digit()).collect();
        let path = dir.join(format!("msgr-e2ee-{safe}.sqlite"));
        // Private keys and sessions: readable by this user only (SQLite gives its -wal and
        // -shm files the database file's mode).
        owner_only(&path, true);
        let conn = crate::at_rest::open_db(&path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS kv (ns TEXT NOT NULL, k TEXT NOT NULL, v BLOB NOT NULL, PRIMARY KEY (ns, k));",
        )?;
        for ext in ["sqlite-wal", "sqlite-shm"] {
            owner_only(&path.with_extension(ext), false);
        }
        Ok(Arc::new(Db { conn: Mutex::new(conn) }))
    }
    pub fn get(&self, ns: &str, k: &str) -> Option<Vec<u8>> {
        let c = self.conn.lock().unwrap();
        c.query_row("SELECT v FROM kv WHERE ns=?1 AND k=?2", params![ns, k], |r| r.get(0)).optional().ok().flatten()
    }
    pub fn put(&self, ns: &str, k: &str, v: &[u8]) {
        let c = self.conn.lock().unwrap();
        if let Err(e) = c.execute("INSERT OR REPLACE INTO kv (ns, k, v) VALUES (?1, ?2, ?3)", params![ns, k, v]) {
            log::warn!("msgr e2ee store: write failed: {e}");
        }
    }
    pub fn delete(&self, ns: &str, k: &str) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute("DELETE FROM kv WHERE ns=?1 AND k=?2", params![ns, k]);
    }
    /// When a contact's device last changed its identity key (ms), if it ever did.
    pub fn identity_changed_at(&self, address: &ProtocolAddress) -> Option<i64> {
        let rec = self.get("identity_change", &addr_key(address))?;
        Some(i64::from_be_bytes(rec.get(..8)?.try_into().ok()?))
    }
    /// Drops everything (after a logout).
    pub fn wipe(&self) {
        let c = self.conn.lock().unwrap();
        let _ = c.execute("DELETE FROM kv", []);
    }
    pub fn device(&self) -> Option<Device> {
        serde_json::from_slice(&self.get("device", "self")?).ok()
    }
    pub fn save_device(&self, d: &Device) {
        self.put("device", "self", &serde_json::to_vec(d).expect("device json"));
    }
    /// Generates `n` one-time pre-keys, stores them and returns `(id, public key)`.
    pub fn generate_prekeys(&self, dev: &mut Device, n: u32) -> Vec<(u32, [u8; 32])> {
        let mut r = rng();
        let mut out = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let id = dev.next_prekey_id;
            // Pre-key IDs travel on 3 bytes; wrap before 2^24.
            dev.next_prekey_id = if id >= 0x00ff_fffe { 1 } else { id + 1 };
            let kp = KeyPair::generate(&mut r);
            let rec = PreKeyRecord::new(PreKeyId::from(id), &kp);
            if let Ok(bytes) = rec.serialize() {
                self.put("prekey", &id.to_string(), &bytes);
            }
            out.push((id, *kp.public_key.public_key_bytes()));
        }
        self.save_device(dev);
        out
    }
}

fn addr_key(a: &ProtocolAddress) -> String {
    format!("{}.{}", a.name(), u32::from(a.device_id()))
}

/// The Signal stores over `Db`, plus our identity. Clones are views over the same file.
#[derive(Clone)]
pub struct SignalStore {
    pub db: Arc<Db>,
    identity: IdentityKeyPair,
    registration_id: u32,
    signed: SignedPreKeyRecord,
    signed_id: u32,
}

impl SignalStore {
    pub fn new(db: Arc<Db>, dev: &Device) -> Self {
        let signed = SignedPreKeyRecord::new(
            SignedPreKeyId::from(dev.signed_prekey_id),
            0u64,
            &dev.signed_prekey(),
            &dev.signed_prekey_signature,
        )
        .expect("stored signed pre-key");
        SignalStore { db, identity: dev.identity(), registration_id: dev.registration_id, signed, signed_id: dev.signed_prekey_id }
    }
}

#[async_trait]
impl IdentityKeyStore for SignalStore {
    async fn get_identity_key_pair(&self) -> SResult<IdentityKeyPair> {
        Ok(self.identity.clone())
    }
    async fn get_local_registration_id(&self) -> SResult<u32> {
        Ok(self.registration_id)
    }
    async fn save_identity(&mut self, address: &ProtocolAddress, identity: &IdentityKey) -> SResult<IdentityChange> {
        let k = addr_key(address);
        let new = identity.serialize();
        let changed = self.db.get("identity", &k).is_some_and(|old| old[..] != new[..]);
        if changed {
            // Kept, as Signal-protocol clients keep it ("safety number changed"): when, and
            // the key it replaced.
            log::info!("msgr e2ee: a contact's device has a new identity key");
            let mut rec = crate::inbox::now_ms().to_be_bytes().to_vec();
            rec.extend_from_slice(&self.db.get("identity", &k).unwrap_or_default());
            self.db.put("identity_change", &k, &rec);
        }
        self.db.put("identity", &k, &new);
        Ok(IdentityChange::from_changed(changed))
    }
    async fn is_trusted_identity(&self, _: &ProtocolAddress, _: &IdentityKey, _: Direction) -> SResult<bool> {
        // Trust on first use and on change, as Messenger's own clients do (a change is not
        // refused: it is recorded by save_identity, see identity_changed_at).
        Ok(true)
    }
    async fn get_identity(&self, address: &ProtocolAddress) -> SResult<Option<IdentityKey>> {
        Ok(self.db.get("identity", &addr_key(address)).and_then(|b| IdentityKey::decode(&b).ok()))
    }
}

#[async_trait]
impl PreKeyStore for SignalStore {
    async fn get_pre_key(&self, id: PreKeyId) -> SResult<PreKeyRecord> {
        let k = u32::from(id).to_string();
        let b = self.db.get("prekey", &k).ok_or(SignalProtocolError::InvalidPreKeyId)?;
        PreKeyRecord::deserialize(&b)
    }
    async fn save_pre_key(&mut self, id: PreKeyId, record: &PreKeyRecord) -> SResult<()> {
        self.db.put("prekey", &u32::from(id).to_string(), &record.serialize()?);
        Ok(())
    }
    async fn remove_pre_key(&mut self, id: PreKeyId) -> SResult<()> {
        self.db.delete("prekey", &u32::from(id).to_string());
        Ok(())
    }
}

#[async_trait]
impl SignedPreKeyStore for SignalStore {
    async fn get_signed_pre_key(&self, id: SignedPreKeyId) -> SResult<SignedPreKeyRecord> {
        if u32::from(id) == self.signed_id {
            Ok(self.signed.clone())
        } else {
            Err(SignalProtocolError::InvalidSignedPreKeyId)
        }
    }
    async fn save_signed_pre_key(&mut self, _: SignedPreKeyId, _: &SignedPreKeyRecord) -> SResult<()> {
        Ok(())
    }
}

#[async_trait]
impl SessionStore for SignalStore {
    async fn load_session(&self, address: &ProtocolAddress) -> SResult<Option<SessionRecord>> {
        match self.db.get("session", &addr_key(address)) {
            Some(b) => Ok(Some(SessionRecord::deserialize(&b)?)),
            None => Ok(None),
        }
    }
    async fn store_session(&mut self, address: &ProtocolAddress, record: SessionRecord) -> SResult<()> {
        self.db.put("session", &addr_key(address), &record.serialize()?);
        Ok(())
    }
}

#[async_trait]
impl SenderKeyStore for SignalStore {
    async fn store_sender_key(&mut self, name: &SenderKeyName, record: SenderKeyRecord) -> SResult<()> {
        self.db.put("senderkey", name.cache_key(), &record.serialize()?);
        Ok(())
    }
    async fn load_sender_key(&self, name: &SenderKeyName) -> SResult<Option<SenderKeyRecord>> {
        match self.db.get("senderkey", name.cache_key()) {
            Some(b) => Ok(Some(SenderKeyRecord::deserialize(&b)?)),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wacore::libsignal::protocol::{
        CiphertextMessage, PreKeyBundle, PreKeySignalMessage, UsePQRatchet, message_decrypt, message_encrypt,
        process_prekey_bundle,
    };

    #[test]
    fn the_store_is_private_and_identity_changes_are_kept() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async {
            let d = tmp("ident");
            let db = Db::open(&d, "7").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(d.join("msgr-e2ee-7.sqlite")).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o600);
            }
            let dev = Device::generate("7");
            db.save_device(&dev);
            let mut st = SignalStore::new(db.clone(), &dev);
            let addr = ProtocolAddress::new("9", 1u32.into());
            let (k1, k2) = (Device::generate("9").identity(), Device::generate("9").identity());
            assert!(matches!(st.save_identity(&addr, k1.identity_key()).await.unwrap(), IdentityChange::NewOrUnchanged));
            assert!(db.identity_changed_at(&addr).is_none());
            assert!(matches!(st.save_identity(&addr, k2.identity_key()).await.unwrap(), IdentityChange::ReplacedExisting));
            assert!(db.identity_changed_at(&addr).is_some_and(|t| t > 0));
            let _ = std::fs::remove_dir_all(&d);
        });
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("msgr-e2ee-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Two devices with our store: a pkmsg then a msg go through, and the state survives a reopen.
    #[test]
    fn signal_session_over_the_sqlite_store() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        rt.block_on(async {
            let (da, db_) = (tmp("a"), tmp("b"));
            let a_db = Db::open(&da, "1").unwrap();
            let b_db = Db::open(&db_, "2").unwrap();
            let mut a_dev = Device::generate("1");
            let mut b_dev = Device::generate("2");
            a_db.save_device(&a_dev);
            b_db.save_device(&b_dev);
            let b_pre = b_db.generate_prekeys(&mut b_dev, 3);
            let _ = a_db.generate_prekeys(&mut a_dev, 1);
            let mut a = SignalStore::new(a_db.clone(), &a_dev);
            let mut b = SignalStore::new(b_db.clone(), &b_dev);
            let b_addr = ProtocolAddress::new("2", 7u32.into());
            let a_addr = ProtocolAddress::new("1", 9u32.into());
            let spk = b_dev.signed_prekey();
            let bundle = PreKeyBundle::new(
                b_dev.registration_id,
                7u32.into(),
                Some((PreKeyId::from(b_pre[0].0), wacore::libsignal::protocol::PublicKey::from_djb_public_key_bytes(&b_pre[0].1).unwrap())),
                SignedPreKeyId::from(b_dev.signed_prekey_id),
                spk.public_key,
                b_dev.signed_prekey_signature.clone(),
                *b_dev.identity().identity_key(),
            )
            .unwrap();
            let mut r = rand::rng();
            let mut a_ids = a.clone();
            process_prekey_bundle(&b_addr, &mut a, &mut a_ids, &bundle, &mut r, UsePQRatchet::No).await.unwrap();
            let ct = message_encrypt(b"hello", &b_addr, &mut a, &mut a_ids).await.unwrap();
            let bytes = ct.serialize().to_vec();
            assert!(matches!(ct, CiphertextMessage::PreKeySignalMessage(_)));
            let msg = CiphertextMessage::PreKeySignalMessage(PreKeySignalMessage::try_from(&bytes[..]).unwrap());
            let (mut b_ids, mut b_pks, b_spk) = (b.clone(), b.clone(), b.clone());
            let out = message_decrypt(&msg, &a_addr, &mut b, &mut b_ids, &mut b_pks, &b_spk, &mut r, UsePQRatchet::No).await.unwrap();
            assert_eq!(out.plaintext, b"hello");
            // B answers; A decrypts with a store reopened from disk.
            let reply = message_encrypt(b"hi", &a_addr, &mut b, &mut b_ids).await.unwrap();
            let a_db2 = Db::open(&da, "1").unwrap();
            let a_dev2 = a_db2.device().unwrap();
            let mut a2 = SignalStore::new(a_db2.clone(), &a_dev2);
            let (mut a2_ids, mut a2_pks, a2_spk) = (a2.clone(), a2.clone(), a2.clone());
            let out = message_decrypt(&reply, &b_addr, &mut a2, &mut a2_ids, &mut a2_pks, &a2_spk, &mut r, UsePQRatchet::No).await.unwrap();
            assert_eq!(out.plaintext, b"hi");
        });
    }
}
