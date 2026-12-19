//! Encryption at rest of what the engine keeps on the device: its databases (SQLCipher) and the
//! networks' session files (XChaCha20-Poly1305), with one data key the app gives before the
//! engine opens (Android: a random key wrapped by the Keystore; the PC: the system keyring's).
//!
//! Without a key nothing changes (plain files, as before). With one, everything found in the
//! clear is converted once, at open, each file on its own and safely: an encrypted copy is
//! written beside it, checked, then renamed over it, so a stop at any point leaves the old file
//! or the new one, and the next start finishes the work. A file that is encrypted but can't be
//! opened (no key, another key) is never changed or removed: the engine refuses to open
//! ([LOCKED]) rather than look logged out.

mod sqlcipher;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use rusqlite::{Connection, OpenFlags};
use zeroize::Zeroizing;

/// The engine's answer when its data is encrypted and no key (or another key) was given.
pub const LOCKED: &str = "storage locked: the data on this device is encrypted and its key is not available";

/// The keys derived from the data key: SQLCipher's (as its raw-key text) and the files'.
pub struct Keys {
    /// `x'<64 hex digits>'`, as `PRAGMA key` takes a raw key.
    db: Zeroizing<String>,
    file: Zeroizing<[u8; 32]>,
}

impl Keys {
    pub fn derive(master: &[u8; 32]) -> Self {
        let hk = hkdf::Hkdf::<sha2::Sha256>::new(Some(b"mosaik at rest"), master);
        let mut db = Zeroizing::new([0u8; 32]);
        let mut file = Zeroizing::new([0u8; 32]);
        // 32 bytes are always a valid HKDF-SHA256 output length.
        let _ = hk.expand(b"sqlcipher v1", &mut db[..]);
        let _ = hk.expand(b"files v1", &mut file[..]);
        let mut text = Zeroizing::new(String::with_capacity(67));
        text.push_str("x'");
        for b in db.iter() {
            text.push(char::from(b"0123456789abcdef"[usize::from(b >> 4)]));
            text.push(char::from(b"0123456789abcdef"[usize::from(b & 15)]));
        }
        text.push('\'');
        Self { db: text, file }
    }
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keys(..)")
    }
}

static KEYS: RwLock<Option<Arc<Keys>>> = RwLock::new(None);

/// Sets the data key (32 bytes), once per process, before the engine opens. Another key later
/// is refused: what the first one encrypted would no longer open.
pub fn set_key(master: &[u8]) -> Result<(), String> {
    let master: Zeroizing<[u8; 32]> = Zeroizing::new(master.try_into().map_err(|_| "the data key must be 32 bytes".to_string())?);
    let keys = Keys::derive(&master);
    let _ = sqlcipher::linked();
    let mut slot = KEYS.write().unwrap_or_else(|e| e.into_inner());
    match &*slot {
        Some(k) if *k.file != *keys.file => Err("another data key is already in use".into()),
        Some(_) => Ok(()),
        None => {
            *slot = Some(Arc::new(keys));
            Ok(())
        }
    }
}

/// The keys of this process, if the app gave a data key.
pub fn keys() -> Option<Arc<Keys>> {
    KEYS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

// ---- Databases ----

const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";

#[derive(Debug, PartialEq, Eq)]
pub enum DbState {
    /// No file yet (or an empty one, with no write-ahead log).
    Missing,
    Plain,
    Encrypted,
}

fn len(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

pub fn db_state(path: &Path) -> std::io::Result<DbState> {
    let mut head = [0u8; 16];
    let n = match std::fs::File::open(path) {
        Ok(mut f) => read_up_to(&mut f, &mut head)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => return Err(e),
    };
    if n == 0 {
        // A new database may hold its first pages only in its log.
        return Ok(if len(&sidecar(path, "-wal")) > 0 { DbState::Plain } else { DbState::Missing });
    }
    Ok(if n == 16 && &head == SQLITE_HEADER { DbState::Plain } else { DbState::Encrypted })
}

fn read_up_to(f: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::io::Read as _;
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Keys a fresh connection, then checks the key opens the database (another key fails here,
/// before anything is read or written).
pub fn key_connection(conn: &Connection, keys: &Keys) -> rusqlite::Result<()> {
    let sql = Zeroizing::new(format!("PRAGMA key = \"{}\";", &*keys.db));
    conn.execute_batch(&sql)?;
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).map(|_| ())
}

fn locked() -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_AUTH), Some(LOCKED.to_string()))
}

/// Opens one of the engine's databases with this process's key (see [open_db_with]).
pub fn open_db(path: &Path) -> rusqlite::Result<Connection> {
    open_db_with(path, keys().as_deref())
}

