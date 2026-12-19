//! Full-text search over the messages and the transcripts of voice messages (SQLite FTS5).
//!
//! The index keeps its own copy of the searchable text (a regular FTS5 table, not an external
//! content one): the triggers below then only ever delete by rowid, and an index entry can
//! never disagree with the values FTS5 expects back, whatever wrote the event. Each index row
//! has the rowid of its event. The text of a message is its body for text messages, its
//! caption for media (a file's name for documents), and nothing for media without caption
//! (their "Photo", "Voice message" placeholders would match every one of them); the
//! transcript column holds the voice message's text once transcribed here.
//!
//! An event's rowid only changes with a VACUUM (the event table has a TEXT primary key):
//! [`rebuild`] fills the index again from scratch, and runs on its own when the index version
//! stored in the settings is not the current one.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::engine::{Engine, EngineError};

type R<T> = Result<T, EngineError>;

/// Grows when what is indexed changes: the index is then filled again on the next start.
const VERSION: &str = "1";

/// Placeholders the networks put as the body of media without caption.
const PLACEHOLDERS: &str = "'Photo','Video','Voice message','Audio','Sticker','File','Location','GIF','image','video','audio','sticker','document','ptv'";

/// The indexed text of the event row `e` (an alias or NEW).
fn text_of(e: &str) -> String {
    format!(
        "(CASE
            WHEN json_extract({e}.content, '$.msgtype') IN ('m.text', 'm.notice', 'm.emote') THEN COALESCE(json_extract({e}.content, '$.body'), '')
            WHEN json_type({e}.content, '$.caption') = 'text' THEN json_extract({e}.content, '$.caption')
            WHEN json_extract({e}.content, '$.msgtype') = 'm.file' THEN COALESCE(json_extract({e}.content, '$.body'), '')
            WHEN json_extract({e}.content, '$.body') IN ({PLACEHOLDERS}) THEN ''
            WHEN json_extract({e}.content, '$.body') = json_extract({e}.content, '$.filename') THEN ''
            ELSE COALESCE(json_extract({e}.content, '$.body'), '')
        END)"
    )
}

/// Whether the event row `e` is a message that can be searched.
fn searchable(e: &str) -> String {
    format!("({e}.state_key IS NULL AND {e}.type = 'm.room.message' AND {e}.redacted = 0)")
}

fn transcript_of(e: &str) -> String {
    format!("COALESCE((SELECT text FROM transcript WHERE event_id = {e}.event_id), '')")
}

/// Creates the index, its triggers and the transcripts' table (once), and fills the index
/// when it is new or out of date. Called when the inbox opens.
pub fn setup(db: &Connection) -> rusqlite::Result<()> {
    let (text_new, ok_new, tr_new) = (text_of("NEW"), searchable("NEW"), transcript_of("NEW"));
    let (text_e, ok_e) = (text_of("e"), searchable("e"));
    db.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS transcript (
            event_id TEXT PRIMARY KEY,
            text     TEXT NOT NULL,
            language TEXT NOT NULL DEFAULT '',
            ts       INTEGER NOT NULL
         );
         CREATE VIRTUAL TABLE IF NOT EXISTS msg_fts USING fts5(body, transcript, tokenize = 'unicode61 remove_diacritics 2', prefix = '2 3');
         CREATE TRIGGER IF NOT EXISTS msg_fts_insert AFTER INSERT ON event WHEN {ok_new} BEGIN
            INSERT INTO msg_fts (rowid, body, transcript) VALUES (NEW.rowid, {text_new}, {tr_new});
         END;
         CREATE TRIGGER IF NOT EXISTS msg_fts_delete AFTER DELETE ON event BEGIN
            DELETE FROM msg_fts WHERE rowid = OLD.rowid;
         END;
         CREATE TRIGGER IF NOT EXISTS msg_fts_update AFTER UPDATE OF content, redacted, type, state_key ON event BEGIN
            DELETE FROM msg_fts WHERE rowid = OLD.rowid;
            INSERT INTO msg_fts (rowid, body, transcript) SELECT NEW.rowid, {text_new}, {tr_new} WHERE {ok_new};
         END;
         CREATE TRIGGER IF NOT EXISTS msg_fts_transcript_insert AFTER INSERT ON transcript BEGIN
            DELETE FROM msg_fts WHERE rowid = (SELECT rowid FROM event WHERE event_id = NEW.event_id);
            INSERT INTO msg_fts (rowid, body, transcript) SELECT e.rowid, {text_e}, NEW.text FROM event e WHERE e.event_id = NEW.event_id AND {ok_e};
         END;
         CREATE TRIGGER IF NOT EXISTS msg_fts_transcript_update AFTER UPDATE ON transcript BEGIN
            DELETE FROM msg_fts WHERE rowid = (SELECT rowid FROM event WHERE event_id = NEW.event_id);
            INSERT INTO msg_fts (rowid, body, transcript) SELECT e.rowid, {text_e}, NEW.text FROM event e WHERE e.event_id = NEW.event_id AND {ok_e};
         END;
         CREATE TRIGGER IF NOT EXISTS msg_fts_transcript_delete AFTER DELETE ON transcript BEGIN
            DELETE FROM msg_fts WHERE rowid = (SELECT rowid FROM event WHERE event_id = OLD.event_id);
            INSERT INTO msg_fts (rowid, body, transcript) SELECT e.rowid, {text_e}, '' FROM event e WHERE e.event_id = OLD.event_id AND {ok_e};
         END;"
    ))?;
    let have: Option<String> = db.query_row("SELECT value FROM setting WHERE key = 'fts.version'", [], |r| r.get(0)).optional()?;
    if have.as_deref() != Some(VERSION) {
        rebuild(db)?;
    }
    Ok(())
}

