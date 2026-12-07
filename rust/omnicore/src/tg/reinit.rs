//! Telegram's `CONNECTION_NOT_INITED`: the server forgot the connection's initConnection
//! (its session there was reset while the socket stayed open), and every call on it fails
//! until it is initialised again. The connection to the home data center is closed, so the
//! next call opens it again with invokeWithLayer + initConnection as at start, and the failed
//! call is sent once more. The calls cut by that reconnection are sent once more too.
//!
//! FLOOD_WAIT_X (outside the login): the call waits the X seconds Telegram asks for, plus a
//! little, and is sent again, up to five times. grammers' own policy waits once only, and only
//! for waits up to a minute, so a busy sync failed on the second flood.

use std::ops::ControlFlow;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use grammers_client::InvocationError;
use grammers_mtsender::{ConnectionParams, NoRetries, RetryContext, RetryPolicy, SenderPoolFatHandle};

/// The wait before the call is sent again.
const RETRY_WAIT: Duration = Duration::from_millis(250);
/// How long after a reconnection a call that fails the same way (or is cut) is only sent again.
const REINIT_WINDOW: Duration = Duration::from_secs(5);

/// What a failed call gets.
#[derive(Debug, PartialEq)]
pub(super) enum Step {
    /// Reconnect (initConnection again), then send the call again.
    Reconnect,
    /// Send the call again (a reconnection was just made).
    Retry,
    /// The usual retry policy decides.
    Usual,
}

/// FLOOD_WAITs waited out for one call before it fails.
const FLOOD_TRIES: u32 = 5;
/// Longer waits fail at once: nobody waits that long for a message or a chat to load.
const FLOOD_MAX_WAIT: Duration = Duration::from_secs(300);

/// The wait Telegram asks for when `error` is a FLOOD_WAIT that is worth waiting out (the
/// call's `fail_count`th failure); `None` for anything else.
pub(super) fn flood_wait(error: &InvocationError, fail_count: u32) -> Option<Duration> {
    match error {
        InvocationError::Rpc(r) if r.code == 420 && r.name.starts_with("FLOOD") && fail_count <= FLOOD_TRIES => {
            let wait = Duration::from_secs(u64::from(r.value?).max(1));
            (wait <= FLOOD_MAX_WAIT).then_some(wait)
        }
        _ => None,
    }
}

/// The decision for a call that failed for the `fail_count`th time, `since_reinit` after the
/// last reconnection made here.
pub(super) fn step(error: &InvocationError, fail_count: u32, since_reinit: Option<Duration>) -> Step {
    let recent = since_reinit.is_some_and(|d| d < REINIT_WINDOW);
    if fail_count != 1 {
        Step::Usual
    } else if error.is("CONNECTION_NOT_INITED") {
        if recent { Step::Retry } else { Step::Reconnect }
    } else if recent && matches!(error, InvocationError::Dropped(_)) {
        Step::Retry
    } else {
        Step::Usual
    }
}

/// The sender pool the policy reconnects; held weakly, as the pool owns the policy.
#[derive(Default)]
pub(super) struct Slot {
    pool: Mutex<Weak<SenderPoolFatHandle>>,
    last: Mutex<Option<Instant>>,
    /// Login steps running: their FLOOD_WAIT is not waited out (the login says "too many
    /// tries" instead).
    logging_in: AtomicU32,
}

impl Slot {
    pub(super) fn attach(&self, pool: &Arc<SenderPoolFatHandle>) {
        *self.pool.lock().unwrap_or_else(|e| e.into_inner()) = Arc::downgrade(pool);
    }

    /// Marks a login step for as long as the guard lives.
    pub(super) fn login(self: &Arc<Self>) -> LoginGuard {
        self.logging_in.fetch_add(1, Ordering::AcqRel);
        LoginGuard(Arc::clone(self))
    }
}

pub(super) struct LoginGuard(Arc<Slot>);

