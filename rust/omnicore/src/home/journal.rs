//! The Home's journal: what changed, in a numbered order, for the clients that were away.
//!
//! One row per thing that changed (a chat, its people, a receipt, a message, a person), which
//! moves to the end with a new number each time it changes again. So the journal holds no content
//! (numbers and IDs only: what a client gets is read from the inbox when it is sent), it can't
//! grow past the number of things there are, and applying a piece twice changes nothing.
//!
//! SQLite's triggers write it, in the transaction of the change itself: neither a crash nor a
//! place in the engine that forgets to tell can lose a change. They exist only in a Home's inbox.
//!
//! In a trigger, SQLite replaces an `INSERT OR REPLACE`'s conflict rule by the outer statement's
//! (`INSERT OR IGNORE INTO reaction…` would silently leave the journal as it was): each entry is
//! therefore a DELETE then a plain INSERT.
//!
//! The private space: its chats never enter the journal, and one that moves there is told as gone.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, ToSql, params};
use serde_json::{Value, json};

use crate::inbox::Inbox;

/// How long an entry is kept: a client away for longer gets a snapshot.
const KEEP_MS: i64 = 45 * 24 * 3600 * 1000;
/// And how many are.
const KEEP_ROWS: i64 = 200_000;
/// The latest messages a snapshot gives for each chat; the rest is read on demand.
const SNAPSHOT_EVENTS: i64 = 30;
/// A piece of the journal: at most this many entries, and about this many bytes.
const PIECE_ROWS: usize = 200;
const PIECE_BYTES: usize = 1 << 20;

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS home_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS home_journal (
    seq     INTEGER PRIMARY KEY AUTOINCREMENT,
    obj     TEXT NOT NULL UNIQUE,
    kind    TEXT NOT NULL,              -- room, members, receipt, event, profile
    room_id TEXT NOT NULL DEFAULT '',
    item    TEXT NOT NULL DEFAULT '',   -- the message's or the person's ID
    ts      INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS home_journal_room ON home_journal (room_id);
";

const NOW: &str = "CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)";

/// The statements that put a thing at the end of the journal (SQL expressions).
fn entry(kind: &str, room: &str, item: &str) -> String {
    let obj = match kind {
        "receipt" => format!("'receipt ' || {room} || ' ' || {item}"),
        "room" | "members" => format!("'{kind} ' || {room}"),
        _ => format!("'{kind} ' || {item}"),
    };
    let item = if item.is_empty() { "''" } else { item };
    let room = if room.is_empty() { "''" } else { room };
    format!("DELETE FROM home_journal WHERE obj = {obj}; INSERT INTO home_journal (obj, kind, room_id, item, ts) VALUES ({obj}, '{kind}', {room}, {item}, {NOW});")
}

/// "One of these columns changed".
fn changed(cols: &[&str]) -> String {
    format!("({})", cols.iter().map(|c| format!("OLD.{c} IS NOT NEW.{c}")).collect::<Vec<_>>().join(" OR "))
}

fn triggers() -> Vec<(String, String)> {
    let shared = |room: &str| format!("NOT EXISTS (SELECT 1 FROM private_room WHERE room_id = {room})");
    // A message that is here, in a chat outside the private space.
    let event_shared = |id: &str| format!("EXISTS (SELECT 1 FROM event e WHERE e.event_id = {id} AND e.room_id NOT IN (SELECT room_id FROM private_room))");
    let room_of = |id: &str| format!("(SELECT room_id FROM event WHERE event_id = {id})");
    // The private space takes a new chat of a hidden account by a trigger of its own
    // (private_space.rs), before or after these: the same rule is read here.
    let hidden_account = "COALESCE((SELECT hidden FROM private_account WHERE network = NEW.network AND login = NEW.login_id),
        (SELECT hidden FROM private_account WHERE network = NEW.network AND login = ''), 0)";
    let mut out: Vec<(String, String)> = vec![];
    let mut on = |name: &str, what: &str, when: String, body: String| out.push((format!("home_{name}"), format!("AFTER {what} WHEN {when} BEGIN {body} END")));

    on("room_new", "INSERT ON room", format!("{} AND NOT {hidden_account}", shared("NEW.room_id")), entry("room", "NEW.room_id", ""));
    let cols = ["network", "login_id", "portal_id", "kind", "is_dm", "name", "topic", "avatar", "parent", "last_ts", "last_event", "unread", "marked_unread", "muted_until", "tags", "read_upto_ts", "server", "mentions", "is_request"];
    on("room_set", "UPDATE ON room", format!("{} AND {}", shared("NEW.room_id"), changed(&cols)), entry("room", "NEW.room_id", ""));
    on("room_gone", "DELETE ON room", shared("OLD.room_id"), format!("DELETE FROM home_journal WHERE room_id = OLD.room_id; {}", entry("room", "OLD.room_id", "")));

    // Into the private space: gone, for the clients. A chat of a hidden account was never told
    // (its row in private_room has the chat's own time).
    on(
        "private_in",
        "INSERT ON private_room",
        "NOT EXISTS (SELECT 1 FROM room WHERE room_id = NEW.room_id AND created_ts = NEW.ts)".into(),
        format!("DELETE FROM home_journal WHERE room_id = NEW.room_id; {}", entry("room", "NEW.room_id", "")),
    );
    // And back: the chat, its people and its latest messages.
    on(
        "private_out",
        "DELETE ON private_room",
        "EXISTS (SELECT 1 FROM room WHERE room_id = OLD.room_id)".into(),
        format!(
            "DELETE FROM home_journal WHERE room_id = OLD.room_id; {} {}
             INSERT INTO home_journal (obj, kind, room_id, item, ts)
                SELECT 'event ' || event_id, 'event', OLD.room_id, event_id, {NOW} FROM
                    (SELECT event_id FROM event WHERE room_id = OLD.room_id ORDER BY ts DESC LIMIT {SNAPSHOT_EVENTS});",
            entry("room", "OLD.room_id", ""),
            entry("members", "OLD.room_id", "")
        ),
    );

    on("member_new", "INSERT ON member", shared("NEW.room_id"), entry("members", "NEW.room_id", ""));
    on("member_set", "UPDATE ON member", format!("{} AND {}", shared("NEW.room_id"), changed(&["room_id", "membership", "displayname", "avatar"])), entry("members", "NEW.room_id", ""));
    on("member_gone", "DELETE ON member", shared("OLD.room_id"), entry("members", "OLD.room_id", ""));

    on("receipt_new", "INSERT ON receipt", shared("NEW.room_id"), entry("receipt", "NEW.room_id", "NEW.user_id"));
    on("receipt_set", "UPDATE ON receipt", format!("{} AND {}", shared("NEW.room_id"), changed(&["room_id", "event_id", "ts"])), entry("receipt", "NEW.room_id", "NEW.user_id"));

    on("event_new", "INSERT ON event", shared("NEW.room_id"), entry("event", "NEW.room_id", "NEW.event_id"));
    let cols = ["room_id", "sender", "type", "content", "ts", "edited_ts", "redacted", "status", "status_msg"];
    on("event_set", "UPDATE ON event", format!("{} AND {}", shared("NEW.room_id"), changed(&cols)), entry("event", "NEW.room_id", "NEW.event_id"));
    on("event_gone", "DELETE ON event", shared("OLD.room_id"), entry("event", "OLD.room_id", "OLD.event_id"));

    // What hangs on a message: the message changed.
    for (table, col, updates) in [("reaction", "target", true), ("msg_receipt", "event_id", true), ("hidden", "event_id", false), ("starred", "event_id", false)] {
        for (what, row) in [("INSERT", "NEW"), ("DELETE", "OLD"), ("UPDATE", "NEW")] {
            if what == "UPDATE" && !updates {
                continue;
            }
            let id = format!("{row}.{col}");
            on(&format!("{table}_{}", what.to_lowercase()), &format!("{what} ON {table}"), event_shared(&id), entry("event", &room_of(&id), &id));
        }
    }

    on("profile_new", "INSERT ON profile", "1".into(), entry("profile", "", "NEW.user_id"));
    on("profile_set", "UPDATE ON profile", changed(&["displayname", "avatar", "extra"]), entry("profile", "", "NEW.user_id"));
    out
}