/// Opens a database: encrypted with `keys` (converting a plain one first), or plain without
/// keys. An encrypted database without keys, or with others, is an error and is left as it is.
pub fn open_db_with(path: &Path, keys: Option<&Keys>) -> rusqlite::Result<Connection> {
    let state = db_state(path).map_err(|e| rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN), Some(e.to_string())))?;
    match (keys, state) {
        (None, DbState::Encrypted) => Err(locked()),
        (None, _) => Connection::open(path),
        (Some(keys), state) => {
            if state == DbState::Plain
                && let Err(e) = encrypt_db(path, keys)
            {
                // Left in the clear, tried again at the next start.
                log::warn!("at rest: {} stays unencrypted for now: {e}", file_name(path));
                return Connection::open(path);
            }
            let conn = Connection::open(path)?;
            key_connection(&conn, keys).map_err(|_| locked())?;
            Ok(conn)
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Each table's row count (SQLite's own tables and virtual tables aside: a virtual table's
/// rows are in its own tables, counted).
fn row_counts(conn: &Connection, schema: &str) -> rusqlite::Result<Vec<(String, i64)>> {
    let names: Vec<String> = {
        let mut st = conn.prepare(&format!(
            "SELECT name FROM {schema}.sqlite_master WHERE type='table' AND rootpage>0 AND name NOT LIKE 'sqlite_%' ORDER BY name"
        ))?;
        st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    names
        .into_iter()
        .map(|n| {
            let c: i64 = conn.query_row(&format!("SELECT count(*) FROM {schema}.{}", quote(&n)), [], |r| r.get(0))?;
            Ok((n, c))
        })
        .collect()
}

/// Converts a plain database into an encrypted one in place: `sqlcipher_export` into
/// "<name>.enc-tmp", checked (integrity, the same tables with the same row counts), synced,
/// then renamed over the plain file once its write-ahead log is folded in and gone. A stop
/// before the rename leaves the plain database whole (the copy is made again); after it, the
/// encrypted one.
pub fn encrypt_db(path: &Path, keys: &Keys) -> Result<(), String> {
    let tmp = sidecar(path, ".enc-tmp");
    let clean = || {
        for f in [tmp.clone(), sidecar(&tmp, "-journal"), sidecar(&tmp, "-wal"), sidecar(&tmp, "-shm")] {
            let _ = std::fs::remove_file(f);
        }
    };
    clean();
    let done = copy_encrypted(path, &tmp, keys);
    if done.is_err() {
        // A half copy would only take room (a full disk is a likely cause).
        clean();
    }
    done
}

fn copy_encrypted(path: &Path, tmp: &Path, keys: &Keys) -> Result<(), String> {
    let started = std::time::Instant::now();
    if !path.exists() {
        return Err("no database".into());
    }
    // CREATE: the attached copy takes the main connection's flags.
    let plain = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|e| e.to_string())?;
    plain.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| e.to_string())?;
    // Everything in the main file, the log emptied.
    let _ = plain.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    let version: i64 = plain.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    let tmp_text = tmp.to_str().ok_or("path is not UTF-8")?;
    plain
        .execute("ATTACH DATABASE ?1 AS enc KEY ?2", rusqlite::params![tmp_text, &*keys.db])
        .map_err(|e| format!("attach: {e}"))?;
    let exported = plain
        .query_row("SELECT sqlcipher_export('enc')", [], |_| Ok(()))
        .and_then(|_| plain.execute_batch(&format!("PRAGMA enc.user_version = {version};")));
    let before = row_counts(&plain, "main");
    let _ = plain.execute_batch("DETACH DATABASE enc");
    exported.map_err(|e| format!("export: {e}"))?;
    let before = before.map_err(|e| e.to_string())?;
    drop(plain);
    // The copy: opens with the key, whole, the same rows.
    {
        let enc = Connection::open_with_flags(tmp, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|e| e.to_string())?;
        key_connection(&enc, keys).map_err(|e| format!("copy unreadable: {e}"))?;
        let check: String = enc.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if check != "ok" {
            return Err(format!("copy damaged: {check}"));
        }
        if row_counts(&enc, "main").map_err(|e| e.to_string())? != before {
            return Err("copy differs".into());
        }
    }
    std::fs::File::open(tmp).and_then(|f| f.sync_all()).map_err(|e| e.to_string())?;
    // The plain database's log: folded in and deleted when its last connection closed. One
    // still holding pages would be read into the encrypted file: stop here, nothing replaced.
    let wal = sidecar(path, "-wal");
    if len(&wal) > 0 {
        return Err("its write-ahead log is still in use".into());
    }
    let _ = std::fs::remove_file(&wal);
    let _ = std::fs::remove_file(sidecar(path, "-shm"));
    std::fs::rename(tmp, path).map_err(|e| e.to_string())?;
    sync_dir(path);
    log::info!("at rest: {} encrypted ({} ms)", file_name(path), started.elapsed().as_millis());
    Ok(())
}

fn sync_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(dir) = path.parent().and_then(|d| std::fs::File::open(d).ok()) {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

// ---- Files ----

/// The start of a sealed file: then a 24-byte nonce, then XChaCha20-Poly1305's output.
const MAGIC: &[u8; 8] = b"MOSAIK\x00\x01";

pub fn is_sealed(data: &[u8]) -> bool {
    data.len() >= MAGIC.len() + 24 + 16 && data.starts_with(MAGIC)
}

pub fn seal(keys: &Keys, plain: &[u8]) -> std::io::Result<Vec<u8>> {
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    let mut nonce = [0u8; 24];
    getrandom::getrandom(&mut nonce).map_err(|e| std::io::Error::other(e.to_string()))?;
    let cipher = chacha20poly1305::XChaCha20Poly1305::new_from_slice(&keys.file[..]).map_err(|_| std::io::Error::other("key"))?;
    let ct = cipher.encrypt((&nonce).into(), Payload { msg: plain, aad: MAGIC }).map_err(|_| std::io::Error::other("seal"))?;
    let mut out = Vec::with_capacity(MAGIC.len() + nonce.len() + ct.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend(ct);
    Ok(out)
}

pub fn unseal(keys: &Keys, sealed: &[u8]) -> std::io::Result<Vec<u8>> {
    use chacha20poly1305::aead::{Aead, KeyInit, Payload};
    if !is_sealed(sealed) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a sealed file"));
    }
    let (nonce, ct) = sealed[MAGIC.len()..].split_at(24);
    let nonce: [u8; 24] = nonce.try_into().map_err(|_| std::io::Error::other("nonce"))?;
    let cipher = chacha20poly1305::XChaCha20Poly1305::new_from_slice(&keys.file[..]).map_err(|_| std::io::Error::other("key"))?;
    cipher
        .decrypt((&nonce).into(), Payload { msg: ct, aad: MAGIC })
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "sealed with another key, or damaged"))
}

