//! Whether the paired phone still answers. Everything goes through the phone: when it is off,
//! offline or put to sleep by its battery saver, the relay still takes our requests and nothing
//! ever comes back. The phone is pinged (NotifyDittoActivity, as Google Messages for web does)
//! and anything it sends counts as an answer.

use std::time::Duration;

/// NotifyDittoActivity's action; its request is `{2: true}`.
pub const PING: u64 = 22;
pub const PING_BODY: [u8; 2] = [0x10, 1];
/// Between two pings of a phone that answers, and the wait for an answer (shorter when the
/// user waits for something: a request went unanswered).
pub const EVERY: Duration = Duration::from_secs(60);
pub const ANSWER: Duration = Duration::from_secs(60);
pub const ANSWER_URGENT: Duration = Duration::from_secs(10);
/// Never two pings closer than this.
pub const MIN_GAP_MS: i64 = 30_000;
/// Unanswered pings in a row before the phone is said not to respond (phones doze all the
/// time: one missed ping means nothing), and before it is asked for its updates again.
const ALERT_AFTER: u32 = 4;
pub const REARM_AFTER: u32 = 2;
const LONGEST: Duration = Duration::from_secs(64 * 60);

#[derive(Debug, Default)]
pub struct Liveness {
    /// The last thing the phone sent (ms).
    pub last_sign_ms: i64,
    pub last_ping_ms: i64,
    pub timeouts: u32,
    heard: bool,
    /// Said not to respond.
    pub quiet: bool,
}

/// What a sign of the phone changes.
#[derive(Debug, Default, PartialEq)]
pub struct Back {
    /// It was said not to respond: it does again.
    pub shown: bool,
    /// Updates may have been missed meanwhile.
    pub catch_up: bool,
}

impl Liveness {
    /// The phone sent something.
    pub fn sign(&mut self, now: i64) -> Back {
        let back = Back { shown: self.quiet, catch_up: self.quiet || self.timeouts >= REARM_AFTER };
        self.last_sign_ms = now;
        self.timeouts = 0;
        self.heard = true;
        self.quiet = false;
        back
    }

    /// A ping sent at `sent` got nothing back in time; true when the phone is now said not to
    /// respond. One that never answered since the connection is said so at the first miss.
    pub fn missed(&mut self, sent: i64) -> bool {
        if self.last_sign_ms >= sent {
            return false;
        }
        self.timeouts += 1;
        let now_quiet = !self.quiet && (!self.heard || self.timeouts >= ALERT_AFTER);
        self.quiet |= now_quiet;
        now_quiet
    }

    /// The wait before the next ping: a minute, doubled at each miss after the first, an hour
    /// or so at most.
    pub fn wait(&self) -> Duration {
        (EVERY * (1 << self.timeouts.saturating_sub(1).min(6))).min(LONGEST)
    }

    /// Whether a ping is worth sending: not when the phone was heard within the last minute
    /// (unless a request went unanswered), never right after another.
    pub fn due(&self, now: i64, urgent: bool) -> bool {
        now - self.last_ping_ms >= MIN_GAP_MS && (urgent || self.timeouts > 0 || now - self.last_sign_ms >= EVERY.as_millis() as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dozing_phone_is_not_said_offline_at_once() {
        let mut l = Liveness::default();
        assert_eq!(l.sign(1_000), Back::default());
        for n in 1..=3 {
            assert!(!l.missed(2_000), "{n} missed");
        }
        assert!(l.missed(2_000), "the fourth in a row");
        assert!(l.quiet && !l.missed(2_000), "said once");
        assert_eq!(l.sign(9_000), Back { shown: true, catch_up: true });
        assert!(!l.quiet && l.timeouts == 0);
        // Heard after the ping was sent: not a miss, whatever it answered.
        assert!(!l.missed(8_000) && l.timeouts == 0);
        // Two misses: not shown, but updates may have been lost.
        l.missed(10_000);
        l.missed(10_000);
        assert_eq!(l.sign(11_000), Back { shown: false, catch_up: true });
    }

    #[test]
    fn a_phone_never_heard_is_said_offline_at_the_first_miss() {
        assert!(Liveness::default().missed(1));
    }

    #[test]
    fn pings_slow_down_and_skip_a_phone_just_heard() {
        let mut l = Liveness::default();
        let waits: Vec<u64> = (0..10).map(|n| { l.timeouts = n; l.wait().as_secs() / 60 }).collect();
        assert_eq!(waits, [1, 1, 2, 4, 8, 16, 32, 64, 64, 64]);
        let mut l = Liveness::default();
        l.sign(100_000);
        assert!(!l.due(130_000, false) && l.due(130_000, true) && l.due(160_000, false));
        l.last_ping_ms = 150_000;
        assert!(!l.due(160_000, true), "right after another");
    }

    #[test]
    fn the_ping_is_the_web_clients() {
        let mut b = vec![];
        crate::tt::pb::num(&mut b, 2, 1);
        assert_eq!(b, PING_BODY);
    }
}
