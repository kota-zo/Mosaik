//! Group polls as instagram.com gives them. Its thread reads never carry the poll itself (no
//! answers, no counts, no IDs): only lines in the chat, of the kind `GROUP_POLL_XMAT`, in the
//! account's language:
//!
//! - "Ana created a poll: Tonight? +..." (the question, cut short);
//! - "Bo voted for "Yes" in the poll.";
//! - "Bo removed their vote for "Yes" in the poll.".
//!
//! Each line's sender is the person who acted. The lines are put back together here into one
//! poll per question: a card with its question, the answers people chose, how many chose each
//! and who, as Instagram's app shows it. The lines themselves are kept (so each is read once)
//! but not shown. An answer nobody chose isn't known, nor votes older than the history read.
//!
//! A vote brings the poll back to the bottom of the chat. Votes read before any "created"
//! line (it is further back in the history) wait in a poll with no question, which gives
//! them up to the real one once its line is read.

use rusqlite::params;
use serde_json::{Map, Value, json};

use super::{Ig, NET};
use crate::inbox::{HIDDEN, Inbox, ME, NewMessage};

/// In a poll put together from lines: `{at}`, when it was made (ms; 0 while its "created"
/// line isn't read). Its place in the chat moves with votes, this doesn't.
pub(crate) const LOG: &str = "com.omnichat.ig_poll_log";
/// In a kept vote line: `{answer, on}` (on: chosen; off: taken back).
const LINE: &str = "com.omnichat.ig_poll_line";
const START: &str = "org.matrix.msc3381.poll.start";

/// What a poll line says.
#[derive(Debug, PartialEq)]
pub(crate) enum Line {
    /// A poll made, with its question (may be empty).
    Made(String),
    /// An answer chosen.
    Vote(String),
    /// An answer taken back.
    Unvote(String),
}

/// Quotes around an answer, in Instagram's languages (opening, closing).
const QUOTES: &[(char, char)] = &[('«', '»'), ('“', '”'), ('„', '“'), ('"', '"'), ('‘', '’'), ('‹', '›'), ('»', '«')];

/// Words of a vote taken back, in Instagram's languages (the rest of a line with an answer is
/// a vote).
const TAKEN_BACK: &[&str] = &[
    "retiré", "annulé", "removed", "remove", "undid", "unvoted", "took back", "withdrew", "entfernt", "zurückgezogen",
    "zurückgenommen", "retiró", "quitó", "eliminó", "anuló", "rimosso", "ritirato", "tolto", "annullato", "removeu", "retirou",
    "cancelou", "desfez",
];

/// Reads a poll line (None: not one of the three, shown as it is).
pub(crate) fn line_of(words: &str) -> Option<Line> {
    let words = words.trim();
    for &(open, close) in QUOTES {
        let Some(start) = words.find(open) else { continue };
        let after = start + open.len_utf8();
        let Some(end) = words[after..].rfind(close).map(|e| after + e) else { continue };
        let answer = words[after..end].trim();
        if answer.is_empty() {
            continue;
        }
        let before = words[..start].to_lowercase();
        return Some(if TAKEN_BACK.iter().any(|w| before.contains(w)) { Line::Unvote(answer.to_string()) } else { Line::Vote(answer.to_string()) });
    }
    // No answer: a poll made, its question after the colon.
    let (_, question) = words.split_once(':').or_else(|| words.split_once('：'))?;
    let mut q = question.trim();
    for tail in ["+...", "+…", "+ ...", "+ …"] {
        q = q.strip_suffix(tail).unwrap_or(q).trim_end();
    }
    Some(Line::Made(q.to_string()))
}

