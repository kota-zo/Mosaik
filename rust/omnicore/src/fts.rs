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
const VERSION: &str = "2";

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

/// Whether the event row `e` is a message that can be searched. Content that is not valid JSON
/// (written by an old version) is left out of the index instead of making its JSON functions
/// fail, which would refuse the write of the event itself or stop a rebuild halfway.
fn searchable(e: &str) -> String {
    format!("({e}.state_key IS NULL AND {e}.type = 'm.room.message' AND {e}.redacted = 0 AND json_valid({e}.content))")
}

fn transcript_of(e: &str) -> String {
    format!("COALESCE((SELECT text FROM transcript WHERE event_id = {e}.event_id), '')")
}

/// Creates the index, its triggers and the transcripts' table (once), and fills the index
/// when it is new or out of date. Called when the inbox opens.
pub fn setup(db: &Connection) -> rusqlite::Result<()> {
    let (text_new, ok_new, tr_new) = (text_of("NEW"), searchable("NEW"), transcript_of("NEW"));
    let (text_e, ok_e) = (text_of("e"), searchable("e"));
    let have: Option<String> = db.query_row("SELECT value FROM setting WHERE key = 'fts.version'", [], |r| r.get(0)).optional()?;
    if have.as_deref() != Some(VERSION) {
        // The triggers of an older version: made again below with the current definitions.
        db.execute_batch(
            "DROP TRIGGER IF EXISTS msg_fts_insert; DROP TRIGGER IF EXISTS msg_fts_delete; DROP TRIGGER IF EXISTS msg_fts_update;
             DROP TRIGGER IF EXISTS msg_fts_transcript_insert; DROP TRIGGER IF EXISTS msg_fts_transcript_update; DROP TRIGGER IF EXISTS msg_fts_transcript_delete;",
        )?;
    }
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
    if have.as_deref() != Some(VERSION) {
        rebuild(db)?;
    }
    Ok(())
}

/// Fills the index again from every message, in one transaction: a failure rolls it back (the
/// connection is never left inside an open transaction that would make the next write fail).
pub fn rebuild(db: &Connection) -> rusqlite::Result<()> {
    let (text_e, ok_e, tr_e) = (text_of("e"), searchable("e"), transcript_of("e"));
    let tx = db.unchecked_transaction()?;
    tx.execute_batch(&format!(
        "DELETE FROM msg_fts;
         INSERT INTO msg_fts (rowid, body, transcript) SELECT e.rowid, {text_e}, {tr_e} FROM event e WHERE {ok_e};
         INSERT INTO setting (key, value) VALUES ('fts.version', '{VERSION}') ON CONFLICT (key) DO UPDATE SET value = excluded.value;"
    ))?;
    tx.commit()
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

/// Where a page of results starts: after the message (`ts`, `event_id`) last shown, in the
/// order of the results (newest first, then the greater event ID first). `ts` 0: from the
/// newest. An empty `event_id` is the older cursor (only older than `ts`), kept for the callers
/// that still pass a time alone.
pub type Cursor<'a> = (i64, &'a str);

/// Messages matching `query` (FTS5 syntax, see [`fts_query`]), newest first; in one chat when
/// `room` is not empty, older than `before` when it is not 0.
pub fn find(db: &Connection, query: &str, room: &str, before: i64, limit: i64) -> rusqlite::Result<Vec<Hit>> {
    find_in(db, query, room, (before, ""), limit, ("", "", false))
}

