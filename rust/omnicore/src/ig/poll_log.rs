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
//! A line doesn't say which poll it is about (its `link_fragment` holds only a link to whoever
//! acted, in the replies read so far; another link is kept with the line, see [link_of]). A vote goes to the poll that already has its
//! answer, whenever it was made ([assign]); a new answer to the latest poll made before it.
//! Each kept line holds the poll it was given to, given again whenever a poll line is read
//! (a "created" line read later, further back in the history, can change it).
//!
//! A vote brings its poll down to its time in the chat. Votes with no poll made before them
//! (its "created" line is further back in the history) wait in a poll with no question, which
//! gives them up to the real one once its line is read. A card below its "created" line is
//! not taken for unsent when a page covering its place doesn't hold that line.

use rusqlite::params;
use serde_json::{Map, Value, json};

use super::{Ig, NET};
use crate::inbox::{HIDDEN, Inbox, ME, NewMessage};

/// In a poll put together from lines: `{at, link}`, when it was made (ms; 0 while its
/// "created" line isn't read) and its line's link ([link_of]). Its place in the chat moves
/// with votes, this doesn't.
pub(crate) const LOG: &str = "com.omnichat.ig_poll_log";
/// In a kept vote line: `{answer, on, poll, link}` (on: chosen; off: taken back; poll: the
/// message ID of the poll it was given to).
const LINE: &str = "com.omnichat.ig_poll_line";
/// Instagram's polls have at most this many answers.
const MAX_ANSWERS: usize = 4;
/// Set once the kept lines of every chat were given to their polls by answer: before, a vote
/// went to the latest poll made before it, and two polls' answers ended up in one card.
const BY_ANSWER: &str = "ig.poll_log.by_answer";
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

/// Words of a poll made, in Instagram's languages: a line with one of them before its colon is
/// a poll's question, even when the question itself has quotes.
const MADE: &[&str] = &["créé", "created", "started", "erstellt", "gestartet", "creó", "creado", "creato", "criou", "criado"];

/// Reads a poll line (None: not one of the three, shown as it is). `actor`: the name the line
/// starts with, whose own words say nothing of what was done.
pub(crate) fn line_by(words: &str, actor: &str) -> Option<Line> {
    let words = words.trim();
    let words = words.strip_prefix(actor.trim()).filter(|w| !w.trim().is_empty()).unwrap_or(words).trim();
    if let Some((before, _)) = words.split_once([':', '：'])
        && !QUOTES.iter().any(|(open, _)| before.contains(*open))
        && MADE.iter().any(|w| before.to_lowercase().contains(w))
    {
        return made(words);
    }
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
    made(words)
}

/// A poll made: its question after the colon.
fn made(words: &str) -> Option<Line> {
    let (_, question) = words.split_once(':').or_else(|| words.split_once('：'))?;
    let mut q = question.trim();
    for tail in ["+...", "+…", "+ ...", "+ …"] {
        q = q.strip_suffix(tail).unwrap_or(q).trim_end();
    }
    Some(Line::Made(q.to_string()))
}

/// The name a poll line starts with: its first words when they link to a person.
fn actor_of(n: &Value) -> &str {
    n.pointer("/content/text_fragments/0")
        .filter(|f| f.pointer("/link_fragment/uri").and_then(Value::as_str).is_some_and(|u| u.starts_with("instagram://user")))
        .and_then(|f| f["plaintext"].as_str())
        .or_else(|| n.pointer("/sender/name").and_then(Value::as_str))
        .unwrap_or("")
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

/// The link of a poll line, other than a person's (`link_fragment.uri` of its words; the
/// only links seen there so far are `instagram://user?username=...`, on the name of whoever
/// acted). Kept with the line: told apart by it only when each poll's own differs ([assign]).
pub(crate) fn link_of(n: &Value) -> Option<String> {
    n.pointer("/content/text_fragments")?
        .as_array()?
        .iter()
        .filter_map(|f| f.pointer("/link_fragment/uri").and_then(Value::as_str))
        .find(|u| !u.is_empty() && !u.starts_with("instagram://user"))
        .map(String::from)
}

/// A vote line as [assign] reads it.
struct Said<'a> {
    answer: &'a str,
    ts: i64,
    link: Option<&'a str>,
    who: &'a str,
    on: bool,
}