/// Makes this inbox a Home's. What is there already isn't in the journal: a new client gets it
/// with its snapshot.
pub(super) fn setup(inbox: &Inbox) -> rusqlite::Result<()> {
    let mut db = inbox.db();
    let tx = db.transaction()?;
    tx.execute_batch(TABLES)?;
    // Made again at each start: a version may change them.
    let old: Vec<String> = tx.prepare("SELECT name FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'home\\_%' ESCAPE '\\'")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    for t in old {
        tx.execute_batch(&format!("DROP TRIGGER \"{t}\""))?;
    }
    for (name, body) in triggers() {
        tx.execute_batch(&format!("CREATE TRIGGER {name} {body}"))?;
    }
    tx.execute("INSERT OR IGNORE INTO home_meta (key, value) VALUES ('epoch', ?)", [super::random_id()])?;
    tx.commit()
}

pub(super) fn meta(inbox: &Inbox, key: &str) -> Option<String> {
    inbox.db().query_row("SELECT value FROM home_meta WHERE key = ?", [key], |r| r.get(0)).optional().ok().flatten()
}

pub(super) fn set_meta(inbox: &Inbox, key: &str, value: &str) -> rusqlite::Result<()> {
    inbox.db().execute("INSERT INTO home_meta (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value", [key, value]).map(|_| ())
}

