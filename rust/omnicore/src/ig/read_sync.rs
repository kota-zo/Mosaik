//! Read state from the account's other devices: what the web inbox's thread list says of the
//! user's own reading, at every poll. `slide_read_receipts[]` holds each participant's read
//! watermark (`participant_fbid`, `watermark_timestamp_ms` as a string of milliseconds), the
//! user's own among them; `marked_as_unread` is Instagram's "Mark as unread".
//!
//! The sync socket says it at once: its deltas `SlideUQPPMarkRead` (the user read the thread
//! on another device, `read_timestamp_ms`), `SlideUQPPReadReceipt` (someone's watermark,
//! `read_receipt {participant_fbid, watermark_timestamp_ms}`) and `SlideUQPPIGMarkThreadUnread`
//! (`marked_as_unread`), each with its `thread_fbid`.

use serde_json::Value;

use super::{Ig, NET};

/// A read delta of the sync socket.
#[derive(Debug, PartialEq)]
pub(super) enum ReadDelta {
    /// The user read the thread on another device, up to that time.
    Read(i64),
    /// Someone's read watermark (the user's own included).
    Receipt { who: String, ts: i64 },
    /// "Mark as unread" there, or its end.
    Unread(bool),
}

/// Milliseconds as Instagram writes them (a string, or a number).
fn ms(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::String(s) => s.parse::<i64>().ok(),
        v => v.as_i64(),
    }
}

/// The deltas of a delta operation, whichever way the sync socket wraps them: a list of
/// payloads or a single one, each with `data.slide_delta_processor` as a list or a single
/// delta (one mute, pin or read of one thread comes alone).
pub(super) fn delta_items(text: &str) -> Vec<Value> {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let wrappers: Vec<Value> = match v {
        Value::Array(a) => a,
        o @ Value::Object(_) => vec![o],
        _ => Vec::new(),
    };
    wrappers
        .iter()
        .flat_map(|w| match w.pointer("/data/slide_delta_processor") {
            Some(Value::Array(a)) => a.clone(),
            Some(o @ Value::Object(_)) => vec![o.clone()],
            _ => Vec::new(),
        })
        .collect()
}

/// A thread's or a person's ID as a delta writes it (a string or a number), None if absent.
pub(super) fn delta_id(x: Option<&Value>) -> Option<String> {
    x.map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).filter(|s| !s.is_empty() && s != "null")
}

/// The read deltas of a delta operation, as (thread_fbid, what).
pub(super) fn read_deltas(text: &str) -> Vec<(String, ReadDelta)> {
    let id = delta_id;
    let mut out = vec![];
    for d in delta_items(text) {
        let Some(thread) = id(d.get("thread_fbid")) else { continue };
        let what = match d.get("__typename").and_then(Value::as_str).unwrap_or("") {
            "SlideUQPPMarkRead" => ms(d.get("read_timestamp_ms")).filter(|t| *t > 0).map(ReadDelta::Read),
            "SlideUQPPReadReceipt" => {
                let r = d.get("read_receipt");
                match (id(r.and_then(|r| r.get("participant_fbid"))), ms(r.and_then(|r| r.get("watermark_timestamp_ms")))) {
                    (Some(who), Some(ts)) if ts > 0 => Some(ReadDelta::Receipt { who, ts }),
                    _ => None,
                }
            }
            "SlideUQPPIGMarkThreadUnread" => d.get("marked_as_unread").and_then(Value::as_bool).map(ReadDelta::Unread),
            _ => None,
        };
        if let Some(what) = what {
            out.push((thread, what));
        }
    }
    out
}

impl Ig {
    /// A read delta of the sync socket, applied to its chat here. Logged in as the app there
    /// is no web sync socket (`live_sync` stops without a web session): read state comes with
    /// the app's inbox and realtime (native_sync.rs), so a delta is never applied then.
    pub(super) fn apply_read_delta(&self, room: &str, what: ReadDelta) {
        if self.native_mode() {
            return;
        }
        match what {
            // Read there: the chat itself was read (a "Mark as unread" ends too).
            ReadDelta::Read(ts) => {
                self.inbox.read_elsewhere(room, ts, true);
            }
            ReadDelta::Receipt { who, ts } => {
                let me = self.session().map(|s| s.me).unwrap_or_default();
                if !me.is_empty() && who == me {
                    self.inbox.read_elsewhere_upto(room, ts);
                } else {
                    self.inbox.receipt_upto(NET, room, &who, ts);
                }
            }
            ReadDelta::Unread(on) => {
                // The list's flag, seen now (so the next poll doesn't apply it again).
                self.inbox.set_setting(&format!("mark.seen.{room}"), if on { "1" } else { "0" });
                self.inbox.marked_unread_elsewhere(room, on);
            }
        }
    }
}

