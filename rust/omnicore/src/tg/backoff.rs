//! Waits between failed connections to a data centre (DC). grammers opens a connection to a
//! DC on the first call made there and, when it fails, the next call simply dials again: with a
//! DC out of reach (a media DC blocked on this network, no network at all), every chat picture
//! and every file asked for dialed it again, one after the other, and each dial holds grammers'
//! pool while it lasts. Here a DC that failed is left alone for a growing wait (from 100 ms to
//! a minute), shared by every call to it, and an answer from it (even an error) ends the wait.
//! grammers itself is unchanged.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use grammers_client::InvocationError;

/// The first wait after a failure.
const FIRST: Duration = Duration::from_millis(100);
/// The longest wait.
const MAX: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Dc {
    fails: u32,
    until: Option<Instant>,
}

/// Per account: one state per DC.
#[derive(Default)]
pub(crate) struct DialBackoff(Mutex<HashMap<i32, Dc>>);

/// The wait after `fails` failures in a row: doubled each time, up to [MAX].
pub(crate) fn wait_after(fails: u32) -> Duration {
    FIRST.saturating_mul(1u32 << fails.saturating_sub(1).min(16)).min(MAX)
}

/// Whether an error says the DC could not be reached (the connection failed or broke), rather
/// than that it answered.
pub(crate) fn unreachable(e: &InvocationError) -> bool {
    matches!(e, InvocationError::Io(_) | InvocationError::Transport(_) | InvocationError::Dropped(_))
}

impl DialBackoff {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<i32, Dc>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How long calls to `dc` should still wait (zero: go ahead).
    pub(crate) fn delay(&self, dc: i32, now: Instant) -> Duration {
        self.lock().get(&dc).and_then(|d| d.until).map(|u| u.saturating_duration_since(now)).unwrap_or_default()
    }

    /// A call to `dc` could not reach it: the wait before the next one. Calls that fail during
    /// a wait (started before it) don't make it longer.
    pub(crate) fn failed(&self, dc: i32, now: Instant) -> Duration {
        let mut all = self.lock();
        let d = all.entry(dc).or_default();
        if let Some(until) = d.until.filter(|u| *u > now) {
            return until - now;
        }
        d.fails = d.fails.saturating_add(1);
        let wait = crate::client_id::jitter(wait_after(d.fails), 0.2).min(MAX);
        d.until = Some(now + wait);
        wait
    }

    /// `dc` answered: no more wait.
    pub(crate) fn reset(&self, dc: i32) {
        self.lock().remove(&dc);
    }

    /// Waits out `dc`'s wait, if any (for a call the user is waiting for).
    pub(crate) async fn wait(&self, dc: i32) {
        let d = self.delay(dc, Instant::now());
        if !d.is_zero() {
            log::debug!("telegram: DC {dc} failed lately, waiting {} ms before calling it", d.as_millis());
            tokio::time::sleep(d).await;
        }
    }

    /// Notes how a call to `dc` went.
    pub(crate) fn outcome<T>(&self, dc: i32, r: &Result<T, InvocationError>) {
        match r {
            Err(e) if unreachable(e) => {
                let wait = self.failed(dc, Instant::now());
                log::info!("telegram: DC {dc} unreachable ({e}), next try in {} ms", wait.as_millis());
            }
            _ => self.reset(dc),
        }
    }
}

/// The wait of the update loop after its `fails`th error in a row: 5 s, then longer, up to
/// 2 min (before: every 5 s for as long as it failed).
pub(crate) fn updates_wait(fails: u32) -> Duration {
    Duration::from_secs(5).saturating_mul(1u32 << fails.saturating_sub(1).min(5)).min(Duration::from_secs(120))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_grow_up_to_a_minute() {
        assert_eq!(wait_after(1), Duration::from_millis(100));
        assert_eq!(wait_after(2), Duration::from_millis(200));
        assert_eq!(wait_after(5), Duration::from_millis(1600));
        assert_eq!(wait_after(11), MAX);
        assert_eq!(wait_after(u32::MAX), MAX);
        assert_eq!(updates_wait(1), Duration::from_secs(5));
        assert_eq!(updates_wait(2), Duration::from_secs(10));
        assert_eq!(updates_wait(9), Duration::from_secs(120));
    }

    #[test]
    fn failures_back_off_per_dc_until_it_answers() {
        let b = DialBackoff::default();
        let t = Instant::now();
        assert_eq!(b.delay(4, t), Duration::ZERO);
        let w1 = b.failed(4, t);
        assert!(w1 >= Duration::from_millis(80) && w1 <= Duration::from_millis(120), "{w1:?}");
        // Another call failing during the wait doesn't lengthen it.
        assert_eq!(b.failed(4, t + Duration::from_millis(10)), w1 - Duration::from_millis(10));
        assert!(b.delay(4, t) > Duration::ZERO);
        // Other DCs are not held.
        assert_eq!(b.delay(2, t), Duration::ZERO);
        // After the wait, a new failure waits longer.
        let t2 = t + Duration::from_secs(1);
        assert_eq!(b.delay(4, t2), Duration::ZERO);
        let w2 = b.failed(4, t2);
        assert!(w2 >= Duration::from_millis(160), "{w2:?}");
        // An answer ends it.
        b.reset(4);
        assert_eq!(b.delay(4, t2), Duration::ZERO);
        let w = b.failed(4, t2);
        assert!(w <= Duration::from_millis(120));
    }

    #[test]
    fn what_counts_as_unreachable() {
        let io = InvocationError::Io(std::io::Error::new(std::io::ErrorKind::ConnectionRefused, "refused"));
        assert!(unreachable(&io));
        assert!(unreachable(&InvocationError::Dropped("cut")));
        let rpc = InvocationError::Rpc(grammers_mtsender::RpcError { code: 400, name: "FILE_REFERENCE_EXPIRED".into(), value: None, caused_by: None });
        assert!(!unreachable(&rpc));
        let b = DialBackoff::default();
        b.outcome::<()>(5, &Err(io));
        assert!(b.delay(5, Instant::now()) > Duration::ZERO);
        b.outcome::<()>(5, &Err(rpc));
        assert_eq!(b.delay(5, Instant::now()), Duration::ZERO);
    }
}