/// Fills the index again from every message.
pub fn rebuild(db: &Connection) -> rusqlite::Result<()> {
    let (text_e, ok_e, tr_e) = (text_of("e"), searchable("e"), transcript_of("e"));
    db.execute_batch(&format!(
        "BEGIN;
         DELETE FROM msg_fts;
         INSERT INTO msg_fts (rowid, body, transcript) SELECT e.rowid, {text_e}, {tr_e} FROM event e WHERE {ok_e};
         INSERT INTO setting (key, value) VALUES ('fts.version', '{VERSION}') ON CONFLICT (key) DO UPDATE SET value = excluded.value;
         COMMIT;"
    ))
}

/// The user's words as an FTS5 query: each word must appear (as the start of a word, so the
/// results follow the typing), FTS5's own syntax taken as plain text. None when no word is
/// left that the tokenizer would keep (only emoji or punctuation).
pub fn fts_query(input: &str) -> Option<String> {
    let words: Vec<String> = input
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("\"{}\"*", w.replace('"', "\"\"")))
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

/// Marks around the matched words in a snippet (the app draws them as highlights).
pub const MARK_START: &str = "\u{2}";
pub const MARK_END: &str = "\u{3}";

/// A message found: (room, room name, network, event, ts, sender, body, snippet, matched in
/// the transcript).
pub struct Hit {
    pub room: String,
    pub room_name: String,
    pub network: String,
    pub event: String,
    pub ts: i64,
    pub sender: String,
    pub body: String,
    pub snippet: String,
    pub in_transcript: bool,
}

/// Messages matching `query` (FTS5 syntax, see [`fts_query`]), newest first; in one chat when
/// `room` is not empty, older than `before` when it is not 0.
pub fn find(db: &Connection, query: &str, room: &str, before: i64, limit: i64) -> rusqlite::Result<Vec<Hit>> {
    find_in(db, query, room, before, limit, ("", "", false))
}

pub fn find_in(db: &Connection, query: &str, room: &str, before: i64, limit: i64, scope: (&str, &str, bool)) -> rusqlite::Result<Vec<Hit>> {
    let (network, login, links) = scope;
    let mut st = db.prepare(
        "SELECT ev.room_id, r.name, r.network, ev.event_id, ev.ts, ev.sender, msg_fts.body,
                snippet(msg_fts, 0, ?2, ?3, '…', 16), snippet(msg_fts, 1, ?2, ?3, '…', 16)
         FROM msg_fts JOIN event ev ON ev.rowid = msg_fts.rowid JOIN room r ON r.room_id = ev.room_id
         WHERE msg_fts MATCH ?1 AND r.kind = 'chat' AND ev.redacted = 0
           AND (?4 = '' OR ev.room_id = ?4) AND (?5 = 0 OR ev.ts < ?5)
           AND ev.event_id NOT IN (SELECT event_id FROM hidden)
           AND (?7 = '' OR r.network = ?7) AND (?8 = '' OR r.login_id = ?8)
           AND (?9 = 0 OR msg_fts.body LIKE '%https://%' OR msg_fts.body LIKE '%http://%')
         ORDER BY ev.ts DESC LIMIT ?6",
    )?;
    let rows = st.query_map(params![query, MARK_START, MARK_END, room, before, limit, network, login, links], |r| {
        let body_snip: String = r.get::<_, Option<String>>(7)?.unwrap_or_default();
        let tr_snip: String = r.get::<_, Option<String>>(8)?.unwrap_or_default();
        let in_transcript = !body_snip.contains(MARK_START) && tr_snip.contains(MARK_START);
        Ok(Hit {
            room: r.get(0)?,
            room_name: r.get(1)?,
            network: r.get(2)?,
            event: r.get(3)?,
            ts: r.get(4)?,
            sender: r.get(5)?,
            body: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
            snippet: if in_transcript { tr_snip } else { body_snip },
            in_transcript,
        })
    })?;
    rows.collect()
}

