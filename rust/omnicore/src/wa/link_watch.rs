//! Notices a link that is still open but no longer carries anything. After a sleep, or a
//! network change underneath it, a TCP connection can stay established while nothing arrives,
//! and a write into it can wait forever for buffer space. whatsapp-rust's keepalive pings
//! through that same write, and its deadline only starts once the write is done: a wedged
//! write silences the keepalive and its watchdog alike (no error, no reconnection). The
//! library pings an idle link every 15 to 30 seconds, so the answers alone keep the count of
//! received frames moving: a count that stands still means the link is dead.
//!
//! Adapted from zapfast (src/backend/worker/link_watch.rs),
//! MIT, Copyright (c) 2026 Carmine Paolino, https://github.com/crmne/zapfast

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Client, Wa};

/// Between two checks. (Its clock stops while the phone sleeps: it never wakes it.)
const CHECK_EVERY: Duration = Duration::from_secs(15);
/// Longest a connected link may go without receiving a single frame.
const SILENCE_LIMIT: Duration = Duration::from_secs(120);

#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Healthy,
    /// Nothing arrived for this long.
    Silent(Duration),
    /// Still said connected, but the client's socket is gone.
    SocketLost,
}

#[derive(Default)]
struct LinkWatch {
    last_check: Option<Instant>,
    /// The received-frame count, and when it was first seen at that value.
    frames: Option<(u64, Instant)>,
    /// The socket was already gone at the last check.
    lost: bool,
}

impl LinkWatch {
    /// `frames`: the frames received so far while connected, None otherwise.
    fn check(&mut self, now: Instant, frames: Option<u64>, socket: bool) -> Verdict {
        // The app was frozen since the last check: the keepalive was too, so the silence
        // says nothing yet.
        let frozen = self.last_check.replace(now).is_some_and(|t| now.saturating_duration_since(t) > CHECK_EVERY * 3);
        let Some(frames) = frames else {
            (self.frames, self.lost) = (None, false);
            return Verdict::Healthy;
        };
        if !socket {
            // Twice in a row: at the first, the disconnection may just be on its way.
            if std::mem::replace(&mut self.lost, true) {
                self.lost = false;
                self.frames = Some((frames, now));
                return Verdict::SocketLost;
            }
            return Verdict::Healthy;
        }
        self.lost = false;
        match self.frames {
            Some((seen, since)) if seen == frames && !frozen => {
                let quiet = now.saturating_duration_since(since);
                if quiet >= SILENCE_LIMIT {
                    self.frames = Some((frames, now));
                    return Verdict::Silent(quiet);
                }
            }
            _ => self.frames = Some((frames, now)),
        }
        Verdict::Healthy
    }
}

impl Wa {
    /// Watches this client's link until it is replaced or let go.
    pub(super) fn watch_link(&self, client: &Arc<Client>) {
        let (inner, client) = (Arc::downgrade(&self.inner), Arc::downgrade(client));
        tokio::spawn(async move {
            let mut watch = LinkWatch::default();
            loop {
                tokio::time::sleep(CHECK_EVERY).await;
                let (Some(inner), Some(client)) = (inner.upgrade(), client.upgrade()) else { return };
                let connected = {
                    let i = inner.lock().unwrap_or_else(|e| e.into_inner());
                    if !i.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, &client)) {
                        return;
                    }
                    i.connected
                };
                match watch.check(Instant::now(), connected.then(|| client.stats().frames_received), client.is_socket_connected()) {
                    Verdict::Healthy => continue,
                    Verdict::Silent(quiet) => log::warn!("whatsapp: nothing received for {} s, reconnecting", quiet.as_secs()),
                    Verdict::SocketLost => log::warn!("whatsapp: the socket is gone, reconnecting"),
                }
                client.reconnect_immediately().await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_silent_link_is_dropped() {
        let (mut w, mut now) = (LinkWatch::default(), Instant::now());
        for frames in 0..50 {
            assert_eq!(w.check(now, Some(frames), true), Verdict::Healthy);
            now += CHECK_EVERY;
        }
        // The same count from now on.
        let start = now;
        while now < start + SILENCE_LIMIT {
            assert_eq!(w.check(now, Some(99), true), Verdict::Healthy);
            now += CHECK_EVERY;
        }
        assert_eq!(w.check(now, Some(99), true), Verdict::Silent(SILENCE_LIMIT));
        // Asked once, then a full delay again; disconnected: nothing to watch.
        assert_eq!(w.check(now + CHECK_EVERY, Some(99), true), Verdict::Healthy);
        assert_eq!(w.check(now + CHECK_EVERY * 2, None, false), Verdict::Healthy);
    }

    #[test]
    fn a_frozen_app_gives_the_keepalive_its_chance() {
        let (mut w, now) = (LinkWatch::default(), Instant::now());
        assert_eq!(w.check(now, Some(1), true), Verdict::Healthy);
        assert_eq!(w.check(now + SILENCE_LIMIT * 5, Some(1), true), Verdict::Healthy);
    }

    #[test]
    fn a_lost_socket_is_confirmed_once() {
        let (mut w, now) = (LinkWatch::default(), Instant::now());
        assert_eq!(w.check(now, Some(1), false), Verdict::Healthy);
        assert_eq!(w.check(now + CHECK_EVERY, Some(2), false), Verdict::SocketLost);
    }
}