fn head_in(db: &Connection) -> rusqlite::Result<i64> {
    Ok(db.query_row("SELECT seq FROM sqlite_sequence WHERE name = 'home_journal'", [], |r| r.get(0)).optional()?.unwrap_or(0))
}

/// The number of the last change.
pub(super) fn head(inbox: &Inbox) -> rusqlite::Result<i64> {
    head_in(&inbox.db())
}

/// Whether a client at `cursor` can be given what follows: not from another journal (`epoch`),
/// nor from before what was dropped, nor from a future this one doesn't have.
pub(super) fn follows(inbox: &Inbox, epoch: &str, cursor: i64) -> rusqlite::Result<bool> {
    let floor: i64 = meta(inbox, "floor").and_then(|f| f.parse().ok()).unwrap_or(0);
    Ok(meta(inbox, "epoch").as_deref() == Some(epoch) && cursor >= floor && cursor <= head(inbox)?)
}

/// Drops what is too old, or too much.
pub(super) fn prune(inbox: &Inbox) -> rusqlite::Result<()> {
    prune_to(inbox, crate::inbox::now_ms() - KEEP_MS, KEEP_ROWS)
}

pub(super) fn prune_to(inbox: &Inbox, before_ms: i64, rows: i64) -> rusqlite::Result<()> {
    let mut db = inbox.db();
    let tx = db.transaction()?;
    let old: Option<i64> = tx.query_row("SELECT MAX(seq) FROM home_journal WHERE ts < ?", [before_ms], |r| r.get(0))?;
    let many: Option<i64> = tx.query_row("SELECT seq FROM home_journal ORDER BY seq DESC LIMIT 1 OFFSET ?", [rows], |r| r.get(0)).optional()?;
    if let Some(cut) = old.max(many) {
        tx.execute("DELETE FROM home_journal WHERE seq <= ?", [cut])?;
        tx.execute("INSERT INTO home_meta (key, value) VALUES ('floor', ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value", [cut.to_string()])?;
    }
    tx.commit()
}

// ---- Reading ----

/// Rows as JSON objects, by column name.
fn rows(db: &Connection, sql: &str, args: &[&dyn ToSql]) -> rusqlite::Result<Vec<Value>> {
    let mut st = db.prepare_cached(sql)?;
    let cols: Vec<String> = st.column_names().into_iter().map(String::from).collect();
    st.query_map(args, |r| {
        let mut o = serde_json::Map::new();
        for (i, c) in cols.iter().enumerate() {
            use rusqlite::types::ValueRef;
            let v = match r.get_ref(i)? {
                ValueRef::Null | ValueRef::Blob(_) => Value::Null,
                ValueRef::Integer(n) => json!(n),
                ValueRef::Real(f) => json!(f),
                ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
            };
            o.insert(c.clone(), v);
        }
        Ok(Value::Object(o))
    })?
    .collect()
}

