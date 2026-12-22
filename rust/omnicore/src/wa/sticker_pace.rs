//! Paces sticker downloads so a burst of them never trips WhatsApp's rate limit. A burst
//! (a pack imported, then each of its stickers shown, or several tries in a row) answered
//! `429 rate-overlimit` and left the account throttled: the next picture or sticker failed
//! too. At most two sticker downloads run at once per account, and after a 429 every
//! sticker download of that account waits (30 s, doubled at each new 429, 15 min at most)
//! instead of asking again.
//!
//! Adapted from zapfast (src/backend/worker/sticker_pace.rs),
//! MIT, Copyright (c) 2026 Carmine Paolino, https://github.com/crmne/zapfast

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::Semaphore;

/// Sticker downloads of one account allowed in flight at once.
const IN_FLIGHT: usize = 2;
/// The first pause after the server says to slow down, doubled each time it says so again
/// (before a pause has passed), up to [`LONGEST`].
const FIRST: Duration = Duration::from_secs(30);
const LONGEST: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub(super) struct Pace {
    until: Option<Instant>,
    pause: Duration,
}

impl Pace {
    /// How long downloads must still wait (None: they may start now).
    pub(super) fn wait(&self, now: Instant) -> Option<Duration> {
        self.until.filter(|u| now < *u).map(|u| u - now)
    }

    /// The server said to slow down: pause, longer each time it says so again soon.
    pub(super) fn limited(&mut self, now: Instant) {
        let again = self.until.is_some_and(|until| now < until + self.pause);
        self.pause = if again { (self.pause * 2).min(LONGEST) } else { FIRST };
        self.until = Some(now + self.pause);
    }
}

/// Whether a download error names this HTTP status, in either of the library's spellings:
/// `status: 403` in a plain message, or `http_status: Some(403)` in its `MediaFailure`.
fn names_status(error: &str, code: u16) -> bool {
    error.contains(&format!("status: {code}")) || error.contains(&format!("http_status: Some({code})"))
}

/// Whether a download failure is the server's rate limit.
pub(super) fn rate_limited(status: Option<u16>, error: &str) -> bool {
    status == Some(429) || error.contains("rate-overlimit") || error.contains("code=429") || names_status(error, 429)
}

fn paces() -> &'static Mutex<HashMap<u32, Pace>> {
    static P: OnceLock<Mutex<HashMap<u32, Pace>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

/// The account's sticker download slots.
pub(super) fn slots(slot: u32) -> Arc<Semaphore> {
    static S: OnceLock<Mutex<HashMap<u32, Arc<Semaphore>>>> = OnceLock::new();
    let map = S.get_or_init(Default::default);
    map.lock().unwrap_or_else(|e| e.into_inner()).entry(slot).or_insert_with(|| Arc::new(Semaphore::new(IN_FLIGHT))).clone()
}

/// How long the account's sticker downloads must still wait after a 429.
pub(super) fn wait(slot: u32) -> Option<Duration> {
    paces().lock().unwrap_or_else(|e| e.into_inner()).get(&slot).and_then(|p| p.wait(Instant::now()))
}

/// The account was told to slow down.
pub(super) fn limited(slot: u32) {
    paces().lock().unwrap_or_else(|e| e.into_inner()).entry(slot).or_default().limited(Instant::now());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rate_limit_pauses_and_a_second_one_pauses_longer() {
        let mut pace = Pace::default();
        let now = Instant::now();
        assert_eq!(pace.wait(now), None);
        pace.limited(now);
        assert!(pace.wait(now + Duration::from_secs(29)).is_some());
        let later = now + Duration::from_secs(30);
        assert_eq!(pace.wait(later), None);
        pace.limited(later);
        assert!(pace.wait(later + Duration::from_secs(59)).is_some());
        assert_eq!(pace.wait(later + Duration::from_secs(60)), None);
        // Long after the last pause, the next one starts short again.
        let much_later = later + Duration::from_secs(3600);
        pace.limited(much_later);
        assert_eq!(pace.wait(much_later + FIRST), None);
    }

    #[test]
    fn errors_are_read_the_way_the_library_writes_them() {
        assert!(rate_limited(None, "received a server error response: code=429, text='rate-overlimit'"));
        assert!(rate_limited(Some(429), "download failed"));
        assert!(rate_limited(None, "every media host failed: MediaFailure { http_status: Some(429), .. }"));
        assert!(!rate_limited(Some(403), "Download failed with status: 403"));
        assert!(!rate_limited(None, "MediaFailure { http_status: Some(4290) }"));
    }
}