/// A poll line's words (its text fragments, else Instagram's short words for it).
pub(crate) fn words_of(n: &Value) -> String {
    let words: String = n
        .pointer("/content/text_fragments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|f| f["plaintext"].as_str())
        .collect::<Vec<_>>()
        .join("");
    if words.trim().is_empty() {
        n.get("igd_snippet").and_then(Value::as_str).unwrap_or("").to_string()
    } else {
        words
    }
}

/// A poll as its lines leave it: question, answers in the order first chosen, and each
/// person's choice.
fn poll_content(question: &str, at: i64, answers: &[String], chosen: &[(String, Vec<String>)]) -> Value {
    let mut counts = Map::new();
    let mut who = Map::new();
    for a in answers {
        let voters: Vec<&String> = chosen.iter().filter(|(_, c)| c.contains(a)).map(|(s, _)| s).collect();
        counts.insert(a.clone(), json!(voters.len()));
        who.insert(a.clone(), json!(voters));
    }
    let mine: Vec<&String> = chosen.iter().find(|(s, _)| s == ME).map(|(_, c)| c.iter().collect()).unwrap_or_default();
    let voters = chosen.iter().filter(|(_, c)| !c.is_empty()).count();
    let most = chosen.iter().map(|(_, c)| c.len()).max().unwrap_or(1).max(1);
    let list: Vec<Value> = answers.iter().map(|a| json!({ "id": a, "org.matrix.msc1767.text": a })).collect();
    let title = if question.is_empty() { "📊".to_string() } else { format!("📊 {question}") };
    let body = std::iter::once(title).chain(answers.iter().map(|a| format!("• {a} ({})", counts[a]))).collect::<Vec<_>>().join("\n");
    json!({
        "msgtype": "m.text", "body": body,
        START: { "question": { "org.matrix.msc1767.text": question }, "kind": "org.matrix.msc3381.poll.disclosed", "max_selections": most, "answers": list },
        "com.omnichat.ig_poll": { "counts": counts, "mine": mine, "who": who, "voters": voters },
        LOG: { "at": at },
    })
}

impl Ig {
    /// Takes a poll line read for the first time; false when it isn't one (shown as it is).
    pub(super) fn poll_line(&self, room: &str, id: &str, n: &Value, sender: &str, mine: bool, ts: i64) -> bool {
        let Some(line) = line_of(&words_of(n)) else { return false };
        let who = if mine { ME.to_string() } else { Inbox::user_id(NET, sender) };
        // Whoever acted, named even when no longer in the group.
        if !mine && self.inbox.known_name(room, &who).is_none() {
            let s = n.get("sender").cloned().unwrap_or(Value::Null);
            let name = s["name"].as_str().filter(|x| !x.is_empty()).or_else(|| s.pointer("/user_dict/username").and_then(Value::as_str)).unwrap_or("");
            if !name.is_empty() {
                self.inbox.set_profile(&who, name, "");
            }
        }
        let hidden = |extra: Value| {
            let mut c = json!({ "msgtype": "m.notice", "body": words_of(n), HIDDEN: true });
            if !extra.is_null() {
                c[LINE] = extra;
            }
            self.inbox.add_message(NET, NewMessage { room, remote_id: id, remote_sender: if mine { "" } else { sender }, mine, ts, content: c, status: "sent", live: false });
        };
        let on = matches!(line, Line::Vote(_));
        match line {
            Line::Made(question) => {
                let content = poll_content(&question, ts, &[], &[]);
                self.inbox.add_message(NET, NewMessage { room, remote_id: id, remote_sender: if mine { "" } else { sender }, mine, ts, content, status: "sent", live: false });
                // Votes read before any poll line waited in a poll with no question: they go
                // to the poll they were made in, that one goes.
                for p in self.log_polls(room).into_iter().filter(|p| p.at == 0) {
                    if let Some((_, remote, _)) = self.inbox.remote_of(&p.event) {
                        self.inbox.update_content(room, &remote, |c| {
                            c[HIDDEN] = json!(true);
                            true
                        });
                    }
                }
                for p in self.log_polls(room) {
                    self.rebuild_poll(room, &p.event);
                }
            }
            Line::Vote(answer) | Line::Unvote(answer) => {
                hidden(json!({ "answer": answer, "on": on }));
                let poll = match self.log_polls(room).into_iter().filter(|p| p.at <= ts).max_by_key(|p| p.at) {
                    Some(p) => p.event,
                    None => {
                        // No poll line read before this vote: a poll waiting for its question.
                        let content = poll_content("", 0, &[], &[]);
                        let remote = format!("igpoll.{id}");
                        let Some(ev) = self.inbox.add_message(NET, NewMessage { room, remote_id: &remote, remote_sender: if mine { "" } else { sender }, mine, ts, content, status: "sent", live: false }) else { return true };
                        ev
                    }
                };
                self.rebuild_poll(room, &poll);
            }
        }
        true
    }

    /// The chat's polls put together from lines, by when they were made.
    fn log_polls(&self, room: &str) -> Vec<LogPoll> {
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare(&format!(
            "SELECT event_id, json_extract(content, '$.\"{LOG}\".at') FROM event WHERE room_id=? AND redacted=0 AND json_extract(content, '$.\"{LOG}\"') IS NOT NULL
               AND event_id NOT IN (SELECT event_id FROM hidden)"
        )) else {
            return vec![];
        };
        st.query_map([room], |r| Ok(LogPoll { event: r.get(0)?, at: r.get::<_, Option<i64>>(1)?.unwrap_or(0) }))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Counts a poll again from its vote lines (those between its making and the next poll's),
    /// and brings it down to its latest vote.
    fn rebuild_poll(&self, room: &str, poll: &str) {
        let Some((_, remote, _)) = self.inbox.remote_of(poll) else { return };
        let polls = self.log_polls(room);
        let at = polls.iter().find(|p| p.event == poll).map(|p| p.at).unwrap_or(0);
        let next = polls.iter().filter(|p| p.event != poll && p.at > at).map(|p| p.at).min().unwrap_or(i64::MAX);
        let lines: Vec<(String, String, bool, i64)> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(&format!(
                "SELECT sender, json_extract(content, '$.\"{LINE}\".answer'), json_extract(content, '$.\"{LINE}\".on'), ts
                   FROM event WHERE room_id=? AND redacted=0 AND ts>=? AND ts<? AND json_extract(content, '$.\"{LINE}\"') IS NOT NULL ORDER BY ts, rowid"
            )) else {
                return;
            };
            st.query_map(params![room, at, next], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, bool>(2)?, r.get(3)?))).map(|rows| rows.flatten().collect()).unwrap_or_default()
        };
        let mut answers: Vec<String> = vec![];
        let mut chosen: Vec<(String, Vec<String>)> = vec![];
        let latest = lines.iter().map(|l| l.3).max();
        for (who, answer, on, _) in lines {
            if !answers.contains(&answer) {
                answers.push(answer.clone());
            }
            let i = chosen.iter().position(|(s, _)| *s == who).unwrap_or_else(|| {
                chosen.push((who.clone(), vec![]));
                chosen.len() - 1
            });
            let c = &mut chosen[i].1;
            c.retain(|a| *a != answer);
            if on {
                c.push(answer);
            }
        }
        self.inbox.update_content(room, &remote, |c| {
            let question = c.pointer(&format!("/{START}/question/org.matrix.msc1767.text")).and_then(Value::as_str).unwrap_or("").to_string();
            let mut new = poll_content(&question, at, &answers, &chosen);
            if let Some(r) = c.get("m.relates_to") {
                new["m.relates_to"] = r.clone();
            }
            if *c == new {
                return false;
            }
            *c = new;
            true
        });
        if let Some(ts) = latest {
            self.inbox.poll_to_bottom(room, poll, ts);
        }
    }
}

