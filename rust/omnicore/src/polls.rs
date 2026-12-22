//! Polls on every network, in one shape for the apps.
//!
//! Each network keeps its polls as Matrix's poll format (`org.matrix.msc3381.poll.start`, the
//! answers numbered as the network numbers them) plus its own part for what only it knows:
//! Telegram's tally (`com.omnichat.tg_poll`), Instagram's counts (`com.omnichat.ig_poll`),
//! Discord's results (`com.omnichat.dc_poll`), Messenger's poll ID (`com.omnichat.msgr_poll`).
//! WhatsApp, Signal and Messenger votes are kept as `org.matrix.msc3381.poll.response` events
//! (each person's latest one counts).
//!
//! [`view`] reads all of that into one state the apps draw: question, answers with their
//! counts and voters, the user's own choice, closed or not, one or several choices. [`caps`]
//! says what a network lets the user do (create, several choices, quiz, take a vote back,
//! close, see who voted, limits), so an app only offers what the network does.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value, json};

pub const START: &str = "org.matrix.msc3381.poll.start";
pub const RESPONSE: &str = "org.matrix.msc3381.poll.response";
pub const TG: &str = "com.omnichat.tg_poll";
pub const IG: &str = "com.omnichat.ig_poll";
pub const DC: &str = "com.omnichat.dc_poll";
pub const MSGR: &str = "com.omnichat.msgr_poll";

/// What a network lets the user do with polls (`polls` in a chat's caps says whether a poll
/// can be made there at all). `max_options`, `max_question`, `max_option`: limits in
/// characters (UTF-16 units for Messenger, as it counts them); `durations`: hours a poll can
/// last (Discord), absent when it doesn't end by itself.
pub fn caps(network: &str) -> Value {
    match network {
        "whatsapp" => json!({
            "create": true, "multiple": true, "quiz": false, "public_choice": false, "vote": true, "change": true, "retract": true,
            "close": false, "voters": true, "max_options": 12, "max_question": 255, "max_option": 100, "min_options": 2,
        }),
        "signal" => json!({
            "create": true, "multiple": true, "quiz": false, "public_choice": false, "vote": true, "change": true, "retract": true,
            "close": true, "voters": true, "max_options": 10, "max_question": 100, "max_option": 100, "min_options": 2,
        }),
        // Telegram: quizzes and anonymous or public votes; whoever made a poll can close it.
        "telegram" => json!({
            "create": true, "multiple": true, "quiz": true, "public_choice": true, "vote": true, "change": true, "retract": true,
            "close": true, "voters": true, "max_options": 12, "max_question": 255, "max_option": 100, "min_options": 2,
        }),
        // Messenger: several answers can always be chosen; no hidden votes.
        "messenger" => json!({
            "create": true, "multiple": true, "multiple_only": true, "quiz": false, "public_choice": false, "vote": true, "change": true,
            "retract": true, "close": false, "voters": true, "max_options": 20, "max_question": 140, "max_option": 140, "min_options": 2,
        }),
        // Instagram: polls are read; voting and making one need instagram.com's own calls
        // (`ig::DOC_POLL_VOTE`, `ig::DOC_POLL_CREATE`), offered once they are known.
        "instagram" => {
            let (vote, create) = crate::ig::poll_calls_known();
            json!({
                "create": create, "multiple": false, "quiz": false, "public_choice": false, "vote": vote, "change": vote, "retract": vote,
                "close": false, "voters": false, "max_options": 4, "max_question": 140, "max_option": 50, "min_options": 2,
            })
        }
        // Discord: answers with emoji, a duration, the author ends it early.
        "discord" => json!({
            "create": true, "multiple": true, "quiz": false, "public_choice": false, "vote": true, "change": true, "retract": true,
            "close": true, "voters": true, "max_options": 10, "max_question": 300, "max_option": 55, "min_options": 1,
            "durations": [1, 4, 8, 24, 72, 168, 336], "emoji": true,
        }),
        _ => json!({ "create": false, "vote": false }),
    }
}