/// Which poll each vote line is about, lines oldest first; polls are (made at, link). None:
/// no poll made before the line is known, so it goes to the one waiting for its question
/// (made before all those known).
///
/// - A link the line shares with a poll made before it, when the polls' links tell them apart
///   (at least two, all different): that poll.
/// - An answer already seen in a poll (or in the waiting one): that poll, whenever the other
///   polls were made; seen in several ("Oui" in two polls), the latest of them. Unless the
///   line can't be that poll's: a vote for an answer its sender already chose there, an
///   answer taken back they hadn't chosen there; chosen again where they had it, it goes to
///   a newer poll without it.
/// - A new answer: the latest poll made before the line with room for one more; all full,
///   the latest. (A
///   poll's answer first chosen after a newer poll was made goes to the newer one, and a
///   newer poll's answer that an older one also has, chosen by someone who hadn't, to the
///   older one until the newer one has it: the lines can't tell.)
fn assign(polls: &[(i64, Option<String>)], lines: &[Said]) -> Vec<Option<usize>> {
    let links: Vec<&str> = polls.iter().filter_map(|p| p.1.as_deref()).collect();
    let by_link = links.len() >= 2 && links.iter().enumerate().all(|(i, l)| !links[..i].contains(l));
    let at = |p: Option<usize>| p.map_or(i64::MIN, |i| polls[i].0);
    let slot = |p: Option<usize>| p.map_or(polls.len(), |i| i);
    // Per poll (the waiting one last): its answers, and who has chosen what.
    let mut known: Vec<Vec<&str>> = vec![vec![]; polls.len() + 1];
    let mut chosen: Vec<Vec<(&str, &str)>> = vec![vec![]; polls.len() + 1];
    let mut given = Vec::with_capacity(lines.len());
    for l in lines {
        let made: Vec<usize> = (0..polls.len()).filter(|&i| polls[i].0 <= l.ts).collect();
        let linked = l.link.filter(|_| by_link).and_then(|k| made.iter().copied().find(|&i| polls[i].1.as_deref() == Some(k)));
        let poll = if linked.is_some() {
            linked
        } else if made.is_empty() {
            None
        } else {
            let mut holders: Vec<Option<usize>> = made.iter().map(|&i| Some(i)).collect();
            holders.push(None);
            holders.retain(|&p| known[slot(p)].contains(&l.answer));
            let fits = |p: &Option<usize>| chosen[slot(*p)].contains(&(l.who, l.answer)) != l.on;
            let fitting = holders.iter().copied().filter(fits).max_by_key(|&p| at(p));
            let newest = |among: &mut dyn Iterator<Item = usize>| {
                let among: Vec<usize> = among.collect();
                among.iter().copied().filter(|&i| known[i].len() < MAX_ANSWERS).max_by_key(|&i| polls[i].0).or_else(|| among.iter().copied().max_by_key(|&i| polls[i].0))
            };
            match fitting {
                Some(p) => p,
                None if holders.is_empty() => newest(&mut made.iter().copied()),
                // Chosen again by someone who has it in every poll having it: a newer poll
                // without it (else the same vote read twice, or a line taken back missed).
                None if l.on => {
                    let latest = holders.iter().copied().max_by_key(|&p| at(p)).flatten();
                    newest(&mut made.iter().copied().filter(|&i| polls[i].0 > at(latest))).or(latest)
                }
                None => holders.iter().copied().max_by_key(|&p| at(p)).flatten(),
            }
        };
        let s = slot(poll);
        if !known[s].contains(&l.answer) {
            known[s].push(l.answer);
        }
        chosen[s].retain(|c| *c != (l.who, l.answer));
        if l.on {
            chosen[s].push((l.who, l.answer));
        }
        given.push(poll);
    }
    given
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
    /// The page's poll lines are then given to their polls ([Ig::settle_polls]).
    pub(super) fn poll_line(&self, room: &str, id: &str, n: &Value, sender: &str, mine: bool, ts: i64) -> bool {
        let Some(line) = line_by(&words_of(n), actor_of(n)) else { return false };
        let who = if mine { ME.to_string() } else { Inbox::user_id(NET, sender) };
        // Whoever acted, named even when no longer in the group.
        if !mine && self.inbox.known_name(room, &who).is_none() {
            let s = n.get("sender").cloned().unwrap_or(Value::Null);
            let name = s["name"].as_str().filter(|x| !x.is_empty()).or_else(|| s.pointer("/user_dict/username").and_then(Value::as_str)).unwrap_or("");
            if !name.is_empty() {
                self.inbox.set_profile(&who, name, "");
            }
        }
        let link = link_of(n);
        let on = matches!(line, Line::Vote(_));
        let content = match line {
            Line::Made(question) => {
                let mut c = poll_content(&question, ts, &[], &[]);
                if let Some(l) = &link {
                    c[LOG]["link"] = json!(l);
                }
                c
            }
            Line::Vote(answer) | Line::Unvote(answer) => {
                json!({ "msgtype": "m.notice", "body": words_of(n), HIDDEN: true, LINE: { "answer": answer, "on": on, "link": link } })
            }
        };
        self.inbox.add_message(NET, NewMessage { room, remote_id: id, remote_sender: if mine { "" } else { sender }, mine, ts, content, status: "sent", live: false });
        true
    }

    /// The message IDs of the chat's poll cards whose "created" line is out of a page's span
    /// (`from`..=`to`): their cards sit at their latest vote, maybe inside it, and are not
    /// unsent for missing from the page.
    pub(super) fn polls_made_outside(&self, room: &str, from: i64, to: i64) -> Vec<String> {
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare(&format!(
            "SELECT r.remote_id FROM event e JOIN rs_message r ON r.event_id=e.event_id
               WHERE e.room_id=?1 AND e.redacted=0 AND json_extract(e.content, '$.\"{LOG}\"') IS NOT NULL
               AND NOT (COALESCE(json_extract(e.content, '$.\"{LOG}\".at'), 0) BETWEEN ?2 AND ?3)"
        )) else {
            return vec![];
        };
        st.query_map(params![room, from, to], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// A poll's "created" line read again after its card was taken for unsent (a newer page
    /// covered the card's place, moved down to a vote, without its line; before
    /// [Ig::polls_made_outside]): the card is back, counted again by [Ig::settle_polls].
    pub(super) fn poll_card_again(&self, room: &str, id: &str, n: &Value, ts: i64) -> bool {
        let Some(Line::Made(question)) = line_by(&words_of(n), actor_of(n)) else { return false };
        let Some(event) = self.inbox.event_of(room, id) else { return false };
        let db = self.inbox.db();
        let mut c = poll_content(&question, ts, &[], &[]);
        if let Some(l) = link_of(n) {
            c[LOG]["link"] = json!(l);
        }
        let back = db.execute("UPDATE event SET redacted=0, content=?2, ts=?3 WHERE event_id=?1 AND redacted=1", params![event, c.to_string(), ts]).unwrap_or(0) > 0;
        if back {
            let _ = db.execute("DELETE FROM deleted_kept WHERE event_id=?", [&event]);
        }
        back
    }

    /// Once: the kept lines of every chat given to their polls by answer, each card counted
    /// again and put back at its own latest line ([BY_ANSWER]). Cards taken for unsent (see
    /// [Ig::poll_card_again]) come back from what was kept of them (others' polls; one's own
    /// come back when their line is read again).
    pub(super) fn settle_old_polls(&self) {
        if self.inbox.setting(BY_ANSWER).is_some() {
            return;
        }
        {
            let db = self.inbox.db();
            let _ = db.execute_batch(&format!(
                "UPDATE event SET redacted=0, content=(SELECT k.content FROM deleted_kept k WHERE k.event_id=event.event_id)
                   WHERE redacted=1 AND event_id IN (SELECT event_id FROM deleted_kept WHERE content LIKE '%{LOG}%' AND json_extract(content, '$.\"{LOG}\"') IS NOT NULL);
                 DELETE FROM deleted_kept WHERE event_id IN (SELECT event_id FROM event WHERE redacted=0) AND content LIKE '%{LOG}%' AND json_extract(content, '$.\"{LOG}\"') IS NOT NULL;"
            ));
        }
        let rooms: Vec<String> = {
            let db = self.inbox.db();
            let Ok(mut st) = db.prepare(&format!("SELECT DISTINCT room_id FROM event WHERE content LIKE '%{LINE}%' AND json_extract(content, '$.\"{LINE}\"') IS NOT NULL")) else { return };
            st.query_map([], |r| r.get(0)).map(|rows| rows.flatten().collect()).unwrap_or_default()
        };
        for room in &rooms {
            self.settle_polls(room);
        }
        if !rooms.is_empty() {
            log::info!("instagram: polls of {} chat(s) put back together by answer", rooms.len());
        }
        self.inbox.set_setting(BY_ANSWER, "1");
    }

    /// Gives each kept vote line of the chat to its poll ([assign]) and counts every poll again
    /// from its own lines. The poll waiting for its question is made when lines need it and
    /// goes when none do.
    pub(super) fn settle_polls(&self, room: &str) {
        let polls = self.log_polls(room);
        let lines = self.vote_lines(room);
        let (real, waiting): (Vec<&LogPoll>, Vec<&LogPoll>) = polls.iter().partition(|p| p.at > 0);
        let given = assign(
            &real.iter().map(|p| (p.at, p.link.clone())).collect::<Vec<_>>(),
            &lines.iter().map(|l| Said { answer: &l.answer, ts: l.ts, link: l.link.as_deref(), who: &l.who, on: l.on }).collect::<Vec<_>>(),
        );
        // The waiting poll: the one kept, else one made for the first line needing it. Any
        // other (several were kept before) goes.
        let first_orphan = given.iter().position(Option::is_none);
        let mut wait: Option<(String, String, i64)> = None;
        let mut gone: Vec<&LogPoll> = vec![];
        for p in &waiting {
            if first_orphan.is_some() && wait.is_none() {
                wait = Some((p.event.clone(), p.remote.clone(), 0));
            } else {
                gone.push(p);
            }
        }
        if let (Some(i), None) = (first_orphan, &wait) {
            let l = &lines[i];
            // Named after that line; once more with the time when such a poll went before.
            for remote in [format!("igpoll.{}", l.remote), format!("igpoll.{}.{}", l.remote, crate::inbox::now_ms())] {
                let content = poll_content("", 0, &[], &[]);
                if let Some(ev) = self.inbox.add_message(NET, NewMessage { room, remote_id: &remote, remote_sender: &l.remote_sender, mine: l.mine, ts: l.ts, content, status: "sent", live: false }) {
                    wait = Some((ev, remote, 0));
                    break;
                }
            }
        }
        for p in gone {
            self.inbox.update_content(room, &p.remote, |c| {
                c[HIDDEN] = json!(true);
                true
            });
        }
        // Each line's poll, kept with it.
        let target = |g: &Option<usize>| match g {
            Some(i) => Some(real[*i].remote.as_str()),
            None => wait.as_ref().map(|w| w.1.as_str()),
        };
        for (l, g) in lines.iter().zip(&given) {
            let Some(t) = target(g) else { continue };
            if l.poll.as_deref() != Some(t) {
                self.inbox.update_content(room, &l.remote, |c| {
                    c[LINE]["poll"] = json!(t);
                    true
                });
            }
        }
        let cards = real.iter().map(|p| (p.event.as_str(), p.remote.as_str(), p.at)).chain(wait.as_ref().map(|w| (w.0.as_str(), w.1.as_str(), w.2)));
        for (event, remote, at) in cards {
            let own: Vec<&VoteLine> = lines.iter().zip(&given).filter(|(_, g)| target(g) == Some(remote)).map(|(l, _)| l).collect();
            self.rebuild_poll(room, event, remote, at, &own);
        }
    }

    /// The chat's polls put together from lines, as they were made (the waiting one first).
    fn log_polls(&self, room: &str) -> Vec<LogPoll> {
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare(&format!(
            "SELECT e.event_id, r.remote_id, json_extract(e.content, '$.\"{LOG}\".at'), json_extract(e.content, '$.\"{LOG}\".link')
               FROM event e JOIN rs_message r ON r.event_id=e.event_id
               WHERE e.room_id=? AND e.redacted=0 AND json_extract(e.content, '$.\"{LOG}\"') IS NOT NULL
               AND e.event_id NOT IN (SELECT event_id FROM hidden) ORDER BY 3, e.rowid"
        )) else {
            return vec![];
        };
        st.query_map([room], |r| Ok(LogPoll { event: r.get(0)?, remote: r.get(1)?, at: r.get::<_, Option<i64>>(2)?.unwrap_or(0), link: r.get(3)? }))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// The chat's kept vote lines, oldest first.
    fn vote_lines(&self, room: &str) -> Vec<VoteLine> {
        let db = self.inbox.db();
        let Ok(mut st) = db.prepare(&format!(
            "SELECT r.remote_id, r.remote_sender, e.sender, json_extract(e.content, '$.\"{LINE}\".answer'), json_extract(e.content, '$.\"{LINE}\".on'),
                    json_extract(e.content, '$.\"{LINE}\".poll'), json_extract(e.content, '$.\"{LINE}\".link'), e.ts
               FROM event e JOIN rs_message r ON r.event_id=e.event_id
               WHERE e.room_id=? AND e.redacted=0 AND json_extract(e.content, '$.\"{LINE}\"') IS NOT NULL ORDER BY e.ts, e.rowid"
        )) else {
            return vec![];
        };
        st.query_map([room], |r| {
            let sender: String = r.get(2)?;
            Ok(VoteLine {
                remote: r.get(0)?,
                remote_sender: r.get(1)?,
                mine: sender == ME,
                who: sender,
                answer: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                on: r.get::<_, Option<bool>>(4)?.unwrap_or(true),
                poll: r.get(5)?,
                link: r.get(6)?,
                ts: r.get(7)?,
            })
        })
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Counts a poll again from its own vote lines (oldest first), and puts it at the latest of
    /// them (where it was made, with none).
    fn rebuild_poll(&self, room: &str, event: &str, remote: &str, at: i64, lines: &[&VoteLine]) {
        let mut answers: Vec<String> = vec![];
        let mut chosen: Vec<(String, Vec<String>)> = vec![];
        for l in lines {
            if !answers.contains(&l.answer) {
                answers.push(l.answer.clone());
            }
            let i = chosen.iter().position(|(s, _)| *s == l.who).unwrap_or_else(|| {
                chosen.push((l.who.clone(), vec![]));
                chosen.len() - 1
            });
            let c = &mut chosen[i].1;
            c.retain(|a| *a != l.answer);
            if l.on {
                c.push(l.answer.clone());
            }
        }
        self.inbox.update_content(room, remote, |c| {
            let question = c.pointer(&format!("/{START}/question/org.matrix.msc1767.text")).and_then(Value::as_str).unwrap_or("").to_string();
            let mut new = poll_content(&question, at, &answers, &chosen);
            if let Some(l) = c.pointer(&format!("/{LOG}/link")).filter(|l| !l.is_null()) {
                new[LOG]["link"] = l.clone();
            }
            if let Some(r) = c.get("m.relates_to") {
                new["m.relates_to"] = r.clone();
            }
            if *c == new {
                return false;
            }
            *c = new;
            true
        });
        let place = lines.iter().map(|l| l.ts).max().unwrap_or(at).max(at);
        if place > 0 {
            self.inbox.poll_to_time(room, event, place);
        }
    }
}

struct LogPoll {
    event: String,
    remote: String,
    at: i64,
    link: Option<String>,
}

/// A kept vote line.
struct VoteLine {
    remote: String,
    remote_sender: String,
    mine: bool,
    /// Its sender, as the app names them.
    who: String,
    answer: String,
    on: bool,
    /// The poll it was last given to (its message ID); none before polls were given by answer.
    poll: Option<String>,
    link: Option<String>,
    ts: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_of(words: &str) -> Option<Line> {
        line_by(words, "")
    }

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
        // A question with quotes is a question, not a vote; a name's words are not the line's.
        assert_eq!(line_of("Ana created a poll: Do we watch “Dune”?"), Some(Line::Made("Do we watch “Dune”?".into())));
        assert_eq!(line_of("ana a créé un sondage\u{a0}: On regarde «\u{a0}Dune\u{a0}» ?"), Some(Line::Made("On regarde «\u{a0}Dune\u{a0}» ?".into())));
        assert_eq!(line_by("Removed User voted for “Yes” in the poll.", "Removed User"), Some(Line::Vote("Yes".into())));
        assert_eq!(line_of("bo voted for “Dune: Part Two” in the poll."), Some(Line::Vote("Dune: Part Two".into())));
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

    /// A vote, each by someone else.
    fn a(answer: &'static str, ts: i64) -> Said<'static> {
        Said { answer, ts, link: None, who: Box::leak(format!("@{ts}").into_boxed_str()), on: true }
    }
    fn by(who: &'static str, answer: &'static str, ts: i64) -> Said<'static> {
        Said { answer, ts, link: None, who, on: true }
    }

    #[test]
    fn votes_go_to_the_poll_with_their_answer() {
        let polls = vec![(100, None), (200, None)];
        let lines = vec![
            a("A1", 110),
            a("A2", 120),
            // After the second poll was made: a new answer is the newest poll's...
            a("B1", 210),
            // ...one already seen goes back to its own poll, however late.
            a("A1", 220),
            a("B2", 230),
            a("A2", 240),
        ];
        assert_eq!(assign(&polls, &lines), vec![Some(0), Some(0), Some(1), Some(0), Some(1), Some(0)]);
        // Before any known poll: the waiting one, which keeps its answers afterwards.
        let lines = vec![a("A1", 50), a("B1", 150), a("A1", 160), a("A9", 170)];
        assert_eq!(assign(&[(100, None)], &lines), vec![None, Some(0), None, Some(0)]);
        // An answer both polls have ("Oui"): chosen again by someone who chose it in the older
        // one, it is the newer one's; then the newer one, the latest having it, takes it.
        let lines = vec![by("@p", "Oui", 110), by("@q", "Oui", 150), by("@q", "Non", 160), by("@p", "Oui", 210), by("@r", "Oui", 220), by("@q", "Non", 230), by("@s", "Non", 240)];
        assert_eq!(assign(&polls, &lines), vec![Some(0), Some(0), Some(0), Some(1), Some(1), Some(1), Some(1)]);
        // Chosen twice in the newest poll having it (a line taken back missed): still that one.
        let lines = vec![by("@p", "Non", 210), by("@p", "Non", 220)];
        assert_eq!(assign(&polls, &lines), vec![Some(1), Some(1)]);
        // Taken back where it was chosen.
        let lines = vec![by("@p", "Oui", 110), by("@p", "Oui", 210), Said { on: false, ..by("@p", "Oui", 220) }];
        assert_eq!(assign(&polls, &lines), vec![Some(0), Some(1), Some(1)]);
        // A full newest poll (four answers) leaves a new answer to the one before.
        let lines = vec![a("A1", 110), a("B1", 210), a("B2", 211), a("B3", 212), a("B4", 213), a("A2", 214)];
        assert_eq!(assign(&polls, &lines), vec![Some(0), Some(1), Some(1), Some(1), Some(1), Some(0)]);
        // A poll made after a vote never takes it.
        assert_eq!(assign(&polls, &[a("B1", 150)]), vec![Some(0)]);
    }

    #[test]
    fn links_tell_polls_apart_only_when_each_has_its_own() {
        let l = |s: &str| Some(s.to_string());
        let lines = vec![Said { link: Some("p1"), ..a("A1", 110) }, Said { link: Some("p1"), ..a("A2", 210) }, Said { link: Some("p2"), ..a("B1", 220) }];
        assert_eq!(assign(&[(100, l("p1")), (200, l("p2"))], &lines), vec![Some(0), Some(0), Some(1)]);
        // The same link on every poll says nothing: the answers decide.
        let lines = vec![Said { link: Some("x"), ..a("A1", 110) }, Said { link: Some("x"), ..a("A2", 210) }];
        assert_eq!(assign(&[(100, l("x")), (200, l("x"))], &lines), vec![Some(0), Some(1)]);
        let n = json!({ "content": { "text_fragments": [
            { "plaintext": "bo", "link_fragment": { "uri": "instagram://user?username=bo" } },
            { "plaintext": " a voté pour «\u{a0}Oui\u{a0}» dans le sondage.", "link_fragment": null } ] } });
        assert_eq!(link_of(&n), None);
        assert_eq!(words_of(&n), "bo a voté pour «\u{a0}Oui\u{a0}» dans le sondage.");
    }

    fn open(name: &str) -> (std::path::PathBuf, std::sync::Arc<Inbox>, Ig, String) {
        let dir = std::env::temp_dir().join(format!("omni-ig-poll-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = std::sync::Arc::new(Inbox::open(&dir, std::sync::Arc::new(Quiet)).unwrap());
        let ig = Ig::new(inbox.clone(), 0);
        let (room, _) = inbox.room_for(NET, "1", "k|l", false, "Group");
        (dir, inbox, ig, room)
    }

    /// The cards shown: (question, [(answer, count)], ts), by time.
    fn cards(inbox: &Inbox, room: &str) -> Vec<(String, Vec<(String, i64)>, i64)> {
        let shown: Vec<(String, i64)> = {
            let db = inbox.db();
            let mut st = db.prepare("SELECT content, ts FROM event WHERE room_id=? AND event_id NOT IN (SELECT event_id FROM hidden) ORDER BY ts").unwrap();
            st.query_map([room], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect()
        };
        shown
            .into_iter()
            .map(|(c, ts)| {
                let v = crate::polls::view(&serde_json::from_str(&c).unwrap(), &[], ME).unwrap_or_else(|| panic!("not a poll: {c}"));
                let answers = v["answers"].as_array().unwrap().iter().map(|a| (a["text"].as_str().unwrap().to_string(), a["count"].as_i64().unwrap())).collect();
                (v["question"].as_str().unwrap().to_string(), answers, ts)
            })
            .collect()
    }

    const OLD_Q: &str = "lostinfarme a créé un sondage\u{a0}: Tu viens pour nouvelle ans? +...";
    const NEW_Q: &str = "lostinfarme a créé un sondage\u{a0}: Ta pris ta place ? +...";
    fn vote(answer: &str) -> String {
        format!("x a voté pour «\u{a0}{answer}\u{a0}» dans le sondage.")
    }
    fn unvote(answer: &str) -> String {
        format!("x a retiré son vote pour «\u{a0}{answer}\u{a0}» dans le sondage.")
    }
    const DISPO: &str = "Ouiii dispo 🛺";
    const QUITTE: &str = "Non, quitte le groupe 🫣";
    const TWINT: &str = "Oui j'ai twint";
    const PAS: &str = "Non pas encore";

    /// The chat seen live: an older poll and a newer one, the older one's votes still coming
    /// after the newer one was made, history read newest page first.
    fn two_polls() -> Vec<Vec<Value>> {
        vec![
            // Newest page (newest first): votes of both polls, mixed.
            vec![
                line("mid.12", "15", 2_600, &vote(TWINT)),
                line("mid.11", "14", 2_500, &unvote(DISPO)),
                line("mid.10", "13", 2_400, &vote(PAS)),
                line("mid.9", "12", 2_300, &vote(DISPO)),
                line("mid.8", "11", 2_200, &vote(PAS)),
                line("mid.7", "10", 2_100, &vote(TWINT)),
            ],
            // The newer poll's making, and the older one's last votes before it.
            vec![
                line("mid.6", "1", 2_000, NEW_Q),
                line("mid.5", "14", 1_500, &vote(DISPO)),
                line("mid.4", "16", 1_400, &vote(QUITTE)),
            ],
            // The older poll's making and first votes.
            vec![
                line("mid.3", "17", 1_200, &vote(DISPO)),
                line("mid.2", "18", 1_100, &vote(DISPO)),
                line("mid.1", "1", 1_000, OLD_Q),
            ],
        ]
    }

    fn page(edges: Vec<Value>) -> Value {
        json!({ "slide_messages": { "edges": edges } })
    }

    #[test]
    fn two_polls_keep_their_own_votes() {
        let (dir, inbox, ig, room) = open("two");
        let pages = two_polls();
        ig.add_nodes(&room, &page(pages[0].clone()), false, true);
        // No poll made before these votes is known yet: one card waits for its question.
        let c = cards(&inbox, &room);
        assert_eq!(c.len(), 1, "{c:?}");
        assert_eq!(c[0].0, "");
        ig.add_nodes(&room, &page(pages[1].clone()), false, false);
        // The newer poll is known; the older one's votes made before it still wait (no
        // question), and so do later votes for an answer they had.
        let c = cards(&inbox, &room);
        assert_eq!(c.len(), 2, "{c:?}");
        let waiting = c.iter().find(|c| c.0.is_empty()).unwrap();
        assert_eq!(waiting.1, vec![(QUITTE.to_string(), 1), (DISPO.to_string(), 1)]);
        let newer = c.iter().find(|c| c.0 == "Ta pris ta place ?").unwrap();
        assert!(newer.1.contains(&(TWINT.to_string(), 2)) && newer.1.contains(&(PAS.to_string(), 2)), "{newer:?}");
        ig.add_nodes(&room, &page(pages[2].clone()), false, false);
        // Everything read: two cards, each with its question, its own answers and counts, at
        // its own latest vote.
        assert_eq!(
            cards(&inbox, &room),
            vec![
                ("Tu viens pour nouvelle ans?".to_string(), vec![(DISPO.to_string(), 3), (QUITTE.to_string(), 1)], 2_500),
                ("Ta pris ta place ?".to_string(), vec![(TWINT.to_string(), 2), (PAS.to_string(), 2)], 2_600),
            ]
        );
        // The newest page read again covers both cards' places, not their "created" lines:
        // nothing changes (they were taken for unsent).
        let before = cards(&inbox, &room);
        ig.add_nodes(&room, &page(pages[0].clone()), false, true);
        assert_eq!(cards(&inbox, &room), before);
        // A card taken for unsent that way before comes back when its line is read again.
        inbox.redact(&room, "mid.6");
        inbox.db().execute("DELETE FROM deleted_kept", []).unwrap();
        ig.add_nodes(&room, &page(pages[1].clone()), false, false);
        assert_eq!(cards(&inbox, &room), before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The older poll's "created" line beyond the history read: its votes stay in the poll
    /// waiting for its question, never in the newer one.
    #[test]
    fn a_poll_made_further_back_keeps_its_votes_waiting() {
        let (dir, inbox, ig, room) = open("further");
        let pages = two_polls();
        ig.add_nodes(&room, &page(pages[0].clone()), false, true);
        ig.add_nodes(&room, &page(pages[1].clone()), false, false);
        ig.add_nodes(&room, &page(pages[2][..2].to_vec()), false, false);
        assert_eq!(
            cards(&inbox, &room),
            vec![
                (String::new(), vec![(DISPO.to_string(), 3), (QUITTE.to_string(), 1)], 2_500),
                ("Ta pris ta place ?".to_string(), vec![(TWINT.to_string(), 2), (PAS.to_string(), 2)], 2_600),
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat whose polls were put together by time (one card with both polls' answers, at the
    /// latest vote of all): put right once.
    #[test]
    fn old_mixed_polls_are_put_right_once() {
        let (dir, inbox, ig, room) = open("old");
        for p in two_polls() {
            ig.add_nodes(&room, &page(p), false, false);
        }
        // As the old logic left it: every line counted in the newer poll, the older card at
        // the latest vote, the lines without their poll.
        let old_poll = inbox.event_of(&room, "mid.1").unwrap();
        inbox.db().execute("UPDATE event SET ts=2600 WHERE event_id=?", [&old_poll]).unwrap();
        inbox.db().execute(&format!("UPDATE event SET content=json_remove(content, '$.\"{LINE}\".poll') WHERE room_id=?"), [&room]).unwrap();
        inbox.db().execute("DELETE FROM setting WHERE key=?", [BY_ANSWER]).unwrap();
        // The newer card taken for unsent by a newer page that covered its place.
        inbox.redact(&room, "mid.6");
        let _ = Ig::new(inbox.clone(), 0);
        let c = cards(&inbox, &room);
        assert_eq!((c[0].0.as_str(), c[0].2, c[1].0.as_str(), c[1].2), ("Tu viens pour nouvelle ans?", 2_500, "Ta pris ta place ?", 2_600));
        let kept: i64 = inbox.db().query_row(&format!("SELECT count(*) FROM event WHERE json_extract(content, '$.\"{LINE}\".poll') IS NOT NULL"), [], |r| r.get(0)).unwrap();
        assert_eq!(kept, 10);
        assert_eq!(cards(&inbox, &room)[1].1, vec![(TWINT.to_string(), 2), (PAS.to_string(), 2)]);
        let left: i64 = inbox.db().query_row("SELECT count(*) FROM deleted_kept", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        assert_eq!(inbox.setting(BY_ANSWER).as_deref(), Some("1"));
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