/// Reads one of the engine's files with this process's key (see [read_file_with]).
pub fn read_file(path: &Path) -> std::io::Result<Vec<u8>> {
    read_file_with(path, keys().as_deref())
}

/// A file's content: opened if sealed, as it is if plain. A sealed file without keys is a
/// PermissionDenied error, with other keys InvalidData; callers keep such a file untouched.
pub fn read_file_with(path: &Path, keys: Option<&Keys>) -> std::io::Result<Vec<u8>> {
    let data = std::fs::read(path)?;
    if !is_sealed(&data) {
        return Ok(data);
    }
    match keys {
        Some(k) => unseal(k, &data),
        None => Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, LOCKED)),
    }
}

/// Writes one of the engine's files with this process's key (see [write_file_with]).
pub fn write_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    write_file_with(path, data, keys().as_deref())
}

/// Replaces a file at once (beside it, synced, renamed over it; this user only), sealed when
/// there are keys.
pub fn write_file_with(path: &Path, data: &[u8], keys: Option<&Keys>) -> std::io::Result<()> {
    let sealed;
    let data = match keys {
        Some(k) => {
            sealed = seal(k, data)?;
            &sealed[..]
        }
        None => data,
    };
    let tmp = sidecar(path, ".new");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(&tmp)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    sync_dir(path);
    Ok(())
}

// ---- The data folder ----

/// The databases the engine keeps in its folder (the networks' and its own).
fn is_database(name: &str) -> bool {
    name == "inbox.db"
        || name == "omnicore.db"
        || (name.starts_with("whatsapp") && name.ends_with(".db"))
        || (name.starts_with("signal") && name.ends_with(".sqlite"))
        || (name.starts_with("msgr-e2ee-") && name.ends_with(".sqlite"))
}

/// The networks' session files (and the copies kept aside when one couldn't be read).
fn is_session_file(name: &str) -> bool {
    !name.ends_with(".new") && ["telegram.session", "snapchat-session", "snapchat-fidelius"].iter().any(|p| name.starts_with(p))
}

