//! What a client asks the Home to do (send, react, mark as read…), done once whatever the line
//! does. The client makes an ID for each and asks again until it has an answer; the Home writes
//! the ID down before doing anything, and answers a repeated one from what it wrote.
//!
//! If the Home stops between the two, nobody can tell whether the network took the message: it is
//! never sent again by itself, the answer is "uncertain" and the user decides.

use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::engine::Engine;
use crate::inbox::Inbox;

/// What a client may ask, and nothing else.
const ALLOWED: &[&str] = &[
    "edit", "hide_message", "mark_read", "react", "redact", "send_text", "send_text_mentions", "set_archived", "set_marked_unread", "set_muted",
    "set_pinned", "set_starred",
];

/// How long an answer is kept. A client gives up on its side well before (`GIVE_UP_MS`): an ID
/// is never forgotten here while it may still be asked.
const KEEP_MS: i64 = 30 * 24 * 3600 * 1000;
pub(super) const GIVE_UP_MS: i64 = 7 * 24 * 3600 * 1000;
/// The longest request (its arguments as JSON).
pub(super) const MAX_ARGS: usize = 256 << 10;

pub(super) fn setup(inbox: &Inbox) -> rusqlite::Result<()> {
    inbox.db().execute_batch(
        "CREATE TABLE IF NOT EXISTS home_op (
            device TEXT NOT NULL,
            op     TEXT NOT NULL,
            state  TEXT NOT NULL,             -- running, done, failed, uncertain
            result TEXT NOT NULL DEFAULT 'null',
            error  TEXT NOT NULL DEFAULT '',
            ts     INTEGER NOT NULL,
            PRIMARY KEY (device, op)
         );
         CREATE INDEX IF NOT EXISTS home_op_result ON home_op (result);
         -- The last run stopped in the middle of these.
         UPDATE home_op SET state = 'uncertain' WHERE state = 'running';",
    )
}

pub(super) fn prune(inbox: &Inbox) -> rusqlite::Result<()> {
    inbox.db().execute("DELETE FROM home_op WHERE ts < ? AND state <> 'running'", [crate::inbox::now_ms() - KEEP_MS]).map(|_| ())
}

pub(super) fn allowed(method: &str) -> bool {
    ALLOWED.contains(&method)
}

/// The request of `device` that made this message, so that the client puts it in the place of
/// the one it shows as being sent.
pub(super) fn of_event(db: &Connection, device: &str, event: &str) -> rusqlite::Result<Option<String>> {
    db.prepare_cached("SELECT op FROM home_op WHERE result = ? AND device = ?")?.query_row(params![json!(event).to_string(), device], |r| r.get(0)).optional()
}

/// Whether a client may ask this: a listed method, about a chat outside the private space, and
/// only messages of that chat.
pub(super) fn check(inbox: &Inbox, method: &str, args: &Value) -> Result<(), String> {
    if !allowed(method) {
        return Err(format!("{method} can't be used from a device"));
    }
    if args.to_string().len() > MAX_ARGS {
        return Err("too long".into());
    }
    let room = args["room_id"].as_str().unwrap_or("");
    if room.is_empty() || !inbox.shared_room(room) || inbox.portal(room).is_none() {
        return Err("This chat isn't here any more.".into());
    }
    for k in ["event_id", "reply_to"] {
        let id = args[k].as_str().unwrap_or("");
        // One of the user's reactions is named by its own ID (`Engine::redact`).
        let here = || {
            inbox.db().query_row(
                "SELECT EXISTS (SELECT 1 FROM event WHERE event_id = ?1 AND room_id = ?2) OR EXISTS (SELECT 1 FROM reaction WHERE event_id = ?1 AND room_id = ?2)",
                [id, room],
                |r| r.get::<_, bool>(0),
            )
        };
        if !id.is_empty() && !here().unwrap_or(false) {
            return Err("This message isn't here any more.".into());
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Answer {
    pub state: String,
    pub result: Value,
    pub error: String,
}

impl Answer {
    fn new(state: &str, result: Value, error: &str) -> Answer {
        Answer { state: state.into(), result, error: error.into() }
    }

    /// Nothing was done: the client may ask again later.
    pub fn retry(why: &str) -> Answer {
        Answer::new("retry", Value::Null, why)
    }
}

fn known(inbox: &Inbox, device: &str, op: &str) -> rusqlite::Result<Option<Answer>> {
    inbox
        .db()
        .query_row("SELECT state, result, error FROM home_op WHERE device = ? AND op = ?", [device, op], |r| {
            Ok(Answer { state: r.get(0)?, result: serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or(Value::Null), error: r.get(2)? })
        })
        .optional()
}

/// Does `op` once, and says how it went; asked again, says the same without doing it again.
/// Blocks (networks answer some of these).
pub(super) fn run(engine: &Engine, device: &str, op: &str, method: &str, args: &Value) -> Answer {
    run_with(&engine.inbox, device, op, method, args, |m, a| crate::dispatch::dispatch(engine, m, a))
}

pub(super) fn run_with(inbox: &Inbox, device: &str, op: &str, method: &str, args: &Value, act: impl FnOnce(&str, &Value) -> Result<Value, String>) -> Answer {
    if op.len() != 32 || !op.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Answer::new("failed", Value::Null, "bad request ID");
    }
    let first = inbox.db().execute("INSERT OR IGNORE INTO home_op (device, op, state, ts) VALUES (?, ?, 'running', ?)", params![device, op, crate::inbox::now_ms()]);
    match first {
        Ok(1) => {}
        // Not written down: not done either.
        Err(e) => return Answer::retry(&e.to_string()),
        // Asked before: its answer, waited for while the first one is still at it (the line
        // dropped meanwhile and the client came back).
        Ok(_) => {
            for _ in 0..1200 {
                match known(inbox, device, op) {
                    Ok(Some(a)) if a.state != "running" => return a,
                    Ok(Some(_)) => std::thread::sleep(Duration::from_millis(100)),
                    Ok(None) => return Answer::retry("forgotten"),
                    Err(e) => return Answer::retry(&e.to_string()),
                }
            }
            return Answer::retry("still running");
        }
    }
    let done = match check(inbox, method, args) {
        Err(e) => Answer::new("failed", Value::Null, &e),
        Ok(()) => match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| act(method, args))) {
            Ok(Ok(v)) => Answer::new("done", v, ""),
            Ok(Err(e)) => Answer::new("failed", Value::Null, &e),
            Err(_) => Answer::new("uncertain", Value::Null, ""),
        },
    };
    // Not written (a full disk): still answered now; after a restart it will be "uncertain".
    if let Err(e) = inbox.db().execute("UPDATE home_op SET state = ?, result = ?, error = ? WHERE device = ? AND op = ?", params![done.state, done.result.to_string(), done.error, device, op]) {
        log::warn!("home: a request's answer was not kept: {e}");
    }
    done
}