/// A poll to make, as the app asks for it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NewPoll {
    pub question: String,
    pub answers: Vec<String>,
    /// Several answers may be chosen.
    pub multiple: bool,
    /// A quiz (Telegram): the right answer's index.
    pub quiz: Option<usize>,
    /// Telegram: voters' names shown to everyone.
    pub public: bool,
    /// Discord: how long it lasts, in hours.
    pub hours: u32,
    /// Discord: an emoji per answer ("" for none; "name:id" for a server's own).
    pub emojis: Vec<String>,
}

impl NewPoll {
    /// From the app's JSON: `{question, answers, multiple, quiz, public, hours, emojis}`.
    pub fn parse(spec: &str) -> Result<Self, String> {
        let v: Value = serde_json::from_str(spec).map_err(|e| e.to_string())?;
        let strings = |k: &str| -> Vec<String> { v[k].as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or_default().to_string()).collect()).unwrap_or_default() };
        Ok(Self {
            question: v["question"].as_str().unwrap_or_default().trim().to_string(),
            answers: strings("answers").into_iter().map(|s| s.trim().to_string()).collect(),
            multiple: v["multiple"].as_bool().unwrap_or(false),
            quiz: v["quiz"].as_i64().filter(|i| *i >= 0).map(|i| i as usize),
            public: v["public"].as_bool().unwrap_or(false),
            hours: v["hours"].as_u64().unwrap_or(0) as u32,
            emojis: strings("emojis"),
        })
    }

    /// Checked against what the network takes; the message says what to change.
    pub fn check(&self, network: &str) -> Result<(), String> {
        let c = caps(network);
        if c["create"] != true {
            return Err("Polls can't be made here.".into());
        }
        let len = |s: &str| if network == "messenger" { s.encode_utf16().count() } else { s.chars().count() };
        let max_q = c["max_question"].as_u64().unwrap_or(255) as usize;
        let max_o = c["max_option"].as_u64().unwrap_or(100) as usize;
        let max_n = c["max_options"].as_u64().unwrap_or(12) as usize;
        let min_n = c["min_options"].as_u64().unwrap_or(2).max(2) as usize;
        if self.question.is_empty() {
            return Err("The poll needs a question.".into());
        }
        if len(&self.question) > max_q {
            return Err("The question is too long.".into());
        }
        if self.answers.len() < min_n {
            return Err("A poll needs at least two answers.".into());
        }
        if self.answers.len() > max_n {
            return Err("Too many answers.".into());
        }
        if self.answers.iter().any(|a| a.is_empty()) {
            return Err("An answer is empty.".into());
        }
        if self.answers.iter().any(|a| len(a) > max_o) {
            return Err("An answer is too long.".into());
        }
        let mut seen = std::collections::HashSet::new();
        if !self.answers.iter().all(|a| seen.insert(a.to_lowercase())) {
            return Err("Two answers are the same.".into());
        }
        if let Some(i) = self.quiz {
            if c["quiz"] != true {
                return Err("Quizzes can't be made here.".into());
            }
            if i >= self.answers.len() {
                return Err("Pick the right answer.".into());
            }
            if self.multiple {
                return Err("A quiz has one right answer.".into());
            }
        }
        if self.multiple && c["multiple"] != true {
            return Err("Only one answer can be chosen here.".into());
        }
        Ok(())
    }
}

/// Each person's latest answers, from their responses in the order they came.
pub fn latest(responses: &[(String, Value)]) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    for (sender, c) in responses {
        out.insert(sender.clone(), strings(&c[RESPONSE]["answers"]));
    }
    out
}

fn text_of(v: &Value) -> String {
    v["org.matrix.msc1767.text"]
        .as_str()
        .map(str::to_string)
        .or_else(|| v["org.matrix.msc1767.message"][0]["body"].as_str().map(str::to_string))
        .or_else(|| v["body"].as_str().map(str::to_string))
        .unwrap_or_default()
}

/// A list of IDs, whether kept as strings or numbers.
fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from).or_else(|| x.as_i64().map(|n| n.to_string()))).collect()).unwrap_or_default()
}

