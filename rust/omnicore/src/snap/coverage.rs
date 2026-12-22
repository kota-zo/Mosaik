//! Which part of a chat was read from Snapchat, so that the hole between what an account's last
//! connection left and what a sync brings now is found and read.
//!
//! Snapchat's delta sync only brings the recent updates, and opening a chat reads its latest
//! window. Messages between that window and the older ones already here were never asked for:
//! scrolling up asks for what is older than the oldest message, which is past the hole.
//! Message IDs say nothing of it alone (a Snap once viewed is gone and leaves a gap in them), so
//! the ranges Snapchat answered for are kept.

use serde::{Deserialize, Serialize};

/// Ranges of message IDs read, both ends included, newest first, never touching.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Covered(Vec<(i64, i64)>);

impl Covered {
    pub(super) fn add(&mut self, lo: i64, hi: i64) {
        if lo > hi || hi <= 0 {
            return;
        }
        self.0.push((lo.max(1), hi));
        self.0.sort_unstable_by_key(|r| std::cmp::Reverse(r.1));
        let mut merged: Vec<(i64, i64)> = Vec::with_capacity(self.0.len());
        for &(lo, hi) in &self.0 {
            match merged.last_mut() {
                Some(last) if hi.saturating_add(1) >= last.0 => last.0 = last.0.min(lo),
                _ => merged.push((lo, hi)),
            }
        }
        self.0 = merged;
    }

    /// The newest message not read yet below `id` (itself included), if any.
    pub(super) fn next_below(&self, id: i64) -> Option<i64> {
        let next = self.0.iter().find(|r| r.0 <= id && id <= r.1).map_or(id, |r| r.0 - 1);
        (next > 0).then_some(next)
    }

    /// Where to read next to fill a hole above `oldest`, the oldest message here.
    pub(super) fn hole_above(&self, oldest: i64) -> Option<i64> {
        self.next_below(self.0.first()?.1).filter(|n| *n > oldest)
    }
}

/// What a window asked from `start` (`i64::MAX`: the latest) covered, from the lowest and
/// highest IDs it gave. An empty one says there is nothing at or below `start`, unless it held
/// messages that couldn't be read (`opaque` of them): then nothing is known, asked again later.
pub(super) fn window(start: i64, span: Option<(i64, i64)>, opaque: usize) -> Option<(i64, i64)> {
    match span {
        None if opaque > 0 => None,
        Some((lo, hi)) if start == i64::MAX => Some((lo, hi)),
        Some((lo, hi)) => Some((lo, hi.max(start))),
        None if start == i64::MAX => None,
        None => Some((1, start)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hole_between_two_windows_is_found_then_filled() {
        let mut c = Covered::default();
        assert_eq!(c.hole_above(5), None, "nothing read yet: nothing known");
        c.add(5, 40);
        c.add(100, 160);
        // Messages 41 to 99 were never asked for.
        assert_eq!(c.hole_above(5), Some(99));
        let (lo, hi) = window(99, Some((60, 97)), 0).unwrap();
        c.add(lo, hi);
        assert_eq!(c.hole_above(5), Some(59));
        // A page reaching into what was read joins the two.
        c.add(38, 59);
        assert_eq!(c.hole_above(5), None);
        assert_eq!(c, Covered(vec![(5, 160)]));
    }

    #[test]
    fn an_empty_page_ends_the_chat() {
        let mut c = Covered::default();
        c.add(100, 160);
        assert_eq!(c.hole_above(3), Some(99));
        let (lo, hi) = window(99, None, 0).unwrap();
        c.add(lo, hi);
        assert_eq!((c.hole_above(3), c.next_below(120)), (None, None));
        assert_eq!(window(i64::MAX, None, 0), None);
        // Messages were there but couldn't be read: not the start of the chat.
        assert_eq!(window(99, None, 2), None);
    }

    #[test]
    fn scrolling_up_goes_past_what_was_read() {
        let mut c = Covered::default();
        // 50 to 79 was read and held nothing to show: the oldest message here is 80.
        c.add(50, 90);
        assert_eq!(c.next_below(79), Some(49));
        assert_eq!(Covered::default().next_below(79), Some(79));
    }
}