struct LogPoll {
    event: String,
    at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_lines_are_read_in_any_language() {
        assert_eq!(line_of("lostinfarme a créé un sondage\u{a0}: Tu viens pour nouvelle ans? +..."), Some(Line::Made("Tu viens pour nouvelle ans?".into())));
        assert_eq!(line_of("zyrox_tbs a voté pour «\u{a0}Ouiii dispo 🛺\u{a0}» dans le sondage."), Some(Line::Vote("Ouiii dispo 🛺".into())));
        assert_eq!(line_of("emma a retiré son vote pour «\u{a0}Non, quitte le groupe 🫣\u{a0}» dans le sondage."), Some(Line::Unvote("Non, quitte le groupe 🫣".into())));
        assert_eq!(line_of("ana created a poll: Tonight?"), Some(Line::Made("Tonight?".into())));
        assert_eq!(line_of("bo voted for “Yes” in the poll."), Some(Line::Vote("Yes".into())));
        assert_eq!(line_of("bo removed their vote for \"Yes\" in the poll."), Some(Line::Unvote("Yes".into())));
        assert_eq!(line_of("bo hat für „Ja“ abgestimmt."), Some(Line::Vote("Ja".into())));
        assert_eq!(line_of("something else"), None);
    }

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    fn line(id: &str, who: &str, ts: i64, words: &str) -> Value {
        json!({ "node": { "id": id, "sender_fbid": who, "content_type": "GROUP_POLL_XMAT", "timestamp_ms": ts.to_string(),
            "sender": { "name": format!("Person {who}") },
            "content": { "__typename": "SlideMessageAdminText", "text_fragments": [{ "plaintext": words, "link_fragment": null }] } } })
    }

