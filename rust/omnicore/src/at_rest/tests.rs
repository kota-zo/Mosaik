use super::*;

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("omni-at-rest-{tag}-{}-{}", std::process::id(), crate::engine::session_id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn keys(b: u8) -> Keys {
    Keys::derive(&[b; 32])
}

/// A plain database in WAL mode with an FTS5 index, a trigger and rows still in its log.
fn plain_db(path: &Path, rows: usize) {
    let c = Connection::open(path).unwrap();
    c.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA user_version=7;
         CREATE TABLE msg (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL);
         CREATE TABLE log (n INTEGER);
         CREATE TRIGGER msg_log AFTER INSERT ON msg BEGIN INSERT INTO log VALUES (NEW.id); END;
         CREATE VIRTUAL TABLE msg_fts USING fts5(body, content='msg', content_rowid='id');
         CREATE TRIGGER msg_fts_ai AFTER INSERT ON msg BEGIN INSERT INTO msg_fts(rowid, body) VALUES (NEW.id, NEW.body); END;",
    )
    .unwrap();
    c.execute_batch("PRAGMA wal_autocheckpoint=0;").unwrap();
    for i in 0..rows {
        c.execute("INSERT INTO msg (body) VALUES (?1)", [format!("secret message number {i}")]).unwrap();
    }
    // As left by an app killed mid-way: rows still only in the -wal file, no connection open.
    let staged = sidecar(path, ".staged");
    for ext in ["", "-wal"] {
        std::fs::copy(sidecar(path, ext), sidecar(&staged, ext)).unwrap();
    }
    drop(c);
    for ext in ["", "-wal"] {
        std::fs::rename(sidecar(&staged, ext), sidecar(path, ext)).unwrap();
    }
    let _ = std::fs::remove_file(sidecar(path, "-shm"));
    assert!(len(&sidecar(path, "-wal")) > 0, "rows left in the log");
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_type().unwrap().is_file())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).unwrap()))
        .collect();
    v.sort();
    v
}

#[test]
fn keys_are_derived_apart() {
    let (a, b) = (keys(1), keys(1));
    assert_eq!(*a.db, *b.db);
    assert_eq!(*a.file, *b.file);
    assert_ne!(*keys(2).file, *a.file);
    assert!(a.db.starts_with("x'") && a.db.ends_with('\'') && a.db.len() == 67);
    // Neither subkey is the data key itself.
    assert_ne!(&a.file[..], &[1u8; 32][..]);
    assert_eq!(format!("{a:?}"), "Keys(..)");
}

