//! A call the phone runs for the computer (WhatsApp through the phone), heard and spoken on the
//! computer: its sound crosses the link, 20 ms of 16 kHz mono PCM at a time each way. The
//! computer sends its microphone; the phone answers each piece with the call's sound.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// 20 ms at 16 kHz.
pub(crate) const FRAME: usize = 320;
/// After a gap, the computer waits for 60 ms of the phone's sound before playing it again
/// (a late piece then doesn't cut the next one), and keeps 300 ms at most (no growing delay).
const PRIME: usize = 3 * FRAME;
const MAX: usize = 15 * FRAME;
/// The phone leaves a call's sound to the computer while it keeps sending its microphone.
const RELAYED_FOR: Duration = Duration::from_millis(1500);
/// A call placed or answered from the computer: ringing, then connecting, before its sound.
const WAIT_FOR_PC: Duration = Duration::from_secs(90);

#[derive(Default)]
pub(crate) struct Voice {
    st: Mutex<St>,
}

#[derive(Default)]
struct St {
    /// Computer: the phone's calls (seen in its changes).
    hosted: HashSet<String>,
    /// Computer: those placed or answered here, whose sound is the computer's.
    here: HashSet<String>,
    /// Computer: the phone's sound of each, waiting for the speakers (and whether it plays).
    heard: HashMap<String, (VecDeque<i16>, bool)>,
    /// Phone: the calls placed or answered from the computer (when), whose sound is the
    /// computer's...
    from_pc: HashMap<String, Instant>,
    /// ...and when the computer last sent its microphone for each.
    relayed: HashMap<String, Instant>,
}

impl Voice {
    fn st(&self) -> MutexGuard<'_, St> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Computer: a call change from the phone.
    pub fn seen(&self, id: &str, ended: bool) {
        let mut st = self.st();
        if ended {
            st.hosted.remove(id);
            st.here.remove(id);
            st.heard.remove(id);
        } else {
            st.hosted.insert(id.to_string());
        }
    }

    pub fn is_hosted(&self, id: &str) -> bool {
        self.st().hosted.contains(id)
    }

    /// Computer: this call was placed or answered here: its sound plays here.
    pub fn mine(&self, id: &str) {
        let mut st = self.st();
        st.hosted.insert(id.to_string());
        st.here.insert(id.to_string());
    }

    pub fn is_mine(&self, id: &str) -> bool {
        self.st().here.contains(id)
    }

    /// Computer: the phone's sound of a call, for the speakers.
    pub fn heard(&self, id: &str, pcm: &[u8]) {
        let mut st = self.st();
        if !st.here.contains(id) {
            return;
        }
        let (q, _) = st.heard.entry(id.to_string()).or_default();
        q.extend(pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        while q.len() > MAX {
            q.pop_front();
        }
    }

    /// Computer: `n` samples for the speakers (silence while too little has come).
    pub fn take(&self, id: &str, n: usize) -> Vec<u8> {
        let mut st = self.st();
        let (q, playing) = st.heard.entry(id.to_string()).or_default();
        if !*playing && q.len() >= PRIME {
            *playing = true;
        }
        let mut out = Vec::with_capacity(n * 2);
        if *playing {
            let k = n.min(q.len());
            for s in q.drain(..k) {
                out.extend_from_slice(&s.to_le_bytes());
            }
            if k < n {
                *playing = false;
            }
        }
        out.resize(n * 2, 0);
        out
    }

    /// Phone: the computer sent its microphone for this call.
    pub fn relayed_now(&self, id: &str) {
        let mut st = self.st();
        let now = Instant::now();
        st.relayed.retain(|_, t| now.duration_since(*t) < Duration::from_secs(60));
        st.relayed.insert(id.to_string(), now);
    }

    /// Phone: this call was placed or answered from the computer.
    pub fn from_pc(&self, id: &str) {
        let mut st = self.st();
        st.from_pc.retain(|_, t| t.elapsed() < Duration::from_secs(6 * 3600));
        st.from_pc.insert(id.to_string(), Instant::now());
    }

    /// Phone: the computer has this call's sound (the phone's own speaker and microphone
    /// don't): it sends its microphone, or it placed or answered the call a moment ago and its
    /// sound hasn't started yet. A computer gone quiet for a while gives the call back.
    pub fn is_relayed(&self, id: &str) -> bool {
        let st = self.st();
        match (st.relayed.get(id), st.from_pc.get(id)) {
            (Some(t), _) => t.elapsed() < RELAYED_FOR,
            (None, Some(t)) => t.elapsed() < WAIT_FOR_PC,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm(v: i16, n: usize) -> Vec<u8> {
        (0..n).flat_map(|_| v.to_le_bytes()).collect()
    }

    #[test]
    fn the_computer_plays_only_its_own_calls_after_a_short_wait() {
        let v = Voice::default();
        v.seen("c", false);
        assert!(v.is_hosted("c") && !v.is_mine("c"));
        // Not placed here: the phone's sound isn't kept.
        v.heard("c", &pcm(5, FRAME));
        v.mine("c");
        assert_eq!(v.take("c", FRAME), pcm(0, FRAME));
        v.heard("c", &pcm(7, FRAME));
        v.heard("c", &pcm(7, FRAME));
        // 40 ms in: still waiting.
        assert_eq!(v.take("c", FRAME), pcm(0, FRAME));
        v.heard("c", &pcm(7, FRAME));
        assert_eq!(v.take("c", FRAME), pcm(7, FRAME));
        v.seen("c", true);
        assert!(!v.is_hosted("c") && !v.is_mine("c"));
    }

    #[test]
    fn the_phone_leaves_the_sound_to_the_computer_while_it_sends() {
        let v = Voice::default();
        assert!(!v.is_relayed("c"));
        v.relayed_now("c");
        assert!(v.is_relayed("c"));
        // Placed from the computer, before its sound starts.
        v.from_pc("d");
        assert!(v.is_relayed("d"));
    }
}