    /// Lines read newest page first: votes wait in a poll with no question, which takes the
    /// question once the older "created" line is read. One card is shown, nothing else.
    #[test]
    fn poll_lines_become_one_poll() {
        let dir = std::env::temp_dir().join(format!("omni-ig-poll-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = std::sync::Arc::new(Inbox::open(&dir, std::sync::Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox.clone(), 0);
        let (room, _) = inbox.room_for(NET, "1", "k|l", false, "Group");
        let page = |edges: Vec<Value>| json!({ "slide_messages": { "edges": edges } });
        // Newest page (newest first, as Instagram sends it).
        ig.add_nodes(&room, &page(vec![
            line("mid.4", "8", 4_000, "cy a voté pour «\u{a0}Oui\u{a0}» dans le sondage."),
            line("mid.3", "7", 3_000, "bo a retiré son vote pour «\u{a0}Oui\u{a0}» dans le sondage."),
            line("mid.2", "7", 2_000, "bo a voté pour «\u{a0}Oui\u{a0}» dans le sondage."),
        ]), false, true);
        // The older page, with the poll's making and a first vote.
        ig.add_nodes(&room, &page(vec![
            line("mid.1", "9", 1_500, "ana a voté pour «\u{a0}Non\u{a0}» dans le sondage."),
            line("mid.0", "9", 1_000, "ana a créé un sondage\u{a0}: Ce soir ? +..."),
        ]), false, false);
        let shown: Vec<(String, String, i64)> = {
            let db = inbox.db();
            let mut st = db.prepare("SELECT sender, content, ts FROM event WHERE room_id=? AND event_id NOT IN (SELECT event_id FROM hidden)").unwrap();
            st.query_map([&room], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().flatten().collect()
        };
        assert_eq!(shown.len(), 1, "{shown:?}");
        let (sender, c, ts) = &shown[0];
        let c: Value = serde_json::from_str(c).unwrap();
        assert_eq!(sender, &Inbox::user_id(NET, "9"));
        assert_eq!(*ts, 4_000);
        let v = crate::polls::view(&c, &[], ME).unwrap();
        assert_eq!(v["question"], "Ce soir ?");
        // Answers in the order they were first chosen.
        assert_eq!(v["answers"], json!([
            { "id": "Non", "text": "Non", "count": 1, "mine": false, "voters": [Inbox::user_id(NET, "9")] },
            { "id": "Oui", "text": "Oui", "count": 1, "mine": false, "voters": [Inbox::user_id(NET, "8")] },
        ]));
        assert_eq!((v["total"].as_i64(), v["voters_known"].as_bool()), (Some(2), Some(true)));
        assert_eq!(inbox.known_name(&room, &Inbox::user_id(NET, "8")).as_deref(), Some("Person 8"));
        // Read again: nothing changes.
        ig.add_nodes(&room, &page(vec![line("mid.4", "8", 4_000, "cy a voté pour «\u{a0}Oui\u{a0}» dans le sondage.")]), false, true);
        let n: i64 = inbox.db().query_row("SELECT count(*) FROM event WHERE room_id=? AND event_id NOT IN (SELECT event_id FROM hidden)", [&room], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_poll_counts_who_chose_what() {
        let c = poll_content("Q?", 5, &["A".into(), "B".into()], &[("@x".into(), vec!["A".into()]), (ME.into(), vec!["A".into()]), ("@y".into(), vec![])]);
        let v = crate::polls::view(&c, &[], ME).unwrap();
        assert_eq!(v["answers"][0]["count"], 2);
        assert_eq!(v["answers"][0]["voters"], json!(["@x", ME]));
        assert_eq!(v["answers"][1]["count"], 0);
        assert_eq!((v["total"].as_i64(), v["mine"].clone(), v["voters_known"].as_bool()), (Some(2), json!(["A"]), Some(true)));
    }
}