/// The same search without the index, for what it does not keep as words (emoji alone,
/// punctuation): the body contains the text as it is typed.
pub fn find_plain(db: &Connection, text: &str, room: &str, before: i64, limit: i64) -> rusqlite::Result<Vec<Hit>> {
    find_plain_in(db, text, room, before, limit, ("", "", false))
}

pub fn find_plain_in(db: &Connection, text: &str, room: &str, before: i64, limit: i64, scope: (&str, &str, bool)) -> rusqlite::Result<Vec<Hit>> {
    let (network, login, links) = scope;
    let like = format!("%{}%", text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let mut st = db.prepare(
        "SELECT ev.room_id, r.name, r.network, ev.event_id, ev.ts, ev.sender, json_extract(ev.content, '$.body')
         FROM event ev JOIN room r ON r.room_id = ev.room_id
         WHERE r.kind = 'chat' AND ev.redacted = 0 AND ev.type = 'm.room.message' AND json_extract(ev.content, '$.body') LIKE ?1 ESCAPE '\\'
           AND (?2 = '' OR ev.room_id = ?2) AND (?3 = 0 OR ev.ts < ?3)
           AND ev.event_id NOT IN (SELECT event_id FROM hidden)
           AND (?5 = '' OR r.network = ?5) AND (?6 = '' OR r.login_id = ?6)
           AND (?7 = 0 OR json_extract(ev.content, '$.body') LIKE '%https://%' OR json_extract(ev.content, '$.body') LIKE '%http://%')
         ORDER BY ev.ts DESC LIMIT ?4",
    )?;
    let rows = st.query_map(params![like, room, before, limit, network, login, links], |r| {
        let body: String = r.get::<_, Option<String>>(6)?.unwrap_or_default();
        Ok(Hit {
            room: r.get(0)?,
            room_name: r.get(1)?,
            network: r.get(2)?,
            event: r.get(3)?,
            ts: r.get(4)?,
            sender: r.get(5)?,
            snippet: mark_plain(&body, text),
            body,
            in_transcript: false,
        })
    })?;
    rows.collect()
}

/// The body around the first place it holds `text` (case aside), with the marks.
fn mark_plain(body: &str, text: &str) -> String {
    let lower = body.to_lowercase();
    let Some(at) = (lower.len() == body.len()).then(|| lower.find(&text.to_lowercase())).flatten() else { return body.chars().take(120).collect() };
    let end = at + text.len();
    if !body.is_char_boundary(at) || !body.is_char_boundary(end) {
        return body.chars().take(120).collect();
    }
    let before: String = body[..at].chars().rev().take(40).collect::<Vec<_>>().into_iter().rev().collect();
    let after: String = body[end..].chars().take(80).collect();
    let cut_start = before.len() < at;
    let cut_end = after.len() < body.len() - end;
    format!(
        "{}{before}{MARK_START}{}{MARK_END}{after}{}",
        if cut_start { "…" } else { "" },
        &body[at..end],
        if cut_end { "…" } else { "" }
    )
}

#[uniffi::export]
impl Engine {
    /// Messages of one chat (`room_id`, "" for all) holding the words of `query`, newest first,
    /// older than `before_ts` (0: from the newest): `[{room_id, room_name, network, event_id,
    /// ts, sender_name, body, snippet, in_transcript}]`. In `snippet`, the words found are
    /// between U+0002 and U+0003.
    pub fn search_messages(&self, query: String, room_id: String, before_ts: i64, limit: i64) -> R<String> {
        let q = query.trim();
        if q.is_empty() {
            return Ok("[]".into());
        }
        let limit = if limit <= 0 { 50 } else { limit };
        self.private_guard(&room_id)?;
        let hits = {
            let db = self.inbox.db();
            match fts_query(q) {
                Some(f) => find(&db, &f, &room_id, before_ts, limit).or_else(|_| find_plain(&db, q, &room_id, before_ts, limit))?,
                None => find_plain(&db, q, &room_id, before_ts, limit)?,
            }
        };
        // Searching everywhere leaves the private space out (whatever the session).
        let out: Vec<Value> = hits.into_iter().filter(|h| !room_id.is_empty() || !self.inbox.private.has(&h.room)).map(|h| self.hit_json(h)).collect();
        Ok(Value::Array(out).to_string())
    }

    /// Keeps the text of a voice message (made on the phone): the search finds it, the
    /// notifications read it out. Empty `text` forgets it.
    pub fn set_transcript(&self, event_id: String, text: String, language: String) -> R<()> {
        set_transcript(&self.inbox.db(), &event_id, &text, &language)?;
        Ok(())
    }

    /// The text of a voice message, "" when it was never transcribed.
    pub fn transcript(&self, event_id: String) -> String {
        self.inbox
            .db()
            .query_row("SELECT text FROM transcript WHERE event_id = ?", [&event_id], |r| r.get(0))
            .optional()
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    /// The chat a message is in ("" when it isn't kept here).
    pub fn event_room(&self, event_id: String) -> String {
        self.inbox.db().query_row("SELECT room_id FROM event WHERE event_id = ?", [&event_id], |r| r.get(0)).optional().ok().flatten().unwrap_or_default()
    }

    /// Forgets every transcript.
    pub fn forget_transcripts(&self) -> R<()> {
        self.inbox.db().execute("DELETE FROM transcript", [])?;
        Ok(())
    }
}

impl Engine {
    pub(crate) fn hit_json(&self, h: Hit) -> Value {
        json!({
            "room_id": h.room, "room_name": h.room_name, "network": h.network, "event_id": h.event, "ts": h.ts,
            "sender_name": self.display_name(&h.room, &h.sender), "body": h.body, "snippet": h.snippet, "in_transcript": h.in_transcript,
        })
    }
}

pub fn set_transcript(db: &Connection, event: &str, text: &str, language: &str) -> rusqlite::Result<()> {
    if event.is_empty() {
        return Ok(());
    }
    if text.trim().is_empty() {
        db.execute("DELETE FROM transcript WHERE event_id = ?", [event])?;
    } else {
        db.execute(
            "INSERT INTO transcript (event_id, text, language, ts) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (event_id) DO UPDATE SET text = excluded.text, language = excluded.language, ts = excluded.ts",
            params![event, text.trim(), language, crate::inbox::now_ms()],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute("INSERT INTO room (room_id, network, name, created_ts) VALUES ('!r', 'telegram', 'Friends', 0)", []).unwrap();
        setup(&db).unwrap();
        db
    }

    fn add(db: &Connection, id: &str, content: Value, ts: i64) {
        db.execute("INSERT INTO event (event_id, room_id, sender, type, content, ts) VALUES (?, '!r', '@a', 'm.room.message', ?, ?)", params![id, content.to_string(), ts])
            .unwrap();
    }

    fn ids(db: &Connection, q: &str) -> Vec<String> {
        find(db, &fts_query(q).unwrap(), "", 0, 50).unwrap().into_iter().map(|h| h.event).collect()
    }

    #[test]
    fn filters_account_and_links_before_the_result_limit() {
        let db = db();
        db.execute("UPDATE room SET login_id='a'", []).unwrap();
        db.execute("INSERT INTO room (room_id, network, login_id, name, created_ts) VALUES ('!s', 'telegram', 'b', 'Friends', 0)", []).unwrap();
        add(&db, "$1", json!({"msgtype":"m.text", "body":"hello https://example.org"}), 1);
        add(&db, "$2", json!({"msgtype":"m.text", "body":"hello"}), 2);
        add(&db, "$3", json!({"msgtype":"m.text", "body":"hello https://example.org"}), 3);
        db.execute("UPDATE event SET room_id='!s' WHERE event_id='$3'", []).unwrap();
        let scope = ("telegram", "a", true);
        assert_eq!(find_in(&db, "hello", "", 0, 1, scope).unwrap()[0].event, "$1");
        assert_eq!(find_plain_in(&db, "hello", "", 0, 1, scope).unwrap()[0].event, "$1");
        assert!(find_in(&db, "hello", "", 0, 1, ("discord", "", false)).unwrap().is_empty());
    }

    #[test]
    fn finds_words_prefixes_and_accents() {
        let db = db();
        add(&db, "$1", json!({"msgtype": "m.text", "body": "On se voit à l'école demain"}), 1);
        add(&db, "$2", json!({"msgtype": "m.text", "body": "Rien à voir"}), 2);
        assert_eq!(ids(&db, "ecole"), vec!["$1"]);
        assert_eq!(ids(&db, "dem"), vec!["$1"]);
        assert_eq!(ids(&db, "voi"), vec!["$2", "$1"]);
        assert_eq!(ids(&db, "voit demain"), vec!["$1"]);
        // FTS5's syntax is taken as text.
        assert!(ids(&db, "\"OR NOT").is_empty());
        let h = &find(&db, &fts_query("école").unwrap(), "", 0, 5).unwrap()[0];
        assert!(h.snippet.contains("\u{2}école\u{3}"), "{}", h.snippet);
    }

    #[test]
    fn follows_edits_redactions_deletions_and_transcripts() {
        let db = db();
        add(&db, "$1", json!({"msgtype": "m.text", "body": "banana"}), 1);
        add(&db, "$v", json!({"msgtype": "m.audio", "body": "Voice message", "org.matrix.msc3245.voice": {}}), 2);
        add(&db, "$p", json!({"msgtype": "m.image", "body": "Photo"}), 3);
        add(&db, "$c", json!({"msgtype": "m.image", "body": "sunset at the beach", "caption": "sunset at the beach"}), 4);
        assert!(ids(&db, "voice").is_empty());
        assert!(ids(&db, "photo").is_empty());
        assert_eq!(ids(&db, "beach"), vec!["$c"]);
        db.execute("UPDATE event SET content = ? WHERE event_id = '$1'", [json!({"msgtype": "m.text", "body": "cherry"}).to_string()]).unwrap();
        assert!(ids(&db, "banana").is_empty());
        assert_eq!(ids(&db, "cherry"), vec!["$1"]);
        // A status change does not touch the index.
        db.execute("UPDATE event SET status = 'sent' WHERE event_id = '$1'", []).unwrap();
        assert_eq!(ids(&db, "cherry"), vec!["$1"]);
        set_transcript(&db, "$v", "meet me at the station", "en").unwrap();
        let h = &find(&db, &fts_query("station").unwrap(), "", 0, 5).unwrap()[0];
        assert!(h.in_transcript && h.event == "$v" && h.snippet.contains("\u{2}station\u{3}"));
        set_transcript(&db, "$v", "", "").unwrap();
        assert!(ids(&db, "station").is_empty());
        db.execute("UPDATE event SET redacted = 1, content = '{}' WHERE event_id = '$1'", []).unwrap();
        assert!(ids(&db, "cherry").is_empty());
        db.execute("DELETE FROM event WHERE event_id = '$c'", []).unwrap();
        assert!(ids(&db, "beach").is_empty());
        let n: i64 = db.query_row("SELECT COUNT(*) FROM msg_fts", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
    }

    #[test]
    fn rebuild_indexes_older_messages() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute("INSERT INTO room (room_id, network, name, created_ts) VALUES ('!r', 'telegram', 'Friends', 0)", []).unwrap();
        add(&db, "$old", json!({"msgtype": "m.text", "body": "written before the index"}), 1);
        setup(&db).unwrap();
        assert_eq!(ids(&db, "written"), vec!["$old"]);
        // Opened again: nothing is indexed twice.
        setup(&db).unwrap();
        let n: i64 = db.query_row("SELECT COUNT(*) FROM msg_fts", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn plain_search_for_emoji() {
        let db = db();
        add(&db, "$e", json!({"msgtype": "m.text", "body": "happy 🎉 day"}), 1);
        assert!(fts_query("🎉").is_none());
        let h = find_plain(&db, "🎉", "", 0, 5).unwrap();
        assert_eq!(h.len(), 1);
        assert!(h[0].snippet.contains("\u{2}🎉\u{3}"));
        // A message the user hid is found by neither search.
        db.execute("INSERT INTO hidden (event_id) VALUES ('$e')", []).unwrap();
        assert!(find_plain(&db, "🎉", "", 0, 5).unwrap().is_empty());
    }
}