fn id_of(v: &Value) -> String {
    v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string())).unwrap_or_default()
}

/// A poll's state as the apps draw it, from its message's content and the responses kept for
/// it (sender, response content, oldest first). `me`: the user's sender ID here.
///
/// `{question, answers: [{id, text, emoji?, count, mine, correct?, voters: [sender]}], multiple,
///   max, closed, quiz, public, total, mine: [id], voters_known, expires}`
pub fn view(c: &Value, responses: &[(String, Value)], me: &str) -> Option<Value> {
    let start = c.get(START)?;
    let question = text_of(&start["question"]);
    let defs: Vec<(String, String)> = start["answers"].as_array().into_iter().flatten().map(|a| (id_of(&a["id"]), text_of(a))).collect();
    let max = start["max_selections"].as_u64().unwrap_or(1).max(1);
    let mut closed = start["closed"] == true;
    let mut quiz = false;
    let mut public = true;
    let mut voters_known = true;
    let mut expires = Value::Null;
    let mut counts: HashMap<String, i64> = HashMap::new();
    let mut voters: HashMap<String, Vec<String>> = HashMap::new();
    let mut mine: Vec<String> = vec![];
    let mut correct: Vec<String> = vec![];
    let mut emojis: HashMap<String, Value> = HashMap::new();
    let mut total: i64 = 0;
    let read_counts = |p: &Value, counts: &mut HashMap<String, i64>| {
        for (k, v) in p["counts"].as_object().into_iter().flatten() {
            counts.insert(k.clone(), v.as_i64().unwrap_or(0));
        }
    };
    if let Some(p) = c.get(TG) {
        // Telegram keeps the tally; the voters it names are its latest few (public polls).
        read_counts(p, &mut counts);
        mine = strings(&p["mine"]);
        correct = strings(&p["correct"]);
        closed |= p["closed"] == true;
        quiz = p["quiz"] == true;
        public = p["public"] == true;
        voters_known = public;
        total = p["voters"].as_i64().unwrap_or_else(|| counts.values().sum());
        for (k, v) in p["recent"].as_object().into_iter().flatten() {
            voters.insert(k.clone(), strings(v));
        }
    } else if let Some(p) = c.get(IG) {
        read_counts(p, &mut counts);
        mine = strings(&p["mine"]);
        // Who chose what, when the poll is put together from its lines (ig/poll_log.rs).
        voters_known = p["who"].is_object();
        for (k, v) in p["who"].as_object().into_iter().flatten() {
            voters.insert(k.clone(), strings(v));
        }
        total = p["voters"].as_i64().unwrap_or_else(|| counts.values().sum());
    } else if let Some(p) = c.get(DC) {
        // Discord: counts and the user's own choice come with the message; who voted is asked
        // for each answer.
        read_counts(p, &mut counts);
        mine = strings(&p["mine"]);
        for (k, v) in p["emojis"].as_object().into_iter().flatten() {
            emojis.insert(k.clone(), v.clone());
        }
        let ends = p["expiry"].as_i64().unwrap_or(0);
        closed |= p["finalized"] == true || (ends > 0 && ends <= crate::inbox::now_ms());
        if ends > 0 {
            expires = json!(ends);
        }
        for (k, v) in p["voters"].as_object().into_iter().flatten() {
            voters.insert(k.clone(), strings(v));
        }
        total = counts.values().sum();
    } else {
        // WhatsApp, Signal, Messenger: everyone's latest answers.
        for (sender, answers) in latest(responses) {
            if answers.is_empty() {
                continue;
            }
            total += 1;
            for a in &answers {
                *counts.entry(a.clone()).or_default() += 1;
                voters.entry(a.clone()).or_default().push(sender.clone());
            }
            if sender == me {
                mine = answers;
            }
        }
    }
    let answers: Vec<Value> = defs
        .iter()
        .map(|(id, text)| {
            let mut a = json!({
                "id": id, "text": text, "count": counts.get(id).copied().unwrap_or(0), "mine": mine.contains(id),
                "voters": voters.get(id).cloned().unwrap_or_default(),
            });
            if let Some(e) = emojis.get(id) {
                a["emoji"] = e.clone();
            }
            if quiz && !correct.is_empty() {
                a["correct"] = json!(correct.contains(id));
            }
            a
        })
        .collect();
    Some(json!({
        "question": question, "answers": answers, "multiple": max > 1, "max": max, "closed": closed, "quiz": quiz,
        "public": public, "total": total, "mine": mine, "voters_known": voters_known, "expires": expires,
    }))
}