impl Drop for LoginGuard {
    fn drop(&mut self) {
        self.0.logging_in.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Policy {
    usual: Box<dyn RetryPolicy>,
    slot: Arc<Slot>,
}

impl RetryPolicy for Policy {
    fn should_retry(&self, ctx: &RetryContext) -> ControlFlow<(), Duration> {
        let mut last = self.slot.last.lock().unwrap_or_else(|e| e.into_inner());
        match step(&ctx.error, ctx.fail_count.get(), last.map(|t| t.elapsed())) {
            Step::Reconnect => {
                let pool = self.slot.pool.lock().unwrap_or_else(|e| e.into_inner()).upgrade();
                let Some((pool, dc)) = pool.and_then(|p| p.session.home_dc_id().ok().map(|dc| (p, dc))) else { return ControlFlow::Break(()) };
                log::info!("telegram: connection not initialised, connecting again to DC {dc}");
                *last = Some(Instant::now());
                // Queued before the call is sent again: that call opens the new connection.
                pool.disconnect_from_dc(dc);
                ControlFlow::Continue(RETRY_WAIT)
            }
            Step::Retry => ControlFlow::Continue(RETRY_WAIT),
            Step::Usual => {
                let login = self.slot.logging_in.load(Ordering::Acquire) > 0;
                match flood_wait(&ctx.error, ctx.fail_count.get()).filter(|_| !login) {
                    Some(wait) => {
                        // A little more than asked, so calls held together don't all come back at once.
                        let wait = wait + crate::client_id::jitter(Duration::from_millis(1000), 0.5);
                        log::info!("telegram: flood wait, sending again in {} s (try {})", wait.as_secs(), ctx.fail_count);
                        ControlFlow::Continue(wait)
                    }
                    None => self.usual.should_retry(ctx),
                }
            }
        }
    }
}

/// Puts the policy in front of `params`' own; the returned slot is attached to the pool once
/// it exists.
pub(super) fn wrap(params: &mut ConnectionParams) -> Arc<Slot> {
    let slot = Arc::new(Slot::default());
    let usual = std::mem::replace(&mut params.retry_policy, Box::new(NoRetries));
    params.retry_policy = Box::new(Policy { usual, slot: Arc::clone(&slot) });
    slot
}

#[cfg(test)]
mod tests {
    use super::*;
    use grammers_mtsender::RpcError;

    fn rpc(code: i32, name: &str) -> InvocationError {
        InvocationError::Rpc(RpcError { code, name: name.into(), value: None, caused_by: None })
    }

    fn flood(name: &str, secs: u32) -> InvocationError {
        InvocationError::Rpc(RpcError { code: 420, name: name.into(), value: Some(secs), caused_by: None })
    }

    #[test]
    fn flood_waits_are_waited_out_a_few_times() {
        assert_eq!(flood_wait(&flood("FLOOD_WAIT", 30), 1), Some(Duration::from_secs(30)));
        assert_eq!(flood_wait(&flood("FLOOD_PREMIUM_WAIT", 3), 2), Some(Duration::from_secs(3)));
        // 0 s still waits a moment.
        assert_eq!(flood_wait(&flood("FLOOD_WAIT", 0), 1), Some(Duration::from_secs(1)));
        assert_eq!(flood_wait(&flood("FLOOD_WAIT", 7), FLOOD_TRIES), Some(Duration::from_secs(7)));
        // Then the call fails.
        assert_eq!(flood_wait(&flood("FLOOD_WAIT", 7), FLOOD_TRIES + 1), None);
        // Too long to wait for, or not a flood.
        assert_eq!(flood_wait(&flood("FLOOD_WAIT", 3600), 1), None);
        assert_eq!(flood_wait(&flood("SLOWMODE_WAIT", 10), 1), None);
        assert_eq!(flood_wait(&rpc(420, "FLOOD_WAIT"), 1), None);
        assert_eq!(flood_wait(&rpc(400, "PEER_ID_INVALID"), 1), None);
    }

    #[test]
    fn login_steps_are_marked_while_they_run() {
        let slot = Arc::new(Slot::default());
        let a = slot.login();
        let b = slot.login();
        drop(a);
        assert_eq!(slot.logging_in.load(Ordering::Acquire), 1);
        drop(b);
        assert_eq!(slot.logging_in.load(Ordering::Acquire), 0);
    }

    #[test]
    fn not_inited_reconnects_once() {
        let e = rpc(400, "CONNECTION_NOT_INITED");
        assert_eq!(step(&e, 1, None), Step::Reconnect);
        assert_eq!(step(&e, 1, Some(Duration::from_secs(60))), Step::Reconnect);
        // Just reconnected (another call did): only sent again.
        assert_eq!(step(&e, 1, Some(Duration::from_secs(1))), Step::Retry);
        // Failing again after its retry: given up.
        assert_eq!(step(&e, 2, None), Step::Usual);
        // A call cut by the reconnection is sent again; otherwise a cut call isn't.
        let cut = InvocationError::Dropped("SenderPoolRunner was dropped during receive");
        assert_eq!(step(&cut, 1, Some(Duration::from_secs(1))), Step::Retry);
        assert_eq!(step(&cut, 1, None), Step::Usual);
        assert_eq!(step(&rpc(420, "FLOOD_WAIT"), 1, Some(Duration::from_secs(1))), Step::Usual);
        assert_eq!(step(&rpc(400, "PEER_ID_INVALID"), 1, None), Step::Usual);
    }
}
