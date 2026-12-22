//! The sending pace, as advice to the agent: nothing is ever refused here. Networks restrict
//! accounts that send like a bot; the agent learns how fast it is going and slows down itself.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The pace a fast person keeps, which the networks accept.
pub const RECOMMENDED: &str = "Recommended pace (networks restrict accounts that send like bots; nothing here blocks you): \
about 1 message every 2 seconds in a chat, at most ~30 per minute and ~300 per hour in all, \
at most ~10 new conversations (people never written to before) per hour, \
and never the same text to many different chats.";

#[derive(Default)]
pub struct Pace {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    sent: VecDeque<(Instant, String)>,
    last_in_chat: HashMap<String, Instant>,
    new_chats: VecDeque<Instant>,
    /// The chats a text went to, and when it last did.
    texts: HashMap<u64, (Instant, Vec<String>)>,
}

/// How long a text sent is remembered (the same one to many chats, over a day).
const TEXT_KEEP: Duration = Duration::from_secs(24 * 3600);

fn hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.trim().to_lowercase().hash(&mut h);
    h.finish()
}

impl Pace {
    /// A message sent to `chat` (its text, if any): the advice, when the pace is above the
    /// recommended one.
    pub fn sent(&self, chat: &str, text: Option<&str>) -> Option<String> {
        let now = Instant::now();
        let mut s = self.inner.lock().unwrap();
        while s.sent.front().is_some_and(|(t, _)| now.duration_since(*t) > Duration::from_secs(3600)) {
            s.sent.pop_front();
        }
        // A server that runs for months: what no longer counts goes.
        s.last_in_chat.retain(|_, t| now.duration_since(*t) < Duration::from_secs(60));
        s.texts.retain(|_, (t, _)| now.duration_since(*t) < TEXT_KEEP);
        let mut notes = vec![];
        if let Some(prev) = s.last_in_chat.insert(chat.to_string(), now)
            && now.duration_since(prev) < Duration::from_secs(2)
        {
            notes.push("several messages less than 2 s apart in this chat".to_string());
        }
        s.sent.push_back((now, chat.to_string()));
        let minute = s.sent.iter().filter(|(t, _)| now.duration_since(*t) <= Duration::from_secs(60)).count();
        let hour = s.sent.len();
        if minute > 30 {
            notes.push(format!("{minute} messages in the last minute (recommended: ≤30)"));
        }
        if hour > 300 {
            notes.push(format!("{hour} messages in the last hour (recommended: ≤300)"));
        }
        if let Some(text) = text.filter(|t| t.trim().len() >= 12) {
            let (at, chats) = s.texts.entry(hash(text)).or_insert_with(|| (now, vec![]));
            *at = now;
            if !chats.iter().any(|c| c == chat) {
                chats.push(chat.to_string());
            }
            if chats.len() > 5 {
                notes.push(format!("the same text went to {} different chats", chats.len()));
            }
        }
        advice(notes)
    }

    /// A conversation opened with someone (`start_chat`).
    pub fn new_chat(&self) -> Option<String> {
        let now = Instant::now();
        let mut s = self.inner.lock().unwrap();
        while s.new_chats.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(3600)) {
            s.new_chats.pop_front();
        }
        s.new_chats.push_back(now);
        let n = s.new_chats.len();
        advice(if n > 10 { vec![format!("{n} new conversations in the last hour (recommended: ≤10)")] } else { vec![] })
    }

    /// Messages sent in the last minute and hour.
    pub fn counts(&self) -> (usize, usize) {
        let now = Instant::now();
        let s = self.inner.lock().unwrap();
        let minute = s.sent.iter().filter(|(t, _)| now.duration_since(*t) <= Duration::from_secs(60)).count();
        let hour = s.sent.iter().filter(|(t, _)| now.duration_since(*t) <= Duration::from_secs(3600)).count();
        (minute, hour)
    }
}

fn advice(notes: Vec<String>) -> Option<String> {
    (!notes.is_empty()).then(|| {
        format!(
            "Pace note: {}. This is above the pace networks accept from a person and may get the account restricted. Slow down unless the user explicitly wants this.",
            notes.join("; ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_no_longer_counts_is_forgotten() {
        let p = Pace::default();
        for i in 0..6 {
            p.sent(&format!("c{i}"), Some("the very same text"));
        }
        assert!(p.sent("c6", Some("the very same text")).is_some_and(|n| n.contains("7 different chats")));
        {
            let mut s = p.inner.lock().unwrap();
            let Some(old) = Instant::now().checked_sub(TEXT_KEEP + Duration::from_secs(1)) else { return };
            s.texts.values_mut().for_each(|(t, _)| *t = old);
            s.last_in_chat.values_mut().for_each(|t| *t = old);
        }
        p.sent("new", Some("another text, longer"));
        let s = p.inner.lock().unwrap();
        assert_eq!((s.texts.len(), s.last_in_chat.len()), (1, 1));
    }
}