// ---- Discord ----

/// Discord's poll in the app's poll format: the answers by Discord's answer IDs, the results
/// and the end time in `com.omnichat.dc_poll`. The body keeps the poll as words (previews,
/// search, notifications).
pub fn dc_content(p: &Value) -> Option<Value> {
    let question = p["question"]["text"].as_str().filter(|q| !q.is_empty())?;
    let mut answers = vec![];
    let mut emojis = Map::new();
    let mut lines = vec![format!("📊 {question}")];
    for a in p["answers"].as_array().into_iter().flatten() {
        let id = id_of(&a["answer_id"]);
        if id.is_empty() {
            continue;
        }
        let m = &a["poll_media"];
        let text = m["text"].as_str().unwrap_or_default();
        let emoji = &m["emoji"];
        let custom = emoji["id"].as_str().filter(|x| !x.is_empty());
        let name = emoji["name"].as_str().filter(|n| !n.is_empty());
        if name.is_some() || custom.is_some() {
            let mut e = json!({ "name": name.unwrap_or_default() });
            if let Some(eid) = custom {
                e["id"] = json!(eid);
                e["url"] = json!(format!("https://cdn.discordapp.com/emojis/{eid}.webp?size=48"));
            }
            emojis.insert(id.clone(), e);
        }
        lines.push(match (name, custom) {
            (Some(n), None) => format!("• {n} {text}"),
            _ => format!("• {text}"),
        });
        answers.push(json!({ "id": id, "org.matrix.msc1767.text": text }));
    }
    if answers.is_empty() {
        return None;
    }
    let multi = p["allow_multiselect"] == true;
    let mut dc = json!({
        "finalized": p["results"]["is_finalized"] == true,
        "emojis": emojis,
        "expiry": p["expiry"].as_str().and_then(parse_iso_ms).unwrap_or(0),
        "counts": {}, "mine": [],
    });
    dc_results(&mut dc, &p["results"]);
    Some(json!({
        "msgtype": "m.text",
        "body": lines.join("\n"),
        START: {
            "kind": "org.matrix.msc3381.poll.disclosed",
            "max_selections": if multi { answers.len().max(1) } else { 1 },
            "question": { "org.matrix.msc1767.text": question },
            "answers": answers,
        },
        DC: dc,
    }))
}

/// Discord's results (`answer_counts`) into the poll's part. Results not given say nothing:
/// the counts known stay.
fn dc_results(dc: &mut Value, results: &Value) {
    let Some(list) = results["answer_counts"].as_array() else { return };
    let mut counts = Map::new();
    let mut mine = vec![];
    for r in list {
        let id = id_of(&r["id"]);
        counts.insert(id.clone(), json!(r["count"].as_i64().unwrap_or(0)));
        if r["me_voted"] == true {
            mine.push(json!(id));
        }
    }
    dc["counts"] = Value::Object(counts);
    dc["mine"] = Value::Array(mine);
}

/// A poll's content updated from a newer copy of its message (a MESSAGE_UPDATE): the results
/// and the end; the voters already fetched stay. True when something changed.
pub fn dc_update(c: &mut Value, p: &Value) -> bool {
    let Some(mut next) = dc_content(p) else { return false };
    if p["results"]["answer_counts"].as_array().is_none() {
        // No results in this copy: the ones known stay.
        next[DC]["counts"] = c[DC]["counts"].clone();
        next[DC]["mine"] = c[DC]["mine"].clone();
    }
    if !c[DC]["voters"].is_null() {
        next[DC]["voters"] = c[DC]["voters"].clone();
    }
    let before = c.clone();
    for k in ["body", "msgtype", START, DC] {
        c[k] = next[k].clone();
    }
    *c != before
}

