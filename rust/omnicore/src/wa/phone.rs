//! The account's phone. WhatsApp unlinks the other devices of an account whose phone has not
//! been online for about 14 days. Nothing tells when the phone was last online; what comes from
//! it does: its own receipts (messages read on the phone), the messages sent from it, its answer
//! to a media retry. After 12 days without any of them the app warns, so the person opens
//! WhatsApp on the phone before the account is disconnected.

use super::{NET, Wa};
use crate::inbox::now_ms;

const DAY_MS: i64 = 24 * 3600 * 1000;
/// Quiet for this long: the app warns (WhatsApp unlinks after about 14 days).
const WARN_AFTER_MS: i64 = 12 * DAY_MS;
/// The time it was seen is written at most once an hour (receipts come all the time).
const SEEN_STEP_MS: i64 = 3600 * 1000;

/// Whether the phone was last seen (`seen`, ms) long enough before `now` to warn; never for a
/// phone not known yet (0).
fn quiet(seen: i64, now: i64) -> bool {
    seen > 0 && now - seen > WARN_AFTER_MS
}

/// Whether a sign of life at `at` is worth writing over the stored `stored`.
fn newer(stored: i64, at: i64) -> bool {
    at > 0 && (stored == 0 || at > stored + SEEN_STEP_MS)
}

impl Wa {
    fn phone_key(&self) -> String {
        self.skey("phone_seen")
    }

    /// When the phone was last seen (ms; 0 when not known).
    fn phone_seen_at(&self) -> i64 {
        self.inbox.setting(&self.phone_key()).and_then(|s| s.parse().ok()).unwrap_or(0)
    }

    /// Something came from the account's phone at `at` (ms).
    pub(crate) fn phone_seen(&self, at: i64) {
        let now = now_ms();
        let at = at.min(now);
        let stored = self.phone_seen_at();
        if !newer(stored, at) {
            return;
        }
        self.inbox.set_setting(&self.phone_key(), &at.to_string());
        if quiet(stored, now) {
            // The warning goes away.
            self.inbox.emit("accounts", "", "", NET, None);
        }
    }

    /// Connected: the wait starts now when nothing was known of the phone yet (an account
    /// linked before this was kept).
    pub(crate) fn phone_known(&self) {
        if self.phone_seen_at() == 0 {
            self.phone_seen(now_ms());
        }
    }

    /// Logged out: a later account in this slot starts afresh.
    pub(crate) fn phone_forget(&self) {
        self.inbox.set_setting(&self.phone_key(), "");
    }

    /// When the phone was last seen, if that was long enough ago to warn.
    pub fn phone_quiet_since(&self) -> Option<i64> {
        let seen = self.phone_seen_at();
        quiet(seen, now_ms()).then_some(seen)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warns_after_twelve_quiet_days() {
        let now = 100 * DAY_MS;
        assert!(!quiet(0, now), "not known yet");
        assert!(!quiet(now - DAY_MS, now));
        assert!(!quiet(now - 12 * DAY_MS, now));
        assert!(quiet(now - 12 * DAY_MS - 1, now));
        assert!(quiet(now - 13 * DAY_MS, now));
    }

    #[test]
    fn a_quiet_phone_is_reported_until_it_shows_up() {
        struct Sink;
        impl crate::inbox::ChangeListener for Sink {
            fn on_change(&self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("omni-wa-phone-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(&dir, std::sync::Arc::new(Sink)).unwrap());
        let wa = Wa::new(inbox, dir.clone(), 0);
        assert_eq!(wa.phone_quiet_since(), None);
        // Known from now on: no warning yet.
        wa.phone_known();
        assert_eq!(wa.phone_quiet_since(), None);
        // Last seen 13 days ago.
        let old = now_ms() - 13 * DAY_MS;
        wa.inbox.set_setting(&wa.phone_key(), &old.to_string());
        wa.phone_known();
        assert_eq!(wa.phone_quiet_since(), Some(old));
        // A receipt from the phone: no more warning.
        wa.phone_seen(now_ms() - 1000);
        assert_eq!(wa.phone_quiet_since(), None);
        wa.phone_forget();
        assert_eq!(wa.phone_seen_at(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn seen_is_written_at_most_hourly() {
        assert!(newer(0, 5));
        assert!(!newer(1000, 1000 + SEEN_STEP_MS));
        assert!(newer(1000, 1001 + SEEN_STEP_MS));
        assert!(!newer(5 * DAY_MS, DAY_MS), "an older receipt changes nothing");
    }
}