pub fn find_in(db: &Connection, query: &str, room: &str, cursor: Cursor, limit: i64, scope: (&str, &str, bool)) -> rusqlite::Result<Vec<Hit>> {
    let (network, login, links) = scope;
    let (before, before_event) = cursor;
    let mut st = db.prepare(
        "SELECT ev.room_id, r.name, r.network, ev.event_id, ev.ts, ev.sender, msg_fts.body,
                snippet(msg_fts, 0, ?2, ?3, '…', 16), snippet(msg_fts, 1, ?2, ?3, '…', 16)
         FROM msg_fts JOIN event ev ON ev.rowid = msg_fts.rowid JOIN room r ON r.room_id = ev.room_id
         WHERE msg_fts MATCH ?1 AND r.kind = 'chat' AND ev.redacted = 0
           AND (?4 = '' OR ev.room_id = ?4) AND (?5 = 0 OR ev.ts < ?5 OR (?10 <> '' AND ev.ts = ?5 AND ev.event_id < ?10))
           AND ev.event_id NOT IN (SELECT event_id FROM hidden)
           AND (?7 = '' OR r.network = ?7) AND (?8 = '' OR r.login_id = ?8)
           AND (?9 = 0 OR msg_fts.body LIKE '%https://%' OR msg_fts.body LIKE '%http://%')
         ORDER BY ev.ts DESC, ev.event_id DESC LIMIT ?6",
    )?;
    let rows = st.query_map(params![query, MARK_START, MARK_END, room, before, limit, network, login, links, before_event], |r| {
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
    find_plain_in(db, text, room, (before, ""), limit, ("", "", false))
}

pub fn find_plain_in(db: &Connection, text: &str, room: &str, cursor: Cursor, limit: i64, scope: (&str, &str, bool)) -> rusqlite::Result<Vec<Hit>> {
    let (network, login, links) = scope;
    let (before, before_event) = cursor;
    let like = format!("%{}%", text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let mut st = db.prepare(
        "SELECT ev.room_id, r.name, r.network, ev.event_id, ev.ts, ev.sender, json_extract(ev.content, '$.body')
         FROM event ev JOIN room r ON r.room_id = ev.room_id
         WHERE r.kind = 'chat' AND ev.redacted = 0 AND ev.type = 'm.room.message' AND json_valid(ev.content) AND json_extract(ev.content, '$.body') LIKE ?1 ESCAPE '\\'
           AND (?2 = '' OR ev.room_id = ?2) AND (?3 = 0 OR ev.ts < ?3 OR (?8 <> '' AND ev.ts = ?3 AND ev.event_id < ?8))
           AND ev.event_id NOT IN (SELECT event_id FROM hidden)
           AND (?5 = '' OR r.network = ?5) AND (?6 = '' OR r.login_id = ?6)
           AND (?7 = 0 OR json_extract(ev.content, '$.body') LIKE '%https://%' OR json_extract(ev.content, '$.body') LIKE '%http://%')
         ORDER BY ev.ts DESC, ev.event_id DESC LIMIT ?4",
    )?;
    let rows = st.query_map(params![like, room, before, limit, network, login, links, before_event], |r| {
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

/// Up to `limit` hits from `cursor` on, read through `page` (one page from a cursor), leaving out
/// those `skip` refuses. Pages are read on until the limit is filled or the messages run out,
/// so what is left out (the private space) never shortens a page nor hides older results.
pub fn collect(mut page: impl FnMut(Cursor, i64) -> rusqlite::Result<Vec<Hit>>, cursor: Cursor, limit: i64, skip: impl Fn(&Hit) -> bool) -> rusqlite::Result<Vec<Hit>> {
    let mut out = vec![];
    let (mut ts, mut event) = (cursor.0, cursor.1.to_string());
    // Bounded: a search never reads the whole history page after page.
    for _ in 0..50 {
        let got = page((ts, &event), limit)?;
        let full = got.len() as i64 >= limit;
        for h in got {
            ts = h.ts;
            event = h.event.clone();
            if !skip(&h) {
                out.push(h);
                if out.len() as i64 >= limit {
                    return Ok(out);
                }
            }
        }
        // ts 0 is "from the newest": no cursor to go on from.
        if !full || ts <= 0 {
            break;
        }
    }
    Ok(out)
}

/// One search through the index (`fts`, see [`fts_query`]) or, without it or when the index
/// refuses the query, through the plain text, from `cursor`, with the private space left out
/// when `room` is empty.
pub(crate) fn search(db: &Connection, private: &crate::private_space::PrivateState, q: &str, room: &str, cursor: Cursor, limit: i64, scope: (&str, &str, bool)) -> rusqlite::Result<Vec<Hit>> {
    let fts = fts_query(q);
    let mut plain = fts.is_none();
    let page = |c: Cursor, n: i64| {
        if !plain {
            match find_in(db, fts.as_deref().unwrap_or_default(), room, c, n, scope) {
                Ok(h) => return Ok(h),
                Err(_) => plain = true,
            }
        }
        find_plain_in(db, q, room, c, n, scope)
    };
    collect(page, cursor, limit, |h| room.is_empty() && private.has(&h.room))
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
        self.search_messages_from(query, room_id, before_ts, String::new(), limit)
    }

    /// [`Engine::search_messages`] from the last result shown (`before_ts`, `before_event_id`:
    /// its `ts` and `event_id`): messages sharing that time are neither skipped nor repeated.
    /// An empty `before_event_id` is the older cursor (older than `before_ts` only).
    pub fn search_messages_from(&self, query: String, room_id: String, before_ts: i64, before_event_id: String, limit: i64) -> R<String> {
        let q = query.trim();
        if q.is_empty() {
            return Ok("[]".into());
        }
        let limit = if limit <= 0 { 50 } else { limit };
        self.private_guard(&room_id)?;
        // Searching everywhere leaves the private space out (whatever the session), before the
        // limit: the page is filled with the other results.
        let hits = search(&self.inbox.db(), &self.inbox.private, q, &room_id, (before_ts, &before_event_id), limit, ("", "", false))?;
        let out: Vec<Value> = hits.into_iter().map(|h| self.hit_json(h)).collect();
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
        assert_eq!(find_in(&db, "hello", "", (0, ""), 1, scope).unwrap()[0].event, "$1");
        assert_eq!(find_plain_in(&db, "hello", "", (0, ""), 1, scope).unwrap()[0].event, "$1");
        assert!(find_in(&db, "hello", "", (0, ""), 1, ("discord", "", false)).unwrap().is_empty());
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
    fn pages_go_on_from_the_message_not_its_time() {
        let db = db();
        // 7 messages at the same time, pages of 3: every one once, none skipped.
        for i in 0..7 {
            add(&db, &format!("$m{i}"), json!({"msgtype":"m.text", "body":"tie"}), 100);
        }
        add(&db, "$old", json!({"msgtype":"m.text", "body":"tie"}), 50);
        let private = crate::private_space::PrivateState::default();
        for plain in [false, true] {
            let mut seen = vec![];
            let mut cursor = (0i64, String::new());
            loop {
                let page = if plain {
                    find_plain_in(&db, "tie", "", (cursor.0, &cursor.1), 3, ("", "", false)).unwrap()
                } else {
                    search(&db, &private, "tie", "", (cursor.0, &cursor.1), 3, ("", "", false)).unwrap()
                };
                let Some(last) = page.last() else { break };
                cursor = (last.ts, last.event.clone());
                seen.extend(page.into_iter().map(|h| h.event));
            }
            assert_eq!(seen.len(), 8, "{seen:?}");
            assert_eq!(seen.last().unwrap(), "$old");
            let mut unique = seen.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(unique.len(), 8);
        }
        // The older cursor (a time alone) still works: older than that time.
        assert_eq!(find(&db, &fts_query("tie").unwrap(), "", 100, 50).unwrap().len(), 1);
    }

    #[test]
    fn private_chats_are_left_out_before_the_limit() {
        let db = db();
        db.execute("INSERT INTO room (room_id, network, name, created_ts) VALUES ('!p', 'telegram', 'Secret', 0)", []).unwrap();
        for i in 0..5 {
            add(&db, &format!("$p{i}"), json!({"msgtype":"m.text", "body":"hello"}), 100 + i);
        }
        db.execute("UPDATE event SET room_id='!p'", []).unwrap();
        add(&db, "$pub1", json!({"msgtype":"m.text", "body":"hello"}), 10);
        add(&db, "$pub2", json!({"msgtype":"m.text", "body":"hello"}), 9);
        let private = crate::private_space::PrivateState::default();
        private.set_room("!p", true);
        let hits: Vec<String> = search(&db, &private, "hello", "", (0, ""), 2, ("", "", false)).unwrap().into_iter().map(|h| h.event).collect();
        assert_eq!(hits, vec!["$pub1", "$pub2"]);
        // Inside the private chat itself (its guard checked by the caller), all its messages.
        assert_eq!(search(&db, &private, "hello", "!p", (0, ""), 10, ("", "", false)).unwrap().len(), 5);
    }

    #[test]
    fn invalid_old_content_neither_blocks_the_index_nor_leaves_a_transaction_open() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("schema.sql")).unwrap();
        db.execute("INSERT INTO room (room_id, network, name, created_ts) VALUES ('!r', 'telegram', 'Friends', 0)", []).unwrap();
        db.execute("INSERT INTO event (event_id, room_id, sender, type, content, ts) VALUES ('$bad', '!r', '@a', 'm.room.message', '{not json', 1)", []).unwrap();
        add(&db, "$ok", json!({"msgtype":"m.text", "body":"fine"}), 2);
        setup(&db).unwrap();
        assert!(db.is_autocommit());
        assert_eq!(ids(&db, "fine"), vec!["$ok"]);
        // Written with the index there: kept, just not searchable.
        db.execute("INSERT INTO event (event_id, room_id, sender, type, content, ts) VALUES ('$bad2', '!r', '@a', 'm.room.message', 'nope', 3)", []).unwrap();
        assert!(find_plain(&db, "fine", "", 0, 5).unwrap().len() == 1);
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