fn private(db: &Connection, room: &str) -> rusqlite::Result<bool> {
    db.query_row("SELECT EXISTS (SELECT 1 FROM private_room WHERE room_id = ?)", [room], |r| r.get(0))
}

pub(super) struct Piece {
    pub items: Vec<Value>,
    /// The client's place once it has them.
    pub upto: i64,
    /// Whether more follows right away.
    pub more: bool,
}

/// What follows `cursor`, as `device` gets it. One lock for the whole piece: each thing is as it
/// is now, and what changes after comes with a higher number.
pub(super) fn read(inbox: &Inbox, cursor: i64, device: &str) -> rusqlite::Result<Piece> {
    let db = inbox.db();
    let head = head_in(&db)?;
    let list: Vec<(i64, String, String, String)> = db
        .prepare_cached("SELECT seq, kind, room_id, item FROM home_journal WHERE seq > ? ORDER BY seq LIMIT ?")?
        .query_map(params![cursor, PIECE_ROWS as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let full = list.len() == PIECE_ROWS;
    let (mut items, mut bytes, mut told) = (vec![], 0, HashSet::new());
    let mut upto = cursor;
    for (seq, kind, room, item) in list {
        let v = item_of(&db, &kind, &room, &item, device, &mut told)?;
        upto = seq;
        if let Some(v) = v {
            bytes += v.to_string().len();
            items.push(v);
            if bytes > PIECE_BYTES {
                return Ok(Piece { items, upto, more: upto < head });
            }
        }
    }
    // The end was reached: numbers without an entry left (a thing that changed again and moved)
    // are behind too.
    Ok(Piece { items, upto: if full { upto } else { head.max(cursor) }, more: full && upto < head })
}

fn item_of(db: &Connection, kind: &str, room: &str, item: &str, device: &str, told: &mut HashSet<String>) -> rusqlite::Result<Option<Value>> {
    if kind == "profile" {
        // Only someone met in a chat outside the private space.
        let met: bool = db.query_row(
            "SELECT EXISTS (SELECT 1 FROM member WHERE user_id = ? AND room_id NOT IN (SELECT room_id FROM private_room))",
            [item],
            |r| r.get(0),
        )?;
        return Ok(if met { Some(json!({ "k": "profile", "id": item, "rows": { "profile": rows(db, "SELECT * FROM profile WHERE user_id = ?", &[&item])? } })) } else { None });
    }
    let row = if private(db, room)? { vec![] } else { rows(db, "SELECT * FROM room WHERE room_id = ?", &[&room])? };
    if row.is_empty() {
        // Deleted, or in the private space.
        return Ok((kind == "room").then(|| json!({ "k": "gone_room", "id": room })));
    }
    Ok(match kind {
        "room" => {
            told.insert(room.to_string());
            Some(json!({ "k": "room", "id": room, "rows": { "room": row } }))
        }
        "members" => Some(json!({ "k": "members", "id": room, "rows": members(db, room)? })),
        "receipt" => Some(json!({ "k": "receipt", "id": room, "rows": { "receipt": rows(db, "SELECT * FROM receipt WHERE room_id = ? AND user_id = ?", &[&room, &item])? } })),
        "event" => {
            let event = rows(db, "SELECT * FROM event WHERE event_id = ? AND room_id = ?", &[&item, &room])?;
            if event.is_empty() {
                return Ok(Some(json!({ "k": "gone_event", "id": item, "room": room })));
            }
            let mut r = around(db, &[item.to_string()])?;
            r["profile"] = json!(rows(db, "SELECT * FROM profile WHERE user_id = ?", &[&event[0]["sender"].as_str().unwrap_or("")])?);
            r["event"] = json!(event);
            // The chat itself changes with each message, so its own entry comes later: a message
            // never arrives in a chat the client doesn't know.
            if told.insert(room.to_string()) {
                r["room"] = json!(row);
            }
            let mut v = json!({ "k": "event", "id": item, "room": room, "rows": r });
            marks(db, &[item.to_string()], &mut v)?;
            if let Some(op) = super::ops::of_event(db, device, item)? {
                v["op"] = json!(op);
            }
            Some(v)
        }
        _ => None,
    })
}

fn members(db: &Connection, room: &str) -> rusqlite::Result<Value> {
    Ok(json!({
        "member": rows(db, "SELECT * FROM member WHERE room_id = ?", &[&room])?,
        "profile": rows(db, "SELECT * FROM profile WHERE user_id IN (SELECT user_id FROM member WHERE room_id = ?)", &[&room])?,
    }))
}

/// The reactions and the per-person receipts of messages.
fn around(db: &Connection, events: &[String]) -> rusqlite::Result<Value> {
    let ids = json!(events).to_string();
    Ok(json!({
        "reaction": rows(db, "SELECT * FROM reaction WHERE target IN (SELECT value FROM json_each(?))", &[&ids])?,
        "msg_receipt": rows(db, "SELECT * FROM msg_receipt WHERE event_id IN (SELECT value FROM json_each(?))", &[&ids])?,
    }))
}

/// Which of these messages are hidden or starred.
fn marks(db: &Connection, events: &[String], v: &mut Value) -> rusqlite::Result<()> {
    let ids = json!(events).to_string();
    v["hidden"] = json!(rows(db, "SELECT event_id FROM hidden WHERE event_id IN (SELECT value FROM json_each(?))", &[&ids])?);
    v["starred"] = json!(rows(db, "SELECT event_id, room_id, ts FROM starred WHERE event_id IN (SELECT value FROM json_each(?))", &[&ids])?);
    Ok(())
}

/// The start of a snapshot: the journal's number now (what changes meanwhile follows it), and
/// the chats, the latest first.
pub(super) fn chats(inbox: &Inbox) -> rusqlite::Result<(i64, Vec<String>)> {
    let db = inbox.db();
    let list = db.prepare("SELECT room_id FROM room WHERE room_id NOT IN (SELECT room_id FROM private_room) ORDER BY last_ts DESC")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok((head_in(&db)?, list))
}

/// A chat for a snapshot: itself, its people, its latest messages. None when it is gone since.
pub(super) fn chat(inbox: &Inbox, room: &str) -> rusqlite::Result<Option<Value>> {
    page(inbox, room, 0, SNAPSHOT_EVENTS, true)
}

/// A page of a chat's messages before a time (0: the latest), with the chat and its people when
/// `whole`.
pub(super) fn page(inbox: &Inbox, room: &str, before_ts: i64, limit: i64, whole: bool) -> rusqlite::Result<Option<Value>> {
    let db = inbox.db();
    let row = if private(&db, room)? { vec![] } else { rows(&db, "SELECT * FROM room WHERE room_id = ?", &[&room])? };
    if row.is_empty() {
        return Ok(None);
    }
    let before = if before_ts > 0 { before_ts } else { i64::MAX };
    let events = rows(&db, "SELECT * FROM event WHERE room_id = ? AND ts < ? ORDER BY ts DESC, event_id DESC LIMIT ?", &[&room, &before, &limit.clamp(1, 500)])?;
    let ids: Vec<String> = events.iter().filter_map(|e| e["event_id"].as_str().map(String::from)).collect();
    let mut r = around(&db, &ids)?;
    r["event"] = json!(events);
    if whole {
        let m = members(&db, room)?;
        r["room"] = json!(row);
        r["member"] = m["member"].clone();
        r["profile"] = m["profile"].clone();
        r["receipt"] = json!(rows(&db, "SELECT * FROM receipt WHERE room_id = ?", &[&room])?);
    }
    let mut v = json!({ "k": "chat", "id": room, "rows": r });
    marks(&db, &ids, &mut v)?;
    Ok(Some(v))
}

/// How many entries there are, for the Home's status.
pub(super) fn count(inbox: &Inbox) -> i64 {
    inbox.db().query_row("SELECT COUNT(*) FROM home_journal", [], |r| r.get(0)).unwrap_or(0)
}