fn entries(dir: &Path, pick: fn(&str) -> bool) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                .filter(|e| e.file_name().to_str().is_some_and(pick))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// Before the engine opens its folder. Without keys: an error ([LOCKED]) if anything there is
/// encrypted. With keys: the inbox must open with them (else [LOCKED], nothing touched), then
/// every plain database and session file is converted (one that can't be yet stays plain and
/// is tried again at the next start).
pub fn prepare_dir(dir: &Path, keys: Option<&Keys>) -> Result<(), String> {
    let dbs = entries(dir, is_database);
    let sessions = entries(dir, is_session_file);
    let Some(keys) = keys else {
        let encrypted_db = dbs.iter().any(|p| db_state(p).is_ok_and(|s| s == DbState::Encrypted));
        let sealed_file = sessions.iter().any(|p| std::fs::read(p).is_ok_and(|d| is_sealed(&d)));
        return if encrypted_db || sealed_file { Err(LOCKED.into()) } else { Ok(()) };
    };
    let inbox = dir.join("inbox.db");
    if db_state(&inbox).is_ok_and(|s| s == DbState::Encrypted) {
        let conn = Connection::open_with_flags(&inbox, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(|e| e.to_string())?;
        if key_connection(&conn, keys).is_err() {
            return Err(LOCKED.into());
        }
    }
    for p in sessions {
        match std::fs::read(&p) {
            Ok(d) if d.is_empty() || is_sealed(&d) => {}
            Ok(d) => {
                // Checked before it replaces the plain file.
                let done = seal(keys, &d).and_then(|s| {
                    if unseal(keys, &s)? == d { write_raw(&p, &s) } else { Err(std::io::Error::other("seal check")) }
                });
                if let Err(e) = done {
                    log::warn!("at rest: {} stays unencrypted for now: {e}", file_name(&p));
                }
            }
            Err(e) => log::warn!("at rest: {} unreadable: {:?}", file_name(&p), e.kind()),
        }
    }
    for p in dbs {
        if db_state(&p).is_ok_and(|s| s == DbState::Plain)
            && let Err(e) = encrypt_db(&p, keys)
        {
            log::warn!("at rest: {} stays unencrypted for now: {e}", file_name(&p));
        }
    }
    Ok(())
}

fn write_raw(path: &Path, data: &[u8]) -> std::io::Result<()> {
    write_file_with(path, data, None)
}

// ---- WhatsApp's store ----

/// Gives a WhatsApp store's connection its key. The wait for a busy database is set before the
/// first read: the pool renews its connections every 30 minutes, and one opened while another
/// closes the write-ahead log was refused at once ("database is locked").
fn key_whatsapp_connection(conn: &mut diesel::SqliteConnection, keys: &Keys) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use diesel::RunQueryDsl as _;
    let sql = Zeroizing::new(format!("PRAGMA key = \"{}\";", &*keys.db));
    diesel::sql_query(sql.as_str()).execute(conn)?;
    diesel::sql_query("PRAGMA busy_timeout = 5000;").execute(conn)?;
    diesel::sql_query("SELECT count(*) FROM sqlite_master;").execute(conn)?;
    Ok(())
}

/// Opens a WhatsApp store (whatsapp-rust's, over diesel) keyed like the other databases: a
/// plain one is converted first, each pooled connection gets the key before anything else.
pub async fn whatsapp_store(path: &Path) -> Result<whatsapp_rust::store::SqliteStore, String> {
    whatsapp_store_with(path, keys()).await
}

pub async fn whatsapp_store_with(path: &Path, keys: Option<Arc<Keys>>) -> Result<whatsapp_rust::store::SqliteStore, String> {
    use whatsapp_rust::store::{SqliteDatabase, SqliteDatabaseConfig};
    let url = path.to_string_lossy().into_owned();
    let mut config = SqliteDatabaseConfig::default();
    match keys {
        None => {
            if db_state(path).is_ok_and(|s| s == DbState::Encrypted) {
                return Err(LOCKED.into());
            }
        }
        Some(keys) => {
            if db_state(path).is_ok_and(|s| s == DbState::Plain) {
                let p = path.to_path_buf();
                let k = keys.clone();
                let done = tokio::task::spawn_blocking(move || encrypt_db(&p, &k)).await.map_err(|e| e.to_string())?;
                if let Err(e) = done {
                    log::warn!("at rest: {} stays unencrypted for now: {e}", file_name(path));
                    return SqliteDatabase::open(&url, config).await.map(|d| d.store(1)).map_err(|e| e.to_string());
                }
            }
            config = config.with_connection_init(move |conn| key_whatsapp_connection(conn, &keys));
        }
    }
    SqliteDatabase::open(&url, config).await.map(|d| d.store(1)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
