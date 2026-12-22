//! The phone's own read receipts and the reactions that name a message not here yet. While
//! the offline messages are drained, receipts are dispatched at once while their messages
//! still wait in the library's batch, and a message can also come later with the history
//! sync. These events wait here, in memory, until their message is filed (then applied to
//! it), and are dropped after [`MAX_AGE`], or beyond [`MAX_WAITING`] of a kind (the oldest
//! first). Keyed by the message's WhatsApp ID alone: a person's chat may be filed under their
//! phone number or their LID, and the ID is the same under both.
//!
//! Adapted from zapfast (src/backend/worker/early_events.rs),
//! MIT, Copyright (c) 2026 Carmine Paolino, https://github.com/crmne/zapfast

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How long an event may wait for its message.
const MAX_AGE: Duration = Duration::from_secs(60 * 60);
/// How many events of a kind may wait.
const MAX_WAITING: usize = 512;

struct WaitingRead {
    id: String,
    queued: Instant,
}

/// A reaction, or its removal (an empty emoji), whose message is not here yet.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct WaitingReaction {
    pub(super) target: String,
    /// Its sender's JID ("" for the user).
    pub(super) sender: String,
    pub(super) from_me: bool,
    pub(super) emoji: String,
    /// When it was sent (ms): the newest per sender wins.
    pub(super) ts: i64,
}

#[derive(Default)]
pub(super) struct EarlyEvents {
    reads: VecDeque<WaitingRead>,
    reactions: VecDeque<(WaitingReaction, Instant)>,
}

impl EarlyEvents {
    fn prune(&mut self, now: Instant) {
        let old = |t: &Instant| now.saturating_duration_since(*t) > MAX_AGE;
        self.reads.retain(|r| !old(&r.queued));
        self.reactions.retain(|(_, t)| !old(t));
    }

    /// Keeps the phone's read of a message not here yet.
    pub(super) fn wait_read(&mut self, id: &str, now: Instant) {
        self.prune(now);
        if self.reads.iter().any(|r| r.id == id) {
            return;
        }
        if self.reads.len() >= MAX_WAITING {
            self.reads.pop_front();
        }
        self.reads.push_back(WaitingRead { id: id.to_owned(), queued: now });
    }

    /// Keeps a reaction to a message not here yet. A sender's newer reaction replaces an
    /// older one; an older one arriving late is ignored.
    pub(super) fn wait_reaction(&mut self, r: WaitingReaction, now: Instant) {
        self.prune(now);
        if let Some((w, t)) = self.reactions.iter_mut().find(|(w, _)| w.target == r.target && w.sender == r.sender && w.from_me == r.from_me) {
            if w.ts <= r.ts {
                *w = r;
                *t = now;
            }
            return;
        }
        if self.reactions.len() >= MAX_WAITING {
            self.reactions.pop_front();
        }
        self.reactions.push_back((r, now));
    }

    /// Whether the phone read this message before it was here.
    pub(super) fn take_read(&mut self, id: &str, now: Instant) -> bool {
        self.prune(now);
        let before = self.reads.len();
        self.reads.retain(|r| r.id != id);
        self.reads.len() != before
    }

    /// The reactions waiting for this message, oldest first.
    pub(super) fn take_reactions(&mut self, id: &str, now: Instant) -> Vec<WaitingReaction> {
        self.prune(now);
        let mut taken = vec![];
        self.reactions.retain(|(r, _)| {
            if r.target == id {
                taken.push(r.clone());
                false
            } else {
                true
            }
        });
        taken.sort_by_key(|r| r.ts);
        taken
    }

    pub(super) fn is_empty(&self) -> bool {
        self.reads.is_empty() && self.reactions.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reaction(sender: &str, emoji: &str, ts: i64) -> WaitingReaction {
        WaitingReaction { target: "M1".into(), sender: sender.into(), from_me: false, emoji: emoji.into(), ts }
    }

    #[test]
    fn a_read_waits_for_its_message_once() {
        let now = Instant::now();
        let mut e = EarlyEvents::default();
        e.wait_read("M1", now);
        e.wait_read("M1", now);
        assert!(!e.take_read("M2", now));
        assert!(e.take_read("M1", now));
        assert!(!e.take_read("M1", now));
        assert!(e.is_empty());
    }

    #[test]
    fn the_newest_reaction_of_each_sender_waits() {
        let now = Instant::now();
        let mut e = EarlyEvents::default();
        e.wait_reaction(reaction("a", "👍", 200), now);
        e.wait_reaction(reaction("a", "❤️", 100), now); // older, late: ignored
        e.wait_reaction(reaction("b", "😂", 150), now);
        e.wait_reaction(reaction("b", "", 160), now); // taken back
        assert_eq!(e.take_reactions("M1", now), vec![reaction("b", "", 160), reaction("a", "👍", 200)]);
        assert!(e.take_reactions("M1", now).is_empty());
    }

    #[test]
    fn old_and_extra_events_are_dropped() {
        let now = Instant::now();
        let mut e = EarlyEvents::default();
        e.wait_read("OLD", now);
        assert!(!e.take_read("OLD", now + MAX_AGE + Duration::from_secs(1)));
        for n in 0..MAX_WAITING + 1 {
            e.wait_read(&format!("M{n}"), now);
        }
        assert!(!e.take_read("M0", now), "the oldest went first");
        assert!(e.take_read(&format!("M{MAX_WAITING}"), now));
    }
}