/// The read watermarks of a thread: (participant, time), the user's own included.
pub(super) fn watermarks(thread: &Value) -> Vec<(String, i64)> {
    thread
        .get("slide_read_receipts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let who = r.get("participant_fbid").and_then(Value::as_str).filter(|w| !w.is_empty())?;
            let ts = match r.get("watermark_timestamp_ms")? {
                Value::String(s) => s.parse::<i64>().ok()?,
                v => v.as_i64()?,
            };
            Some((who.to_string(), ts))
        })
        .collect()
}

/// The thread's "marked as unread", when the list gives it.
pub(super) fn marked_unread(thread: &Value) -> Option<bool> {
    thread.get("marked_as_unread").and_then(Value::as_bool)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn own_and_others_reads_in_the_thread_list() {
        let t = json!({
            "marked_as_unread": true,
            "slide_read_receipts": [
                { "participant_fbid": "17841400000000001", "watermark_timestamp_ms": "1764000000123" },
                { "participant_fbid": "17841400000000002", "watermark_timestamp_ms": 1764000000999i64 },
                { "participant_fbid": "", "watermark_timestamp_ms": "1" },
                { "participant_fbid": "17841400000000003" }
            ]
        });
        assert_eq!(watermarks(&t), vec![("17841400000000001".into(), 1_764_000_000_123), ("17841400000000002".into(), 1_764_000_000_999)]);
        assert_eq!(marked_unread(&t), Some(true));
        assert_eq!(marked_unread(&json!({})), None);
        assert!(watermarks(&json!({ "slide_read_receipts": null })).is_empty());
    }

    #[test]
    fn read_deltas_of_the_sync_socket() {
        let text = json!([{ "data": { "slide_delta_processor": [
            { "__typename": "SlideUQPPMarkRead", "thread_fbid": "340282366841710301", "read_timestamp_ms": "1764000000500", "uq_seq_id": "9" },
            { "__typename": "SlideUQPPReadReceipt", "thread_fbid": "340282366841710301",
              "read_receipt": { "participant_fbid": "17841400000000002", "watermark_timestamp_ms": "1764000000600" } },
            { "__typename": "SlideUQPPIGMarkThreadUnread", "thread_fbid": 340282366841710302u64, "marked_as_unread": true },
            { "__typename": "SlideUQPPNewMessage", "thread_fbid": "340282366841710301" },
            { "__typename": "SlideUQPPMarkRead", "thread_fbid": "340282366841710301" }
        ] } }])
        .to_string();
        assert_eq!(
            read_deltas(&text),
            vec![
                ("340282366841710301".into(), ReadDelta::Read(1_764_000_000_500)),
                ("340282366841710301".into(), ReadDelta::Receipt { who: "17841400000000002".into(), ts: 1_764_000_000_600 }),
                ("340282366841710302".into(), ReadDelta::Unread(true)),
            ]
        );
        assert!(read_deltas("not json").is_empty());
        // One delta alone, not in a list.
        let one = json!({ "data": { "slide_delta_processor": { "__typename": "SlideUQPPIGMarkThreadUnread", "thread_fbid": "5", "marked_as_unread": false } } }).to_string();
        assert_eq!(read_deltas(&one), vec![("5".into(), ReadDelta::Unread(false))]);
    }

    #[test]
    fn a_mark_from_the_list_is_taken_when_it_changes() {
        struct Sink;
        impl crate::inbox::ChangeListener for Sink {
            fn on_change(&self, _: String) {}
        }
        let i = crate::inbox::Inbox::in_memory(std::sync::Arc::new(Sink)).unwrap();
        let (room, _) = i.room_for("instagram", "me", "t1", true, "A");
        let marked = |i: &crate::inbox::Inbox| i.db().query_row("SELECT marked_unread FROM room WHERE room_id=?", [&room], |r| r.get::<_, bool>(0)).unwrap();
        // First sight without a mark: nothing.
        assert!(!i.unread_mark_from_list(&room, false));
        // Marked here: the list, still unmarked, leaves it.
        i.marked_unread_elsewhere(&room, true);
        assert!(!i.unread_mark_from_list(&room, false));
        assert!(marked(&i));
        // Marked on the phone, then read there.
        assert!(!i.unread_mark_from_list(&room, true)); // already marked here
        assert!(i.unread_mark_from_list(&room, false));
        assert!(!marked(&i));
    }
}