/// Someone's vote added or taken back (MESSAGE_POLL_VOTE_ADD / _REMOVE), one answer at a time.
/// True when it changed the poll.
pub fn dc_vote(c: &mut Value, answer: &str, user: &str, me: bool, add: bool) -> bool {
    if c.get(DC).is_none() {
        return false;
    }
    let dc = &mut c[DC];
    if me && strings(&dc["mine"]).iter().any(|a| a == answer) == add {
        return false; // already counted: our own vote, applied when it was sent
    }
    let n = dc["counts"][answer].as_i64().unwrap_or(0);
    dc["counts"][answer] = json!((n + if add { 1 } else { -1 }).max(0));
    if me {
        let mut mine = strings(&dc["mine"]);
        if add {
            mine.push(answer.to_string());
        } else {
            mine.retain(|a| a != answer);
        }
        dc["mine"] = json!(mine);
    }
    if let Some(list) = dc["voters"][answer].as_array_mut() {
        let who = json!(user);
        if add && !list.contains(&who) {
            list.push(who);
        } else if !add {
            list.retain(|x| *x != who);
        }
    }
    true
}

/// The user's own new choice applied at once (Discord answers 204; its events confirm later).
pub fn dc_set_mine(c: &mut Value, answers: &[String], me_user: &str) {
    let before = strings(&c[DC]["mine"]);
    for a in &before {
        if !answers.contains(a) {
            dc_vote(c, a, me_user, true, false);
        }
    }
    for a in answers {
        if !before.contains(a) {
            dc_vote(c, a, me_user, true, true);
        }
    }
}

/// The request that votes (or, with no answer, takes the votes back), as discord.com sends it:
/// `PUT /channels/{channel}/polls/{message}/answers/@me` with `{"answer_ids": [...]}`.
pub fn dc_vote_request(channel: &str, message: &str, answers: &[String]) -> (String, Value) {
    let ids: Vec<i64> = answers.iter().filter_map(|a| a.parse().ok()).collect();
    (format!("/channels/{channel}/polls/{message}/answers/@me"), json!({ "answer_ids": ids }))
}

/// The most voters of one answer read from a network that gives them page by page (Discord,
/// Telegram: 100 a page). The list used to stop at the first page.
pub const MAX_VOTERS: usize = 1000;

/// Who chose an answer: `GET /channels/{channel}/polls/{message}/answers/{answer}?limit=100`,
/// from after the user `after` (the last of the page before; empty for the first page).
pub fn dc_voters_path(channel: &str, message: &str, answer: &str, after: &str) -> String {
    let after = if after.is_empty() { String::new() } else { format!("&after={after}") };
    format!("/channels/{channel}/polls/{message}/answers/{answer}?limit=100{after}")
}

/// Ends a poll early (its author only): `POST /channels/{channel}/polls/{message}/expire`.
pub fn dc_expire_path(channel: &str, message: &str) -> String {
    format!("/channels/{channel}/polls/{message}/expire")
}

/// The message that makes a poll (`POST /channels/{channel}/messages`).
pub fn dc_create_body(p: &NewPoll, nonce: &str) -> Value {
    let answers: Vec<Value> = p
        .answers
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let mut media = json!({ "text": a });
            if let Some(e) = p.emojis.get(i).filter(|e| !e.is_empty()) {
                // A server's own emoji as "name:id", else the emoji itself.
                media["emoji"] = match e.rsplit_once(':') {
                    Some((_, id)) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => json!({ "id": id }),
                    _ => json!({ "name": e }),
                };
            }
            json!({ "poll_media": media })
        })
        .collect();
    json!({
        "content": "", "nonce": nonce, "tts": false, "flags": 0,
        "poll": {
            "question": { "text": p.question },
            "answers": answers,
            "duration": if p.hours == 0 { 24 } else { p.hours.min(768) },
            "allow_multiselect": p.multiple,
            "layout_type": 1,
        },
    })
}