#[test]
fn sealed_files_open_with_their_key_only() {
    let k = keys(1);
    let s = seal(&k, b"{\"cookies\":\"abc\"}").unwrap();
    assert!(is_sealed(&s) && !contains(&s, b"cookies"));
    assert_eq!(unseal(&k, &s).unwrap(), b"{\"cookies\":\"abc\"}");
    assert_ne!(seal(&k, b"x").unwrap(), seal(&k, b"x").unwrap(), "a new nonce each time");
    assert_eq!(unseal(&keys(2), &s).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    let mut bad = s.clone();
    *bad.last_mut().unwrap() ^= 1;
    assert!(unseal(&k, &bad).is_err());
    assert!(!is_sealed(b"{\"plain\":1}"));
}

#[test]
fn files_read_plain_or_sealed() {
    let d = temp_dir("files");
    let p = d.join("telegram.session.json");
    let k = keys(1);
    // Plain (no key, as before), readable with or without a key.
    write_file_with(&p, b"{\"auth\":\"key\"}", None).unwrap();
    assert_eq!(read_file_with(&p, None).unwrap(), b"{\"auth\":\"key\"}");
    assert_eq!(read_file_with(&p, Some(&k)).unwrap(), b"{\"auth\":\"key\"}");
    // Sealed: nothing of it on disk in the clear, no temporary file left.
    write_file_with(&p, b"{\"auth\":\"key\"}", Some(&k)).unwrap();
    let raw = std::fs::read(&p).unwrap();
    assert!(is_sealed(&raw) && !contains(&raw, b"auth"));
    assert!(!sidecar(&p, ".new").exists());
    assert_eq!(read_file_with(&p, Some(&k)).unwrap(), b"{\"auth\":\"key\"}");
    // Without the key or with another one: an error, the file as it was.
    assert_eq!(read_file_with(&p, None).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
    assert_eq!(read_file_with(&p, Some(&keys(2))).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(std::fs::read(&p).unwrap(), raw);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn plain_database_is_converted_and_keeps_everything() {
    let d = temp_dir("convert");
    let p = d.join("inbox.db");
    plain_db(&p, 500);
    assert_eq!(db_state(&p).unwrap(), DbState::Plain);
    let k = keys(1);
    let c = open_db_with(&p, Some(&k)).unwrap();
    assert_eq!(db_state(&p).unwrap(), DbState::Encrypted);
    let raw = std::fs::read(&p).unwrap();
    assert!(!contains(&raw, b"secret message") && !raw.starts_with(SQLITE_HEADER));
    assert!(!sidecar(&p, ".enc-tmp").exists());
    let n: i64 = c.query_row("SELECT count(*) FROM msg", [], |r| r.get(0)).unwrap();
    let logged: i64 = c.query_row("SELECT count(*) FROM log", [], |r| r.get(0)).unwrap();
    let found: i64 = c.query_row("SELECT count(*) FROM msg_fts WHERE msg_fts MATCH 'number'", [], |r| r.get(0)).unwrap();
    let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
    assert_eq!((n, logged, found, version), (500, 500, 500, 7));
    // Still a working database: the triggers, the index and AUTOINCREMENT carry on.
    c.execute_batch("PRAGMA journal_mode=WAL;").unwrap();
    c.execute("INSERT INTO msg (body) VALUES ('one more')", []).unwrap();
    let id: i64 = c.query_row("SELECT id FROM msg WHERE body='one more'", [], |r| r.get(0)).unwrap();
    assert_eq!(id, 501);
    let found: i64 = c.query_row("SELECT count(*) FROM msg_fts WHERE msg_fts MATCH 'more'", [], |r| r.get(0)).unwrap();
    assert_eq!(found, 1);
    drop(c);
    let c = open_db_with(&p, Some(&k)).unwrap();
    let n: i64 = c.query_row("SELECT count(*) FROM msg", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 501);
    drop(c);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn wrong_or_missing_key_never_touches_the_database() {
    let d = temp_dir("wrongkey");
    let p = d.join("signal.sqlite");
    plain_db(&p, 20);
    drop(open_db_with(&p, Some(&keys(1))).unwrap());
    let before = snapshot(&d);
    let e = open_db_with(&p, None).unwrap_err().to_string();
    assert!(e.contains(LOCKED), "{e}");
    let e = open_db_with(&p, Some(&keys(2))).unwrap_err().to_string();
    assert!(e.contains(LOCKED), "{e}");
    assert_eq!(snapshot(&d), before, "nothing changed or removed");
    let c = open_db_with(&p, Some(&keys(1))).unwrap();
    let n: i64 = c.query_row("SELECT count(*) FROM msg", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 20);
    drop(c);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn interrupted_conversion_starts_again() {
    let d = temp_dir("resume");
    let p = d.join("whatsapp.db");
    plain_db(&p, 50);
    let k = keys(1);
    // A copy cut short (the app killed while writing it): garbage beside the plain file.
    std::fs::write(sidecar(&p, ".enc-tmp"), b"half a database").unwrap();
    std::fs::write(sidecar(&p, ".enc-tmp-journal"), b"x").unwrap();
    // Meanwhile the plain database still opens as before (no key: an older app, a failed key).
    let c = open_db_with(&p, None).unwrap();
    let n: i64 = c.query_row("SELECT count(*) FROM msg", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 50);
    drop(c);
    let c = open_db_with(&p, Some(&k)).unwrap();
    let n: i64 = c.query_row("SELECT count(*) FROM msg", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 50);
    assert!(!sidecar(&p, ".enc-tmp").exists() && !sidecar(&p, ".enc-tmp-journal").exists());
    // Already encrypted: opening again converts nothing.
    let raw = std::fs::read(&p).unwrap();
    drop(c);
    drop(open_db_with(&p, Some(&k)).unwrap());
    assert_eq!(std::fs::read(&p).unwrap()[..16], raw[..16], "same salt: the same file");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn conversion_that_fails_leaves_the_plain_database() {
    let d = temp_dir("fails");
    let p = d.join("inbox.db");
    plain_db(&p, 10);
    // The copy's place is taken by a folder: the export can't write it.
    std::fs::create_dir_all(sidecar(&p, ".enc-tmp")).unwrap();
    assert!(encrypt_db(&p, &keys(1)).is_err());
    assert_eq!(db_state(&p).unwrap(), DbState::Plain);
    // open_db still opens it (in the clear) and tries again next time.
    let c = open_db_with(&p, Some(&keys(1))).unwrap();
    let n: i64 = c.query_row("SELECT count(*) FROM msg", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 10);
    drop(c);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn new_database_is_encrypted_from_the_start() {
    let d = temp_dir("new");
    let p = d.join("msgr-e2ee-1.sqlite");
    assert_eq!(db_state(&p).unwrap(), DbState::Missing);
    let c = open_db_with(&p, Some(&keys(1))).unwrap();
    c.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE kv (k TEXT, v BLOB); INSERT INTO kv VALUES ('identity', x'0102');").unwrap();
    drop(c);
    assert_eq!(db_state(&p).unwrap(), DbState::Encrypted);
    assert!(open_db_with(&p, None).is_err());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn data_folder_is_converted_once_and_refused_without_its_key() {
    let d = temp_dir("dir");
    // The real inbox, with a message.
    {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let inbox = crate::inbox::Inbox::open(&d, Arc::new(Quiet)).unwrap();
        inbox.set_setting("ig.cookies", "sessionid=very-secret");
        inbox.db().execute("INSERT INTO room (room_id, network, name) VALUES ('!r:omni.local', 'whatsapp', 'Alice')", []).ok();
    }
    plain_db(&d.join("signal.sqlite"), 5);
    plain_db(&d.join("whatsapp-2.db"), 5);
    std::fs::write(d.join("telegram.session.json"), b"{\"home_dc\":2,\"auth\":\"tg-secret\"}").unwrap();
    std::fs::write(d.join("snapchat-session.json"), b"{\"id\":\"a\",\"cookies\":\"snap-secret\"}").unwrap();
    std::fs::write(d.join("snapchat-fidelius-2.json"), b"{\"secret_b64\":\"fid-secret\"}").unwrap();
    std::fs::write(d.join("premium.json"), b"{}").unwrap();
    // Nothing encrypted yet: no key needed.
    prepare_dir(&d, None).unwrap();
    // A wrong key on a plain folder converts with it (it is the first key): fine. Here the
    // right one.
    let k = keys(1);
    encrypt_db(&d.join("inbox.db"), &k).unwrap();
    prepare_dir(&d, Some(&k)).unwrap();
    for f in ["inbox.db", "signal.sqlite", "whatsapp-2.db"] {
        assert_eq!(db_state(&d.join(f)).unwrap(), DbState::Encrypted, "{f}");
    }
    for (f, secret) in [("telegram.session.json", "tg-secret"), ("snapchat-session.json", "snap-secret"), ("snapchat-fidelius-2.json", "fid-secret")] {
        let raw = std::fs::read(d.join(f)).unwrap();
        assert!(is_sealed(&raw) && !contains(&raw, secret.as_bytes()), "{f}");
        assert!(contains(&read_file_with(&d.join(f), Some(&k)).unwrap(), secret.as_bytes()));
    }
    assert_eq!(std::fs::read(d.join("premium.json")).unwrap(), b"{}", "not a session file");
    for (name, data) in snapshot(&d) {
        assert!(!contains(&data, b"very-secret") && !contains(&data, b"Alice"), "{name} in the clear");
    }
    // Without the key, or with another: refused, nothing changed.
    let before = snapshot(&d);
    assert_eq!(prepare_dir(&d, None).unwrap_err(), LOCKED);
    assert_eq!(prepare_dir(&d, Some(&keys(2))).unwrap_err(), LOCKED);
    assert_eq!(snapshot(&d), before);
    // Again with the key: nothing to do, everything opens.
    prepare_dir(&d, Some(&k)).unwrap();
    let c = open_db_with(&d.join("inbox.db"), Some(&k)).unwrap();
    let cookies: String = c.query_row("SELECT value FROM setting WHERE key='ig.cookies'", [], |r| r.get(0)).unwrap();
    assert_eq!(cookies, "sessionid=very-secret");
    drop(c);
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn whatsapp_store_is_converted_and_keyed() {
    use wacore::store::traits::{DeviceStore as _, SignalStore as _};
    let d = temp_dir("wa");
    let p = d.join("whatsapp.db");
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
    rt.block_on(async {
        let s = whatsapp_store_with(&p, None).await.unwrap();
        s.put_identity("alice@s.whatsapp.net", [7u8; 32]).await.unwrap();
        drop(s);
    });
    assert_eq!(db_state(&p).unwrap(), DbState::Plain);
    let k = Arc::new(keys(1));
    encrypt_db(&p, &k).unwrap();
    rt.block_on(async {
        let s = whatsapp_store_with(&p, Some(k.clone())).await.unwrap();
        assert_eq!(s.load_identity("alice@s.whatsapp.net").await.unwrap(), Some([7u8; 32]));
        assert!(!s.exists().await.unwrap());
        drop(s);
    });
    assert_eq!(db_state(&p).unwrap(), DbState::Encrypted);
    rt.block_on(async {
        assert_eq!(whatsapp_store_with(&p, None).await.err().as_deref(), Some(LOCKED));
        let s = whatsapp_store_with(&p, Some(k)).await.unwrap();
        assert_eq!(s.load_identity("alice@s.whatsapp.net").await.unwrap(), Some([7u8; 32]));
    });
    drop(rt);
    let _ = std::fs::remove_dir_all(d);
}

/// A WhatsApp connection opened while another holds the database waits for it, instead of
/// failing with "database is locked".
#[test]
fn a_whatsapp_connection_waits_for_a_busy_database() {
    use diesel::Connection as _;
    let d = temp_dir("busy");
    let p = d.join("whatsapp.sqlite");
    let c = open_db_with(&p, Some(&keys(3))).unwrap();
    c.execute_batch("CREATE TABLE t (n INTEGER); BEGIN EXCLUSIVE; INSERT INTO t VALUES (1);").unwrap();
    let held = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        c.execute_batch("COMMIT;").unwrap();
    });
    let mut conn = diesel::SqliteConnection::establish(&p.to_string_lossy()).unwrap();
    let r = key_whatsapp_connection(&mut conn, &keys(3));
    held.join().unwrap();
    assert!(r.is_ok(), "{:?}", r.err());
    drop(conn);
    let _ = std::fs::remove_dir_all(d);
}
