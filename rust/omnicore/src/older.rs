//! Older messages, fetched from the network when a chat is scrolled up past the oldest one
//! here. Shared by Telegram, Discord and WhatsApp (Instagram has its own cursor).
//!
//! Each network keeps a setting `<net>.older.<room>`: missing until a page was fetched, ""
//! once the start of the chat was reached, else where the next page starts.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rusqlite::OptionalExtension;

use crate::inbox::{Inbox, ME};

/// One fetch at a time per chat, and a few seconds between two, so scrolling up (and the
/// reloads each page causes) never floods a network.
pub struct Gate {
    gap: Duration,
    chats: Mutex<HashMap<String, Chat>>,
}

#[derive(Default)]
struct Chat {
    busy: bool,
    last: Option<Instant>,
}

impl Gate {
    pub fn new(gap: Duration) -> Self {
        Self { gap, chats: Mutex::new(HashMap::new()) }
    }

    /// None while a fetch for this chat runs; else how long to wait before starting one.
    fn claim(&self, room: &str) -> Option<Duration> {
        let mut chats = self.chats.lock().unwrap_or_else(|e| e.into_inner());
        let c = chats.entry(room.to_string()).or_default();
        if c.busy {
            return None;
        }
        c.busy = true;
        Some(c.last.map(|t| (t + self.gap).saturating_duration_since(Instant::now())).unwrap_or_default())
    }

    fn done(&self, room: &str) {
        let mut chats = self.chats.lock().unwrap_or_else(|e| e.into_inner());
        let c = chats.entry(room.to_string()).or_default();
        c.busy = false;
        c.last = Some(Instant::now());
    }

    /// Runs `fetch` for the chat unless one is running; a request coming too soon waits for
    /// the gap instead of being dropped (the screen only asks again when scrolled again).
    pub fn run<F>(&'static self, room: &str, fetch: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let Some(wait) = self.claim(room) else { return };
        // Released however the fetch ends (a panic, the runtime closing): never left busy.
        struct Release(&'static Gate, String);
        impl Drop for Release {
            fn drop(&mut self) {
                self.0.done(&self.1);
            }
        }
        let release = Release(self, room.to_string());
        tokio::spawn(async move {
            let _release = release;
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
            fetch.await;
        });
    }
}

/// The oldest message of a chat here: (network ID, sent by the user, time in ms). Messages
/// still being sent have no network ID yet and are left out.
pub fn oldest_here(inbox: &Inbox, room: &str) -> Option<(String, bool, i64)> {
    inbox
        .db()
        .query_row(
            "SELECT m.remote_id, e.sender, e.ts FROM rs_message m JOIN event e ON e.event_id=m.event_id
             WHERE m.room_id=? AND e.state_key IS NULL AND m.remote_id NOT LIKE 'pending-%'
               AND e.type IN ('m.room.message', 'm.sticker', 'org.matrix.msc3381.poll.start')
             ORDER BY e.ts ASC, e.stream_order ASC LIMIT 1",
            [room],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)? == ME, r.get::<_, i64>(2)?)),
        )
        .optional()
        .ok()
        .flatten()
}

/// Messages of a chat here (to tell how many a page added).
pub fn count(inbox: &Inbox, room: &str) -> i64 {
    inbox.db().query_row("SELECT count(*) FROM event WHERE room_id=? AND state_key IS NULL", [room], |r| r.get(0)).unwrap_or(0)
}

/// Where the page before the oldest message starts, for networks with growing numeric IDs
/// (Telegram, Discord): the older of the saved cursor and the oldest message here, 0 when
/// nothing is known (the newest page). None once the start of the chat was reached.
pub fn anchor_id(saved: Option<&str>, here: Option<i64>) -> Option<i64> {
    match saved {
        Some("") => None,
        Some(s) => match (s.parse::<i64>().ok(), here) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => Some(a.or(b).unwrap_or(0)),
        },
        None => Some(here.unwrap_or(0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors() {
        assert_eq!(anchor_id(Some(""), Some(5)), None, "start reached");
        assert_eq!(anchor_id(None, Some(42)), Some(42));
        assert_eq!(anchor_id(None, None), Some(0));
        // A page of messages not shown moved the cursor past the oldest one here.
        assert_eq!(anchor_id(Some("30"), Some(42)), Some(30));
        // Older messages came another way (a sync): they start the next page.
        assert_eq!(anchor_id(Some("30"), Some(12)), Some(12));
        assert_eq!(anchor_id(Some("x"), Some(12)), Some(12));
    }

    #[test]
    fn gate_one_at_a_time_then_waits() {
        let g = Gate::new(Duration::from_secs(3));
        assert_eq!(g.claim("a"), Some(Duration::ZERO));
        assert_eq!(g.claim("a"), None, "one fetch at a time");
        assert_eq!(g.claim("b"), Some(Duration::ZERO), "other chats are free");
        g.done("a");
        let wait = g.claim("a").expect("free again");
        assert!(wait > Duration::from_secs(2) && wait <= Duration::from_secs(3), "{wait:?}");
    }
}