/// An ISO 8601 time as Discord writes it ("2026-12-07T10:00:00.000000+00:00") in ms.
pub fn parse_iso_ms(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let n = |from: usize, to: usize| s.get(from..to)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let mut rest = &s[19..];
    let mut ms = 0;
    if let Some(frac) = rest.strip_prefix('.') {
        let digits: String = frac.chars().take_while(char::is_ascii_digit).collect();
        ms = format!("{:0<3}", &digits[..digits.len().min(3)]).parse().unwrap_or(0);
        rest = &frac[digits.len()..];
    }
    let offset_min = match rest {
        "" | "Z" => 0,
        o if o.len() == 6 && (o.starts_with('+') || o.starts_with('-')) => {
            let v = o.get(1..3)?.parse::<i64>().ok()? * 60 + o.get(4..6)?.parse::<i64>().ok()?;
            if o.starts_with('-') { -v } else { v }
        }
        _ => return None,
    };
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if mo <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86_400 + h * 3600 + mi * 60 + se - offset_min * 60) * 1000) + ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wa_poll() -> Value {
        crate::wa::poll_content("Pizza ?", &["Oui".into(), "Non".into(), "Peut-être".into()], 1)
    }

    fn resp(answers: &[&str]) -> Value {
        json!({ RESPONSE: { "answers": answers } })
    }

    #[test]
    fn view_counts_each_persons_latest_answer() {
        let r = vec![
            ("@a".to_string(), resp(&["0"])),
            ("@b".to_string(), resp(&["1"])),
            ("@a".to_string(), resp(&["1"])),
            ("ME".to_string(), resp(&["2"])),
            ("@c".to_string(), resp(&["0"])),
            ("@c".to_string(), resp(&[])),
        ];
        let v = view(&wa_poll(), &r, "ME").unwrap();
        assert_eq!(v["question"], "Pizza ?");
        assert_eq!(v["answers"][1]["count"], 2);
        assert_eq!(v["answers"][1]["voters"], json!(["@a", "@b"]));
        assert_eq!(v["answers"][0]["count"], 0, "a vote taken back no longer counts");
        assert_eq!(v["answers"][2]["mine"], true);
        assert_eq!(v["mine"], json!(["2"]));
        assert_eq!(v["total"], 3);
        assert_eq!(v["multiple"], false);
        assert_eq!(v["closed"], false);
        assert!(view(&json!({ "msgtype": "m.text", "body": "x" }), &[], "ME").is_none());
    }

    #[test]
    fn telegram_tally_and_quiz() {
        let mut c = wa_poll();
        c[TG] = json!({ "id": "9", "options": ["30", "31", "32"], "closed": true, "quiz": true, "public": true,
                        "counts": { "0": 4, "1": 1 }, "mine": ["0"], "correct": ["0"], "voters": 5, "recent": { "0": ["@telegram_1:omni.local"] } });
        let v = view(&c, &[], "ME").unwrap();
        assert_eq!(v["answers"][0]["count"], 4);
        assert_eq!(v["answers"][0]["correct"], true);
        assert_eq!(v["answers"][1]["correct"], false);
        assert_eq!(v["answers"][0]["voters"][0], "@telegram_1:omni.local");
        assert_eq!(v["total"], 5);
        assert_eq!(v["closed"], true);
        assert_eq!(v["quiz"], true);
        assert_eq!(v["voters_known"], true);
    }

    #[test]
    fn new_poll_checks() {
        let p = NewPoll::parse(r#"{"question":" Ce soir ? ","answers":["Oui"," Non "],"multiple":true}"#).unwrap();
        assert_eq!(p.question, "Ce soir ?");
        assert_eq!(p.answers, vec!["Oui", "Non"]);
        assert!(p.check("whatsapp").is_ok());
        let dup = NewPoll { question: "Q".into(), answers: vec!["a".into(), "A".into()], ..Default::default() };
        assert!(dup.check("whatsapp").is_err(), "the same answer twice");
        let one = NewPoll { question: "Q".into(), answers: vec!["a".into()], ..Default::default() };
        assert!(one.check("telegram").is_err());
        assert!(one.check("discord").is_err());
        let long = NewPoll { question: "Q".into(), answers: vec!["a".repeat(141), "b".into()], ..Default::default() };
        assert!(long.check("messenger").is_err(), "Messenger: 140 characters at most");
        assert!(long.check("whatsapp").is_err(), "WhatsApp: 100 at most");
        let ok140 = NewPoll { question: "Q".into(), answers: vec!["é".repeat(140), "b".into()], ..Default::default() };
        assert!(ok140.check("messenger").is_ok());
        let many = NewPoll { question: "Q".into(), answers: (0..11).map(|i| i.to_string()).collect(), ..Default::default() };
        assert!(many.check("discord").is_err(), "Discord: 10 answers at most");
        assert!(many.check("telegram").is_ok());
        let quiz = NewPoll { question: "Q".into(), answers: vec!["a".into(), "b".into()], quiz: Some(1), ..Default::default() };
        assert!(quiz.check("telegram").is_ok());
        assert!(quiz.check("whatsapp").is_err(), "no quizzes on WhatsApp");
        let empty = NewPoll { question: "".into(), answers: vec!["a".into(), "b".into()], ..Default::default() };
        assert!(empty.check("signal").is_err());
        assert!(NewPoll { question: "Q".into(), answers: vec!["a".into(), "b".into()], ..Default::default() }.check("linkedin").is_err());
    }

    fn dc_poll(multi: bool) -> Value {
        json!({
            "question": { "text": "Ce soir ?" },
            "answers": [
                { "answer_id": 1, "poll_media": { "text": "Pizza", "emoji": { "name": "🍕" } } },
                { "answer_id": 2, "poll_media": { "text": "Sushi", "emoji": { "id": "111", "name": "sushi" } } },
                { "answer_id": 3, "poll_media": { "text": "Rien" } },
            ],
            "expiry": "2030-01-01T00:00:00.000000+00:00",
            "allow_multiselect": multi, "layout_type": 1,
            "results": { "is_finalized": false, "answer_counts": [ { "id": 1, "count": 3, "me_voted": true }, { "id": 2, "count": 1, "me_voted": false } ] },
        })
    }

    #[test]
    fn discord_poll_is_a_real_poll() {
        let c = dc_content(&dc_poll(false)).unwrap();
        assert_eq!(c["body"], "📊 Ce soir ?\n• 🍕 Pizza\n• Sushi\n• Rien");
        assert_eq!(c[START]["answers"][1]["id"], "2");
        assert_eq!(c[START]["max_selections"], 1);
        let v = view(&c, &[], "ME").unwrap();
        assert_eq!(v["answers"][0]["count"], 3);
        assert_eq!(v["answers"][0]["mine"], true);
        assert_eq!(v["answers"][0]["emoji"]["name"], "🍕");
        assert_eq!(v["answers"][1]["emoji"]["url"], "https://cdn.discordapp.com/emojis/111.webp?size=48");
        assert_eq!(v["answers"][2]["count"], 0, "no entry: no votes");
        assert_eq!(v["total"], 4);
        assert_eq!(v["closed"], false);
        assert_eq!(v["expires"], 1_893_456_000_000i64);
        // Ended: closed, whatever the time.
        let mut ended = dc_poll(true);
        ended["results"]["is_finalized"] = json!(true);
        let v = view(&dc_content(&ended).unwrap(), &[], "ME").unwrap();
        assert_eq!(v["closed"], true);
        assert_eq!(v["multiple"], true);
        // Past its end: closed too.
        let mut past = dc_poll(false);
        past["expiry"] = json!("2020-01-01T00:00:00+00:00");
        assert_eq!(view(&dc_content(&past).unwrap(), &[], "ME").unwrap()["closed"], true);
    }

    #[test]
    fn discord_votes_live() {
        let mut c = dc_content(&dc_poll(true)).unwrap();
        c[DC]["voters"] = json!({ "2": ["@discord_5:omni.local"] });
        assert!(dc_vote(&mut c, "2", "@discord_6:omni.local", false, true));
        assert_eq!(c[DC]["counts"]["2"], 2);
        assert_eq!(c[DC]["voters"]["2"], json!(["@discord_5:omni.local", "@discord_6:omni.local"]));
        assert!(dc_vote(&mut c, "2", "@discord_5:omni.local", false, false));
        assert_eq!(c[DC]["counts"]["2"], 1);
        // Our own vote: applied when sent, its event then changes nothing.
        dc_set_mine(&mut c, &["1".into(), "3".into()], "ME");
        assert_eq!(c[DC]["counts"]["3"], 1);
        assert_eq!(c[DC]["counts"]["1"], 3, "already ours: not counted twice");
        assert_eq!(c[DC]["mine"], json!(["1", "3"]));
        assert!(!dc_vote(&mut c, "3", "ME", true, true));
        assert_eq!(c[DC]["counts"]["3"], 1);
        dc_set_mine(&mut c, &[], "ME");
        assert_eq!(c[DC]["counts"]["1"], 2);
        assert_eq!(c[DC]["mine"], json!([]));
        // A newer copy of the message: its results, the voters fetched kept.
        let mut later = dc_poll(true);
        later["results"]["answer_counts"] = json!([{ "id": 3, "count": 7, "me_voted": false }]);
        assert!(dc_update(&mut c, &later));
        assert_eq!(c[DC]["counts"]["3"], 7);
        assert_eq!(c[DC]["voters"]["2"], json!(["@discord_6:omni.local"]));
        // A copy without results keeps the counts known.
        let mut bare = dc_poll(true);
        bare.as_object_mut().unwrap().remove("results");
        assert!(!dc_update(&mut c, &bare));
        assert_eq!(c[DC]["counts"]["3"], 7);
    }

    #[test]
    fn discord_requests() {
        let (path, body) = dc_vote_request("10", "20", &["1".into(), "3".into()]);
        assert_eq!(path, "/channels/10/polls/20/answers/@me");
        assert_eq!(body, json!({ "answer_ids": [1, 3] }));
        assert_eq!(dc_vote_request("10", "20", &[]).1, json!({ "answer_ids": [] }), "no answer: the votes taken back");
        assert_eq!(dc_voters_path("10", "20", "2", ""), "/channels/10/polls/20/answers/2?limit=100");
        assert_eq!(dc_voters_path("10", "20", "2", "99"), "/channels/10/polls/20/answers/2?limit=100&after=99");
        assert_eq!(dc_expire_path("10", "20"), "/channels/10/polls/20/expire");
        let p = NewPoll { question: "Q".into(), answers: vec!["a".into(), "b".into()], multiple: true, hours: 4, emojis: vec!["🍕".into(), "sushi:111".into()], ..Default::default() };
        let b = dc_create_body(&p, "42");
        assert_eq!(b["poll"]["question"]["text"], "Q");
        assert_eq!(b["poll"]["answers"][0]["poll_media"], json!({ "text": "a", "emoji": { "name": "🍕" } }));
        assert_eq!(b["poll"]["answers"][1]["poll_media"]["emoji"], json!({ "id": "111" }));
        assert_eq!(b["poll"]["duration"], 4);
        assert_eq!(b["poll"]["allow_multiselect"], true);
        assert_eq!(b["nonce"], "42");
        assert_eq!(dc_create_body(&NewPoll::default(), "1")["poll"]["duration"], 24, "Discord's default: a day");
    }

    #[test]
    fn iso_times() {
        assert_eq!(parse_iso_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_iso_ms("2030-01-01T00:00:00.000000+00:00"), Some(1_893_456_000_000));
        assert_eq!(parse_iso_ms("2030-01-01T01:00:00.250+01:00"), Some(1_893_456_000_250));
        assert_eq!(parse_iso_ms("2024-02-29T12:00:00+00:00"), Some(1_709_208_000_000));
        assert_eq!(parse_iso_ms("hier"), None);
    }
}
