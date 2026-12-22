//! Polls on the app's API: group chats' polls (items of a thread) and stories' poll stickers
//! (a vote on someone's story, who voted what on the user's own).
//!
//! Sources and confidence:
//! - Story poll vote: `POST media/{media_id}/{poll_id}/story_poll_vote/`, signed body with `vote`
//!   (the option's index) and the device fields: aiograpi `story_poll_vote` (MIT). High.
//! - Story poll voters: `GET media/{media_id}/{poll_id}/story_poll_voters/` (`max_id` pages),
//!   answering `voter_info: {voters: [{user, vote, ts}], max_id, more_available}`: older public
//!   clients' endpoint, in none of the references here. Medium: the live test checks it.
//! - Group chats' polls: no reference has their item (lab/ig-map §4). Read live: the app's
//!   `direct_group_poll_v1` ([parse_list_poll]), one item for the poll and one more for each
//!   vote. Any other object of an item holding a question and a list of at least two answers is
//!   read too, with the field names the web and Messenger polls use; the raw item is kept.
//! - Group chats' poll vote: `POST direct_v2/threads/broadcast/edit_group_poll/` ([DM_POLL_VOTE]),
//!   read from the app (458: its voting screen's Submit): a form with `poll` (a JSON string
//!   `{existing_options: [{id, is_voted}], new_options: []}`), `poll_question_id`, `thread_id`,
//!   `thread_ids`, `action`, `device_id`, and an empty `client_context` and
//!   `offline_threading_id`. The app sends each answer the user changed with its new state, and
//!   each one they keep chosen as chosen; a vote taken back is `is_voted: false`. Here every
//!   answer goes with its state ([vote_options]). The items list the answers in an order that
//!   changes as votes come (seen live): a card keeps its own ([in_order]).
//! - Group chats' new poll: `POST direct_v2/threads/broadcast/create_group_poll/`
//!   ([DM_POLL_CREATE]), read from the app the same way: `poll` is
//!   `{question, options: [{text, media_fbid: null}]}` (no single-answer kind: the app's polls
//!   always take several answers), with the thread, `action`, a mutation token standing for
//!   `client_context`, `offline_threading_id` and `mutation_token`, and the device. High (static).
//!   High (static reading); the live test checks it.

use serde_json::{Map, Value, json};

use super::direct::{NUser, id_str, numeric_id, parse_user};
use super::{Native, R, err};
use crate::inbox::{Inbox, ME};
use crate::polls::{IG, START};

/// The app's call for a vote in a group chat's poll (read from the app 458's voting screen).
pub(crate) const DM_POLL_VOTE: &str = "direct_v2/threads/broadcast/edit_group_poll/";

/// The app's call for a new poll in a group chat (read from the app 458's poll composer, sent
/// through its mutation queue; over the realtime instead behind a setting of Instagram's).
pub(crate) const DM_POLL_CREATE: &str = "direct_v2/threads/broadcast/create_group_poll/";

/// Whether a vote in a group chat's poll can be sent on the app's API.
pub(crate) fn dm_vote_known() -> bool {
    !DM_POLL_VOTE.is_empty()
}

// ---- Group chats' polls ----

/// A group chat's poll as an item carries it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DmPoll {
    pub poll_id: Option<String>,
    pub question: String,
    pub options: Vec<DmOption>,
    /// Several answers may be chosen.
    pub multiple: bool,
}

/// One answer of a group chat's poll.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DmOption {
    pub id: Option<String>,
    pub text: String,
    pub count: Option<i64>,
    /// Who chose it (pks), when the item says.
    pub voters: Option<Vec<String>>,
    pub viewer_voted: bool,
}

// Field names, from the web's and Messenger's polls and the story sticker's.
const QUESTION: &[&str] = &["question", "question_text", "poll_question", "title", "poll_title"];
const OPTIONS: &[&str] = &["options", "poll_options", "answers", "choices", "tallies", "option_list"];
const OPTION_TEXT: &[&str] = &["text", "option_text", "title", "answer", "name"];
const OPTION_ID: &[&str] = &["option_id", "id", "option_fbid", "option_igid"];
const POLL_ID: &[&str] = &["poll_id", "id", "poll_fbid", "poll_igid"];
const COUNT: &[&str] = &["vote_count", "voters_count", "votes_count", "count", "total_count", "num_votes"];
const VOTERS: &[&str] = &["voters", "voter_ids", "voter_user_ids", "voter_igids", "voted_user_ids", "user_ids", "voter_list"];
const VIEWER_VOTED: &[&str] = &["viewer_has_voted", "is_voted_by_viewer", "voted_by_viewer", "viewer_voted", "is_selected", "is_voted", "has_viewer_voted"];
const MULTIPLE: &[&str] = &["is_multi_option", "is_multi_option_poll", "allows_multiple_choice", "allow_multiple_choice", "is_multiple_choice", "multiple_choice", "allow_multiple_answers", "allows_multiple_votes"];
/// Votes listed on the poll itself (Messenger's shape): `[{option_id, voter_id}]`.
const VOTES: &[&str] = &["votes", "poll_votes", "user_votes"];
const VOTE_OPTION: &[&str] = &["option_id", "option", "answer_id", "option_index", "vote"];
const PERSON_ID: &[&str] = &["pk", "pk_id", "user_id", "voter_id", "igid", "id", "fbid", "contact_id"];

/// Whether an item is a poll: its type says so, or one of its keys does. Texts and links are
/// never polls (their words may speak of one).
pub(crate) fn looks_like_poll(kind: &str, raw: &Value) -> bool {
    if matches!(kind, "text" | "link") {
        return false;
    }
    fn key_says(v: &Value, depth: u8) -> bool {
        depth <= 6
            && match v {
                Value::Object(o) => o.iter().any(|(k, x)| k.to_ascii_lowercase().contains("poll") || key_says(x, depth + 1)),
                Value::Array(a) => a.iter().any(|x| key_says(x, depth + 1)),
                _ => false,
            }
    }
    kind.to_ascii_lowercase().contains("poll") || key_says(raw, 0)
}

fn text_at(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| match v.get(*k) {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        Some(o @ Value::Object(_)) => o.get("text").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string),
        _ => None,
    })
}

fn id_at(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| v.get(*k).and_then(id_str))
}

fn int_at(v: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter().find_map(|k| v.get(*k).and_then(|x| x.as_i64().or_else(|| x.as_str()?.trim().parse().ok())))
}

fn true_at(v: &Value, keys: &[&str]) -> bool {
    keys.iter().any(|k| matches!(v.get(*k), Some(Value::Bool(true))) || v.get(*k).and_then(Value::as_i64) == Some(1))
}

/// A person named by a voters list: an id, or a user object (`{pk}`, `{user: {pk}}`).
fn person(v: &Value) -> Option<String> {
    id_str(v).or_else(|| ["user", "voter"].iter().find_map(|k| v.get(*k)).and_then(person)).or_else(|| if v.is_object() { id_at(v, PERSON_ID) } else { None })
}

/// The app's group poll item (`direct_group_poll_v1`, read live): a list holding one snapshot of
/// the poll, its answers numbered fields (`list_item_title_text_1`, `…_total_votes_count_1`,
/// `…_voter_igids_1`, `…_id_1`, from 1 on), its question `list_items_description_text`, its ID
/// `list_items_id` and `poll_config`. Instagram adds one such item to the thread for the poll
/// and one for each vote, each with the poll as it then was and a line (`action_log`) saying
/// who did what.
pub(crate) fn parse_list_poll(v: &Value) -> Option<DmPoll> {
    let p = v.get("direct_group_poll_v1").and_then(|l| l.as_array().and_then(|a| a.first()).or(Some(l))).filter(|p| p.is_object())?;
    let question = p.get("list_items_description_text").and_then(Value::as_str).filter(|q| !q.trim().is_empty())?.to_string();
    let mut options = vec![];
    for i in 1.. {
        let Some(text) = p.get(format!("list_item_title_text_{i}")).and_then(Value::as_str) else { break };
        let voters = p.get(format!("list_item_voter_igids_{i}")).and_then(Value::as_array).map(|l| l.iter().filter_map(id_str).collect::<Vec<_>>());
        options.push(DmOption {
            id: p.get(format!("list_item_id_{i}")).and_then(id_str),
            text: text.to_string(),
            count: p.get(format!("list_item_total_votes_count_{i}")).and_then(Value::as_i64),
            voters,
            viewer_voted: false,
        });
    }
    if options.len() < 2 {
        return None;
    }
    let multiple = p.pointer("/poll_config/allow_multiple").and_then(Value::as_bool).unwrap_or(false);
    Some(DmPoll { poll_id: p.get("list_items_id").and_then(id_str), question, options, multiple })
}

/// A group chat's poll as the app's voting screen reads it (`GET direct_v2/group_poll/{id}/`):
/// every answer with all who chose it (`voter_igids`) and whether this account did. The chat's
/// items list only some of the voters (the faces shown on the card), so the card's results are
/// taken from here.
pub(crate) fn parse_app_poll(read: &Value, poll_id: &str) -> Option<DmPoll> {
    let opts = read.get("options").and_then(Value::as_array)?;
    let options: Vec<DmOption> = opts
        .iter()
        .map(|o| {
            // Left out is not "nobody": the voters stay unknown.
            let voters = o.get("voter_igids").and_then(Value::as_array).map(|l| l.iter().filter_map(id_str).collect::<Vec<_>>());
            DmOption {
                id: o.get("id").and_then(id_str),
                text: o.get("text").and_then(Value::as_str).unwrap_or_default().to_string(),
                count: voters.as_ref().map(|v| v.len() as i64),
                voters,
                viewer_voted: o.get("is_voted").and_then(Value::as_bool).unwrap_or(false),
            }
        })
        .collect();
    if options.len() < 2 || options.iter().any(|o| o.id.is_none()) {
        return None;
    }
    let question = read.get("poll_question_text").and_then(Value::as_str).unwrap_or_default().to_string();
    let multiple = read.pointer("/poll_config/allow_multiple").and_then(Value::as_bool).unwrap_or(true);
    Some(DmPoll { poll_id: Some(poll_id.to_string()), question, options, multiple })
}

/// The people the app lists for one answer ([Native::group_poll_option]): (pk, name, picture).
pub(crate) fn option_voters(v: &Value) -> Vec<(String, String, String)> {
    v.get("voters")
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .filter_map(|u| {
                    let pk = u.get("pk").and_then(id_str)?;
                    let name = [u.get("full_name"), u.get("username")].into_iter().flatten().filter_map(Value::as_str).find(|s| !s.trim().is_empty()).unwrap_or_default().to_string();
                    Some((pk, name, u.get("profile_pic_url").and_then(Value::as_str).unwrap_or_default().to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The poll with its answers in the order `ids` gives (the answers' IDs as a card keeps them):
/// Instagram's items list the answers in an order that changes as the votes come (the answer
/// voted for moved first, live), and a card keeps its order. Unchanged when the IDs differ.
pub(crate) fn in_order(p: &DmPoll, ids: &[String]) -> DmPoll {
    let mut q = p.clone();
    let same = ids.len() == p.options.len() && ids.iter().all(|id| p.options.iter().any(|o| o.id.as_deref() == Some(id.as_str())));
    if same {
        q.options = ids.iter().filter_map(|id| p.options.iter().find(|o| o.id.as_deref() == Some(id.as_str())).cloned()).collect();
    }
    q
}

/// The line a group poll item carries (`action_log.description`: someone made the poll, voted).
pub(crate) fn list_poll_line(v: &Value) -> Option<String> {
    let p = v.get("direct_group_poll_v1").and_then(|l| l.as_array().and_then(|a| a.first()).or(Some(l)))?;
    p.pointer("/action_log/description").and_then(Value::as_str).map(str::trim).filter(|d| !d.is_empty()).map(str::to_string)
}

/// The first object of `v` (itself or within, up to 6 levels down) with a question and at least
/// two answers; the app's group poll item first.
pub(crate) fn parse_dm_poll(v: &Value) -> Option<DmPoll> {
    if let Some(p) = parse_list_poll(v) {
        return Some(p);
    }
    fn find(v: &Value, depth: u8) -> Option<DmPoll> {
        if depth > 6 {
            return None;
        }
        match v {
            Value::Object(o) => {
                let q = text_at(v, QUESTION);
                let list = OPTIONS.iter().find_map(|k| o.get(*k).and_then(Value::as_array).filter(|a| a.len() >= 2));
                if let (Some(question), Some(list)) = (q, list) {
                    let mut options: Vec<DmOption> = list
                        .iter()
                        .filter_map(|a| {
                            let text = text_at(a, OPTION_TEXT).or_else(|| a.as_str().filter(|s| !s.trim().is_empty()).map(str::to_string))?;
                            let voters = VOTERS.iter().find_map(|k| a.get(*k).and_then(Value::as_array)).map(|l| l.iter().filter_map(person).collect());
                            Some(DmOption { id: id_at(a, OPTION_ID), text, count: int_at(a, COUNT), voters, viewer_voted: true_at(a, VIEWER_VOTED) })
                        })
                        .collect();
                    if options.len() >= 2 {
                        votes_listed(v, &mut options);
                        let multiple = true_at(v, MULTIPLE) || int_at(v, &["max_selections", "max_votes"]).is_some_and(|n| n > 1);
                        return Some(DmPoll { poll_id: id_at(v, POLL_ID), question, options, multiple });
                    }
                }
                o.values().find_map(|x| find(x, depth + 1))
            }
            Value::Array(a) => a.iter().find_map(|x| find(x, depth + 1)),
            _ => None,
        }
    }
    find(v, 0)
}

/// Votes listed on the poll rather than under each answer: each answer's voters from them,
/// matched by the answer's id or its place.
fn votes_listed(poll: &Value, options: &mut [DmOption]) {
    let Some(votes) = VOTES.iter().find_map(|k| poll.get(*k).and_then(Value::as_array)).filter(|l| l.iter().any(Value::is_object)) else { return };
    let mut by: Vec<Vec<String>> = vec![vec![]; options.len()];
    for v in votes {
        let (Some(opt), Some(who)) = (id_at(v, VOTE_OPTION), ["voter_id", "user_id", "voter", "user", "contact_id", "pk"].iter().find_map(|k| v.get(*k)).and_then(person)) else { continue };
        let i = options.iter().position(|o| o.id.as_deref() == Some(opt.as_str())).or_else(|| opt.parse::<usize>().ok().filter(|i| *i < options.len()));
        if let Some(i) = i
            && !by[i].contains(&who)
        {
            by[i].push(who);
        }
    }
    for (o, list) in options.iter_mut().zip(by) {
        if o.voters.is_none() {
            o.voters = Some(list);
        }
    }
}

/// A group chat's poll as the app's polls are kept (`crate::polls::view` reads it): the answers
/// by their place ("0", "1"…), counts, the user's own choice, and who chose what when every
/// answer says (`me`: the user's pk, kept as [ME]). The poll's and answers' IDs are kept for a vote.
pub(crate) fn dm_poll_content(p: &DmPoll, me: &str) -> Value {
    let who_of = |pk: &String| if !me.is_empty() && pk == me { ME.to_string() } else { Inbox::user_id(super::super::NET, pk) };
    let known = p.options.iter().all(|o| o.voters.is_some());
    let mut counts = Map::new();
    let mut who = Map::new();
    let mut mine: Vec<String> = vec![];
    let mut people: Vec<String> = vec![];
    for (i, o) in p.options.iter().enumerate() {
        let id = i.to_string();
        let voters: Vec<String> = o.voters.iter().flatten().map(who_of).collect();
        counts.insert(id.clone(), json!(o.count.unwrap_or(voters.len() as i64).max(voters.len() as i64)));
        if o.viewer_voted || voters.iter().any(|v| v == ME) {
            mine.push(id.clone());
        }
        for v in &voters {
            if !people.contains(v) {
                people.push(v.clone());
            }
        }
        who.insert(id, json!(voters));
    }
    let list: Vec<Value> = p.options.iter().enumerate().map(|(i, o)| json!({ "id": i.to_string(), "org.matrix.msc1767.text": o.text })).collect();
    let body = std::iter::once(format!("📊 {}", p.question)).chain(p.options.iter().map(|o| format!("• {}", o.text))).collect::<Vec<_>>().join("\n");
    let mut ig = json!({ "counts": counts, "mine": mine });
    if known {
        ig["who"] = Value::Object(who);
        ig["voters"] = json!(people.len());
    }
    if let Some(id) = &p.poll_id {
        ig["poll_id"] = json!(id);
    }
    if p.options.iter().all(|o| o.id.is_some()) {
        ig["option_ids"] = json!(p.options.iter().map(|o| o.id.clone().unwrap_or_default()).collect::<Vec<_>>());
    }
    let max = if p.multiple { p.options.len() } else { 1 };
    json!({
        "msgtype": "m.text", "body": body,
        START: { "question": { "org.matrix.msc1767.text": p.question }, "kind": "org.matrix.msc3381.poll.disclosed", "max_selections": max, "answers": list },
        IG: ig,
    })
}

/// A poll item whose question and answers couldn't be found: a line saying it is a poll, marked
/// so the poll takes its place once a read finds them.
pub(crate) fn unread_poll() -> Value {
    json!({ "msgtype": "m.text", "body": "📊 Poll", "com.omnichat.ig_poll_words": true })
}

/// The user's vote shown at once (`answers`: the answers' places; none takes it back): the
/// counts moved, their choice, and their name under the answers when who chose what is known.
pub(crate) fn apply_own_vote(c: &mut Value, answers: &[String]) {
    let p = &mut c[IG];
    let before: Vec<String> = p["mine"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    for a in &before {
        let n = p["counts"][a].as_i64().unwrap_or(0);
        p["counts"][a] = json!((n - 1).max(0));
        if let Some(l) = p["who"][a].as_array_mut() {
            l.retain(|x| x.as_str() != Some(ME));
        }
    }
    for a in answers {
        let n = p["counts"][a].as_i64().unwrap_or(0);
        p["counts"][a] = json!(n + 1);
        if let Some(l) = p["who"][a].as_array_mut() {
            l.push(json!(ME));
        }
    }
    if p["who"].is_object() {
        let n = p["voters"].as_i64().unwrap_or(0) + i64::from(!answers.is_empty()) - i64::from(!before.is_empty());
        p["voters"] = json!(n.max(0));
    }
    p["mine"] = json!(answers);
}

/// The answers' IDs the user has chosen, as the app's poll read ([Native::group_poll]) gives them.
pub(crate) fn voted_ids(poll: &Value) -> Option<Vec<String>> {
    let opts = poll.get("options").and_then(Value::as_array)?;
    Some(opts.iter().filter(|o| o["is_voted"].as_bool() == Some(true)).filter_map(|o| o.get("id").and_then(id_str)).collect())
}

/// What a vote sends, from the app's answer places (`answers`: the user's choice now, none to
/// take it back): every answer, by its ID, chosen or not. The app sends only the answers that
/// change and the ones kept chosen; sending each answer's state (accepted, live) doesn't hang on
/// what the user had being known here.
pub(crate) fn vote_options(c: &Value, answers: &[String]) -> R<Vec<(String, bool)>> {
    let ids: Vec<String> = c[IG]["option_ids"].as_array().ok_or_else(|| err("this poll can't be voted in from here"))?.iter().map(|v| v.as_str().unwrap_or("").to_string()).collect();
    let want: Vec<usize> = answers.iter().map(|a| a.parse::<usize>().ok().filter(|i| *i < ids.len()).ok_or_else(|| err("unknown answer"))).collect::<R<_>>()?;
    Ok(ids.into_iter().enumerate().map(|(i, id)| (id, want.contains(&i))).collect())
}

/// The form of a new poll in a group chat, as the app sends it ([DM_POLL_CREATE]).
fn create_form(device: &super::Device, thread_id: &str, question: &str, answers: &[String], token: &str) -> Vec<(&'static str, String)> {
    let options: Vec<Value> = answers.iter().map(|a| json!({ "text": a, "media_fbid": null })).collect();
    vec![
        ("poll", json!({ "question": question, "options": options }).to_string()),
        ("action", "send_item".into()),
        ("thread_id", thread_id.to_string()),
        ("thread_ids", Value::from(vec![thread_id]).to_string()),
        ("client_context", token.into()),
        ("offline_threading_id", token.into()),
        ("mutation_token", token.into()),
        ("device_id", device.android_id.clone()),
        ("_uuid", device.device_id.clone()),
    ]
}

/// The form of a vote in a group chat's poll, as the app sends it ([DM_POLL_VOTE]): `options` are
/// the answers' IDs with their new state ([vote_options]).
fn vote_form(device: &super::Device, thread_id: &str, poll_id: &str, options: &[(String, bool)]) -> R<Vec<(&'static str, String)>> {
    let existing: Vec<Value> = options.iter().map(|(id, on)| Ok(json!({ "id": numeric_id(id)?.parse::<u64>().map_err(err)?, "is_voted": on }))).collect::<R<_>>()?;
    Ok(vec![
        ("poll", json!({ "existing_options": existing, "new_options": [] }).to_string()),
        ("poll_question_id", poll_id.to_string()),
        ("action", "send_item".into()),
        ("thread_id", thread_id.to_string()),
        ("thread_ids", Value::from(vec![thread_id]).to_string()),
        ("client_context", String::new()),
        ("offline_threading_id", String::new()),
        ("device_id", device.android_id.clone()),
        ("_uuid", device.device_id.clone()),
    ])
}

/// A JSON value's shape: its keys and the type of each value, never a value (digit-only keys,
/// people's ids, become `<id>`; a list shows its length and its first element's shape). For
/// logs and the live probe of items not read yet.
pub(crate) fn shape(v: &Value, depth: u8) -> Value {
    if depth > 8 {
        return json!("…");
    }
    match v {
        Value::Object(o) => Value::Object(
            o.iter().map(|(k, x)| (if !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()) { "<id>".to_string() } else { k.clone() }, shape(x, depth + 1))).collect(),
        ),
        Value::Array(a) => match a.first() {
            Some(x) => json!([format!("list of {}", a.len()), shape(x, depth + 1)]),
            None => json!([]),
        },
        Value::String(_) => json!("str"),
        Value::Number(_) => json!("num"),
        Value::Bool(_) => json!("bool"),
        Value::Null => json!("null"),
    }
}

// ---- Story poll stickers ----

/// Someone who voted in a poll on the user's story.
#[derive(Debug, Clone)]
pub struct StoryVoter {
    pub user: NUser,
    /// The answer's index.
    pub vote: i64,
    pub ts_ms: i64,
}

/// A page of a story poll's voters.
#[derive(Debug, Clone, Default)]
pub struct StoryVoters {
    pub voters: Vec<StoryVoter>,
    /// Where the next page starts; None at the end.
    pub next_max_id: Option<String>,
}

/// A time in seconds, milliseconds or microseconds, as milliseconds.
fn any_ts_ms(n: i64) -> i64 {
    match n {
        n if n > 100_000_000_000_000 => n / 1000,
        n if n > 100_000_000_000 => n,
        n => n * 1000,
    }
}

/// A `story_poll_voters` answer (`voter_info` or the list at the top).
pub(crate) fn parse_story_voters(v: &Value) -> StoryVoters {
    let info = v.get("voter_info").filter(|i| i.is_object()).unwrap_or(v);
    let voters = info
        .get("voters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|x| {
            let user = parse_user(x.get("user").unwrap_or(x))?;
            let vote = int_at(x, &["vote", "vote_index", "option", "answer"])?;
            Some(StoryVoter { user, vote, ts_ms: any_ts_ms(int_at(x, &["ts", "timestamp", "voted_at"]).unwrap_or(0)) })
        })
        .collect();
    let more = info.get("more_available").and_then(Value::as_bool).unwrap_or(false);
    let next_max_id = id_at(info, &["max_id", "next_max_id"]).filter(|_| more);
    StoryVoters { voters, next_max_id }
}

/// A story's media id (`{pk}` or `{pk}_{owner}`) and a poll id: digits (and the `_`), so they
/// cannot reshape the path.
fn story_path(media_id: &str, poll_id: &str, what: &str) -> R<String> {
    let media_ok = !media_id.is_empty() && media_id.bytes().all(|b| b.is_ascii_digit() || b == b'_') && !media_id.starts_with('_');
    if !media_ok {
        return Err(err(format!("Instagram: not a valid story id: {media_id:?}")));
    }
    Ok(format!("media/{media_id}/{}/{what}/", numeric_id(poll_id)?))
}

/// The signed body of a story poll vote, as aiograpi sends it (`with_action_data`).
fn story_vote_body(device: &super::Device, user_id: &str, vote: u32) -> String {
    let body = json!({ "_uuid": device.device_id, "device_id": device.android_id, "radio_type": "wifi-none", "_uid": user_id, "vote": vote.to_string() });
    format!("SIGNATURE.{body}")
}

impl Native {
    /// Votes on a story's poll sticker (`vote`: the answer's index). Returns the answer (it may
    /// carry the sticker's new tallies).
    pub async fn story_poll_vote(&self, media_id: &str, poll_id: &str, vote: u32) -> R<Value> {
        let path = story_path(media_id, poll_id, "story_poll_vote")?;
        let uid = self.saved_session().map(|s| s.user_id).unwrap_or_default();
        self.authed_post_form(&path, &[("signed_body", story_vote_body(&self.device, &uid, vote))]).await
    }

    /// A page of who voted what in a poll on the user's own story; `max_id`: the previous page's
    /// `next_max_id`.
    pub async fn story_poll_voters(&self, media_id: &str, poll_id: &str, max_id: Option<&str>) -> R<StoryVoters> {
        let path = story_path(media_id, poll_id, "story_poll_voters")?;
        let q: Vec<(&str, String)> = max_id.filter(|m| !m.is_empty()).map(|m| vec![("max_id", m.to_string())]).unwrap_or_default();
        let v = self.authed_get(&path, &q).await?;
        Ok(parse_story_voters(&v))
    }

    /// Makes a poll in a group chat (`answers` in their order; the app always lets several be
    /// chosen). Empty question or fewer than two answers are refused before any request.
    pub async fn create_dm_poll(&self, thread_id: &str, question: &str, answers: &[String]) -> R<()> {
        let tid = numeric_id(thread_id)?;
        let answers: Vec<String> = answers.iter().map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect();
        if question.trim().is_empty() || answers.len() < 2 {
            return Err(err("a poll needs a question and at least two answers"));
        }
        let token = super::direct::mutation_token();
        let form = create_form(&self.device, tid, question.trim(), &answers, &token);
        self.authed_post_form(DM_POLL_CREATE, &form).await.map(|_| ())
    }

    /// A group chat's poll as the app reads it when its voting screen opens
    /// (`GET direct_v2/group_poll/{poll_id}/`): its answers with `id`, `is_voted`, `voter_igids`.
    pub async fn group_poll(&self, poll_id: &str) -> R<Value> {
        let pid = numeric_id(poll_id)?;
        self.authed_get(&format!("direct_v2/group_poll/{pid}/"), &[]).await
    }

    /// Who chose one answer of a group chat's poll, as the app lists them
    /// (`GET direct_v2/group_poll/{poll_id}/options/{option_id}/`).
    pub async fn group_poll_option(&self, poll_id: &str, option_id: &str) -> R<Value> {
        let pid = numeric_id(poll_id)?;
        let oid = numeric_id(option_id)?;
        self.authed_get(&format!("direct_v2/group_poll/{pid}/options/{oid}/"), &[]).await
    }

    /// Votes in a group chat's poll (`options`: the answers' IDs with their new state, from
    /// [vote_options]).
    pub async fn vote_dm_poll(&self, thread_id: &str, poll_id: &str, options: &[(String, bool)]) -> R<()> {
        let tid = numeric_id(thread_id)?;
        let pid = numeric_id(poll_id)?;
        if options.is_empty() {
            return Ok(());
        }
        let form = vote_form(&self.device, tid, pid, options)?;
        self.authed_post_form(DM_POLL_VOTE, &form).await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A poll in the shape the web and Messenger use, nested in an XMA card as it may come.
    fn poll_item() -> Value {
        json!({
            "item_id": "1", "item_type": "xma_poll",
            "xma_poll": [{ "poll": {
                "poll_id": "1790001", "question_text": "Ce soir ?", "is_multi_option": false,
                "options": [
                    { "option_id": "11", "text": "Oui", "vote_count": 2, "voters": [{ "pk": "2222" }, "1111"], "viewer_has_voted": true },
                    { "option_id": 12, "option_text": "Non", "vote_count": "1", "voter_ids": [3333] }
                ]
            } }]
        })
    }

    #[test]
    fn a_poll_is_found_wherever_it_is() {
        let raw = poll_item();
        assert!(looks_like_poll("xma_poll", &raw));
        assert!(looks_like_poll("generic_xma", &json!({ "generic_xma": [{ "poll_v2": {} }] })));
        assert!(!looks_like_poll("text", &json!({ "text": "poll?" })));
        assert!(!looks_like_poll("media", &json!({ "media": { "title": "x" } })));
        let p = parse_dm_poll(&raw).unwrap();
        assert_eq!((p.poll_id.as_deref(), p.question.as_str(), p.multiple), (Some("1790001"), "Ce soir ?", false));
        assert_eq!(p.options[0], DmOption { id: Some("11".into()), text: "Oui".into(), count: Some(2), voters: Some(vec!["2222".into(), "1111".into()]), viewer_voted: true });
        assert_eq!((p.options[1].id.as_deref(), p.options[1].text.as_str(), p.options[1].count), (Some("12"), "Non", Some(1)));
        assert_eq!(p.options[1].voters, Some(vec!["3333".to_string()]));
        // One answer only, or no question: not a poll.
        assert!(parse_dm_poll(&json!({ "question": "Q", "options": [{ "text": "A" }] })).is_none());
        assert!(parse_dm_poll(&json!({ "options": [{ "text": "A" }, { "text": "B" }] })).is_none());
    }

    #[test]
    fn votes_listed_on_the_poll_name_the_voters() {
        let raw = json!({ "poll": { "id": 5, "question": { "text": "Où ?" }, "max_selections": 2,
            "options": [{ "id": "a1", "title": "Ici" }, { "id": "a2", "title": "Là" }],
            "votes": [{ "option_id": "a2", "voter_id": 2222 }, { "option_id": "a1", "user": { "pk": "1111" } }, { "option_id": "a2", "voter_id": "1111" }] } });
        let p = parse_dm_poll(&raw).unwrap();
        assert!(p.multiple);
        assert_eq!(p.options[0].voters, Some(vec!["1111".to_string()]));
        assert_eq!(p.options[1].voters, Some(vec!["2222".to_string(), "1111".to_string()]));
        let c = dm_poll_content(&p, "1111");
        let v = crate::polls::view(&c, &[], ME).unwrap();
        assert_eq!((v["max"].as_u64(), v["total"].as_i64(), v["mine"].clone()), (Some(2), Some(2), json!(["0", "1"])));
    }

    #[test]
    fn a_poll_becomes_the_apps_poll_card() {
        let c = dm_poll_content(&parse_dm_poll(&poll_item()).unwrap(), "1111");
        let v = crate::polls::view(&c, &[], ME).unwrap();
        assert_eq!(v["question"], "Ce soir ?");
        let alice = Inbox::user_id("instagram", "2222");
        let bob = Inbox::user_id("instagram", "3333");
        assert_eq!(v["answers"], json!([
            { "id": "0", "text": "Oui", "count": 2, "mine": true, "voters": [alice, ME] },
            { "id": "1", "text": "Non", "count": 1, "mine": false, "voters": [bob] },
        ]));
        assert_eq!((v["total"].as_i64(), v["voters_known"].as_bool(), v["multiple"].as_bool()), (Some(3), Some(true), Some(false)));
        assert_eq!(c[IG]["poll_id"], "1790001");
        assert_eq!(c[IG]["option_ids"], json!(["11", "12"]));
        assert_eq!(c["body"], "📊 Ce soir ?\n• Oui\n• Non");
        // Every answer, in order, with its state.
        assert_eq!(vote_options(&c, &["1".into()]).unwrap(), [("11".to_string(), false), ("12".to_string(), true)]);
        assert_eq!(vote_options(&c, &[]).unwrap(), [("11".to_string(), false), ("12".to_string(), false)]);
        assert_eq!(vote_options(&c, &["0".into(), "1".into()]).unwrap(), [("11".to_string(), true), ("12".to_string(), true)]);
        assert!(vote_options(&c, &["7".into()]).is_err());
        // Counts only (no voters): who chose what isn't claimed.
        let p = DmPoll { question: "Q".into(), options: vec![DmOption { text: "A".into(), count: Some(4), ..Default::default() }, DmOption { text: "B".into(), ..Default::default() }], ..Default::default() };
        let c = dm_poll_content(&p, "1111");
        let v = crate::polls::view(&c, &[], ME).unwrap();
        assert_eq!((v["answers"][0]["count"].as_i64(), v["voters_known"].as_bool(), v["total"].as_i64()), (Some(4), Some(false), Some(4)));
        assert!(c[IG].get("option_ids").is_none() && c[IG].get("poll_id").is_none());
        assert!(vote_options(&c, &["1".into()]).is_err(), "no answer IDs: no vote");
    }

    #[test]
    fn the_users_vote_shows_at_once() {
        let mut c = dm_poll_content(&parse_dm_poll(&poll_item()).unwrap(), "1111");
        apply_own_vote(&mut c, &["1".into()]);
        let v = crate::polls::view(&c, &[], ME).unwrap();
        assert_eq!((v["answers"][0]["count"].as_i64(), v["answers"][1]["count"].as_i64()), (Some(1), Some(2)));
        assert_eq!(v["answers"][1]["voters"], json!([Inbox::user_id("instagram", "3333"), ME]));
        assert_eq!((v["mine"].clone(), v["total"].as_i64()), (json!(["1"]), Some(3)));
        apply_own_vote(&mut c, &[]);
        let v = crate::polls::view(&c, &[], ME).unwrap();
        assert_eq!((v["answers"][1]["count"].as_i64(), v["mine"].clone(), v["total"].as_i64()), (Some(1), json!([]), Some(2)));
        assert!(crate::ig::poll_votes_changed(&dm_poll_content(&parse_dm_poll(&poll_item()).unwrap(), "1111"), &c));
    }

    #[test]
    fn shapes_show_no_values() {
        let s = shape(&json!({ "a": "secret", "2222": { "n": 5, "ok": true, "x": null }, "l": [{ "t": "hi" }, {}], "e": [] }), 0);
        assert_eq!(s, json!({ "a": "str", "<id>": { "n": "num", "ok": "bool", "x": "null" }, "l": ["list of 2", { "t": "str" }], "e": [] }));
        assert!(!s.to_string().contains("secret") && !s.to_string().contains("2222"));
    }

    #[test]
    fn story_voters_parse() {
        let v = json!({ "voter_info": { "poll_id": 17900000000000001u64, "max_id": "abc", "more_available": true,
            "voters": [
                { "user": { "pk": 2222, "username": "alice", "full_name": "Alice", "profile_pic_url": "https://example.invalid/a.jpg" }, "vote": 1, "ts": 1_765_600_000 },
                { "user": { "pk": "3333", "username": "bob" }, "vote": "0", "ts": 1_765_600_001_000_000_i64 },
                { "user": { "username": "nobody" }, "vote": 0 },
                { "user": { "pk": 4444 } }
            ] }, "status": "ok" });
        let p = parse_story_voters(&v);
        let got: Vec<(&str, &str, i64, i64)> = p.voters.iter().map(|x| (x.user.pk.as_str(), x.user.username.as_str(), x.vote, x.ts_ms)).collect();
        assert_eq!(got, [("2222", "alice", 1, 1_765_600_000_000), ("3333", "bob", 0, 1_765_600_001_000)]);
        assert_eq!(p.next_max_id.as_deref(), Some("abc"));
        let last = parse_story_voters(&json!({ "voter_info": { "voters": [], "max_id": "abc", "more_available": false } }));
        assert!(last.voters.is_empty() && last.next_max_id.is_none());
        assert!(parse_story_voters(&json!({ "voters": [{ "pk": 5, "vote": 2 }] })).voters[0].vote == 2);
    }

    #[test]
    fn story_paths_and_vote_body() {
        assert_eq!(story_path("3500000000000000001_2222", "17900000000000001", "story_poll_vote").unwrap(), "media/3500000000000000001_2222/17900000000000001/story_poll_vote/");
        assert!(story_path("1/../x", "1", "story_poll_vote").is_err());
        assert!(story_path("_1", "1", "story_poll_vote").is_err());
        assert!(story_path("1", "1?x", "story_poll_voters").is_err());
        let d = super::super::Device::generate();
        let b = story_vote_body(&d, "1111", 1);
        let v: Value = serde_json::from_str(b.strip_prefix("SIGNATURE.").unwrap()).unwrap();
        assert_eq!(v, json!({ "_uuid": d.device_id, "device_id": d.android_id, "radio_type": "wifi-none", "_uid": "1111", "vote": "1" }));
    }

    /// The reported case: a poll voted for by more people than the chat's items list showed
    /// only some of them; the app's read gives them all, and its people their names.
    #[test]
    fn a_polls_results_come_from_the_apps_read() {
        let read = json!({
            "poll_question_text": "Q",
            "poll_config": {"allow_multiple": true},
            "options": [
                {"id": 11, "text": "A", "is_voted": true, "voter_igids": ["1", "2", "3", "4", "5"]},
                {"id": "12", "text": "B", "is_voted": false, "voter_igids": [6]},
            ],
        });
        let p = parse_app_poll(&read, "99").unwrap();
        assert_eq!(p.poll_id.as_deref(), Some("99"));
        assert_eq!(p.options[0].voters.as_ref().unwrap().len(), 5);
        assert_eq!(p.options[0].count, Some(5));
        assert!(p.options[0].viewer_voted && !p.options[1].viewer_voted);
        assert_eq!(p.options[1].id.as_deref(), Some("12"));
        assert_eq!(p.options[1].voters.as_deref(), Some(&["6".to_string()][..]));
        let c = dm_poll_content(&p, "1");
        assert_eq!(c[IG]["counts"]["0"], 5);
        assert_eq!(c[IG]["voters"], 6);
        assert_eq!(c[IG]["mine"], json!(["0"]));
        assert!(parse_app_poll(&json!({"options": [{"id": 1}]}), "9").is_none());
        // An answer whose voters are left out has them unknown, not none.
        let part = parse_app_poll(&json!({"options": [{"id": 1, "voter_igids": ["1"]}, {"id": 2}]}), "9").unwrap();
        assert_eq!((part.options[1].count, part.options[1].voters.is_none()), (None, true));
        assert!(dm_poll_content(&part, "1")[IG].get("voters").is_none());
        let who = option_voters(&json!({"voters": [{"pk": "7", "full_name": "", "username": "seven", "profile_pic_url": "https://x/p.jpg"}, {"username": "nopk"}]}));
        assert_eq!(who, vec![("7".to_string(), "seven".to_string(), "https://x/p.jpg".to_string())]);
    }

    #[test]
    fn a_cards_answers_keep_their_order() {
        let p = parse_dm_poll(&poll_item()).unwrap();
        let mut moved = p.clone();
        moved.options.reverse();
        let back = in_order(&moved, &["11".into(), "12".into()]);
        assert_eq!(back, p);
        assert_eq!(in_order(&moved, &["11".into(), "99".into()]), moved, "other answers: as given");
        assert_eq!(in_order(&moved, &["11".into()]), moved);
    }

    #[test]
    fn what_the_user_chose_comes_from_the_apps_poll_read() {
        let read = json!({ "options": [{ "id": 11, "is_voted": false }, { "id": "12", "is_voted": true }], "has_viewer_voted": true });
        assert_eq!(voted_ids(&read).unwrap(), ["12"]);
        assert!(voted_ids(&json!({})).is_none());
    }

    #[test]
    fn a_new_dm_poll_is_sent_as_the_app_sends_it() {
        let d = super::super::Device::generate();
        let f = create_form(&d, "340282366841710300949128100000000001", "Ce soir ?", &["Oui".into(), "Non".into()], "7123");
        let get = |k: &str| f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        let poll: Value = serde_json::from_str(get("poll").unwrap()).unwrap();
        assert_eq!(poll, json!({ "question": "Ce soir ?", "options": [{ "text": "Oui", "media_fbid": null }, { "text": "Non", "media_fbid": null }] }));
        assert_eq!((get("client_context"), get("offline_threading_id"), get("mutation_token")), (Some("7123"), Some("7123"), Some("7123")));
        assert_eq!((get("action"), get("thread_id")), (Some("send_item"), Some("340282366841710300949128100000000001")));
        assert_eq!(get("thread_ids"), Some(r#"["340282366841710300949128100000000001"]"#));
    }

    #[test]
    fn a_dm_vote_is_sent_as_the_app_sends_it() {
        assert!(dm_vote_known());
        let d = super::super::Device::generate();
        let f = vote_form(&d, "340282366841710300949128100000000001", "17900000000000001", &[("18000000000000011".into(), false), ("18000000000000012".into(), true)]).unwrap();
        let get = |k: &str| f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        let poll: Value = serde_json::from_str(get("poll").unwrap()).unwrap();
        assert_eq!(poll, json!({ "existing_options": [{ "id": 18000000000000011u64, "is_voted": false }, { "id": 18000000000000012u64, "is_voted": true }], "new_options": [] }));
        assert_eq!(get("poll_question_id"), Some("17900000000000001"));
        assert_eq!(get("thread_ids"), Some(r#"["340282366841710300949128100000000001"]"#));
        assert_eq!((get("action"), get("client_context"), get("offline_threading_id")), (Some("send_item"), Some(""), Some("")));
        assert_eq!(get("device_id"), Some(d.android_id.as_str()));
        assert!(vote_form(&d, "1", "2", &[("x1".into(), true)]).is_err(), "an answer ID is a number");
    }

    /// Reads the chats of the session `native::tests::live_login` saved and prints the STRUCTURE
    /// (keys and value types, never a value) of every item that looks like a poll (its type or a
    /// key says "poll") and of every view-once photo or video, and whether each poll was read.
    /// Reads only. `IG_PROBE_THREAD` (a thread id) reads that chat further back instead of the
    /// inbox's group chats. Run with:
    ///   IG_LIVE_DIR=... cargo test --lib ig::native::polls::tests::live_poll_probe -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_poll_probe() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else {
            return println!("(set IG_LIVE_DIR to the directory live_login used)");
        };
        let inbox = std::sync::Arc::new(Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        if n.saved_session().is_none() {
            return println!("(no saved native session: run live_login first)");
        }
        let pause = || tokio::time::sleep(std::time::Duration::from_millis(1500));
        let mut threads: Vec<(String, usize)> = vec![];
        let mut items: Vec<super::super::direct::NItem> = vec![];
        if let Ok(t) = std::env::var("IG_PROBE_THREAD") {
            threads.push((t, 10));
        } else {
            let mut cursor: Option<String> = None;
            for page in 0..3 {
                let p = match n.inbox(cursor.as_deref(), 20).await {
                    Ok(p) => p,
                    Err(e) => return println!("INBOX error: {e}"),
                };
                println!("inbox page {page}: {} chats", p.threads.len());
                for t in p.threads {
                    if t.is_group {
                        threads.push((t.thread_id.clone(), 2));
                    }
                    items.extend(t.items);
                }
                cursor = p.next_cursor;
                if cursor.is_none() {
                    break;
                }
                pause().await;
            }
        }
        for (tid, pages) in &threads {
            let mut cursor: Option<String> = None;
            for _ in 0..*pages {
                pause().await;
                match n.thread(tid, cursor.as_deref(), 20).await {
                    Ok(t) => {
                        items.extend(t.items);
                        cursor = Some(t.oldest_cursor).filter(|c| t.has_older && !c.is_empty());
                    }
                    Err(e) => {
                        println!("THREAD error: {e}");
                        break;
                    }
                }
                if cursor.is_none() {
                    break;
                }
            }
        }
        let mut kinds = std::collections::BTreeMap::<String, usize>::new();
        let mut seen = std::collections::HashSet::new();
        for it in items.iter().filter(|i| seen.insert(i.item_id.clone())) {
            *kinds.entry(it.kind.clone()).or_default() += 1;
            if looks_like_poll(&it.kind, &it.raw) {
                let read = parse_dm_poll(&it.raw).map(|p| format!("question {} chars, {} answers, voters given: {}", p.question.chars().count(), p.options.len(), p.options.iter().all(|o| o.voters.is_some())));
                println!("POLL item_type {:?}: read: {}\n  {}", it.kind, read.unwrap_or_else(|| "NO".into()), shape(&it.raw, 0));
                // The list-items poll's ids and versions (which item is which poll), and its
                // buttons' links with their numbers masked (where a vote may go).
                for p in it.raw.get("direct_group_poll_v1").and_then(Value::as_array).into_iter().flatten() {
                    let mask = |s: &str| s.chars().map(|c| if c.is_ascii_digit() { 'N' } else { c }).collect::<String>();
                    let ctas: Vec<String> = p["cta_buttons"].as_array().into_iter().flatten().map(|c| format!("{} {}", c["cta_type"].as_str().unwrap_or(""), mask(c["action_url"].as_str().unwrap_or("")))).collect();
                    println!(
                        "  item {} ts {} poll {} version {} by_viewer {} ctas {ctas:?}",
                        it.item_id,
                        it.raw["timestamp"],
                        p["list_items_id"],
                        p["version"],
                        it.raw["is_sent_by_viewer"]
                    );
                }
            } else if matches!(it.kind.as_str(), "raven_media" | "visual_media") || it.raw.get("visual_media").is_some() {
                println!("VIEW-ONCE item_type {:?}:\n  {}", it.kind, shape(&it.raw, 0));
            }
        }
        println!("{} chats read, {} items, kinds {kinds:?}", threads.len(), seen.len());
    }

    /// Reads a group chat's poll items (`IG_PROBE_THREAD`) and prints, for each, its time, version
    /// and per answer the count, how many voters are listed and whether the account is among
    /// them, with the answers' ids masked but compared to the voters list's. Reads only; no
    /// question, answer or name. Run with:
    ///   IG_LIVE_DIR=... IG_PROBE_THREAD=<thread id> cargo test --lib ig::native::polls::tests::live_dm_poll_read -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_dm_poll_read() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let (Ok(dir), Ok(tid)) = (std::env::var("IG_LIVE_DIR"), std::env::var("IG_PROBE_THREAD")) else {
            return println!("(set IG_LIVE_DIR and IG_PROBE_THREAD)");
        };
        let inbox = std::sync::Arc::new(Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        let me = n.saved_session().expect("a saved native session").user_id;
        let t = n.thread(&tid, None, 30).await.expect("the chat");
        let mut items: Vec<_> = t.items.iter().filter(|i| i.raw.get("direct_group_poll_v1").is_some()).collect();
        items.sort_by_key(|i| i.raw["timestamp"].as_i64().unwrap_or(0));
        // The poll as the app's voting screen reads it.
        if let Some(it) = items.last() {
            let p = parse_list_poll(&it.raw).expect("the poll read");
            match n.group_poll(p.poll_id.as_deref().unwrap_or("")).await {
                Ok(v) => {
                    println!("GROUP_POLL shape: {}", shape(&v, 0));
                    let opts = v.pointer("/poll/options").or_else(|| v.get("options")).and_then(Value::as_array).cloned().unwrap_or_default();
                    if let Some(o) = opts.first().and_then(|o| o.get("id")).and_then(id_str) {
                        match n.group_poll_option(p.poll_id.as_deref().unwrap_or(""), &o).await {
                            Ok(v) => println!("OPTION shape: {}", shape(&v, 0)),
                            Err(e) => println!("OPTION error: {e}"),
                        }
                    }
                    for (i, o) in opts.iter().enumerate() {
                        let voters: Vec<String> = o["voter_igids"].as_array().map(|l| l.iter().filter_map(id_str).collect()).unwrap_or_default();
                        let same = o.get("id").and_then(id_str) == p.options.get(i).and_then(|x| x.id.clone());
                        let text = o["text"].as_str().unwrap_or("");
                        let title = (1..=8).find(|k| it.raw["direct_group_poll_v1"][0].get(format!("list_item_title_text_{k}")).and_then(Value::as_str) == Some(text));
                        let ids: Vec<String> = (1..=8).filter_map(|k| it.raw["direct_group_poll_v1"][0].get(format!("list_item_id_{k}")).and_then(id_str)).collect();
                        let id_at = o.get("id").and_then(id_str).and_then(|x| ids.iter().position(|y| *y == x)).map(|k| k + 1);
                        println!("  option {i}: is_voted {} voters {} me {} id = item's {same} (its text is the item's title {title:?}, its id the item's id {id_at:?})", o["is_voted"], voters.len(), voters.contains(&me));
                    }
                }
                Err(e) => println!("GROUP_POLL error: {e}"),
            }
        }
        for it in items {
            let p = it.raw["direct_group_poll_v1"].as_array().and_then(|a| a.first()).cloned().unwrap_or_default();
            let keys: Vec<String> = p.as_object().map(|o| o.keys().filter(|k| k.contains("voter") || k.contains("viewer") || k.contains("selected") || k.contains("voted")).cloned().collect()).unwrap_or_default();
            println!("item ts {} version {} by_viewer {} voter keys {keys:?}", it.raw["timestamp"], p["version"], it.raw["is_sent_by_viewer"]);
            // Which answer is the one `IG_PROBE_ANSWER` names (compared, never printed).
            if let Ok(a) = std::env::var("IG_PROBE_ANSWER") {
                let at: Vec<usize> = (1..=8).filter(|i| p.get(format!("list_item_title_text_{i}")).and_then(Value::as_str).is_some_and(|t| t.trim().eq_ignore_ascii_case(a.trim()))).collect();
                println!("  the answer named is at {at:?}");
            }
            // Which answer the item's line names (compared, never printed).
            let line = p.pointer("/action_log/description").and_then(Value::as_str).unwrap_or("");
            let named: Vec<usize> = (1..=8).filter(|i| p.get(format!("list_item_title_text_{i}")).and_then(Value::as_str).is_some_and(|t| !t.is_empty() && line.contains(t))).collect();
            println!("  line names answers {named:?} ({} chars)", line.chars().count());
            for i in 1..=8 {
                if p.get(format!("list_item_title_text_{i}")).is_none() {
                    break;
                }
                let voters: Vec<String> = p.get(format!("list_item_voter_igids_{i}")).and_then(Value::as_array).map(|l| l.iter().filter_map(id_str).collect()).unwrap_or_default();
                let other: Vec<String> = p.as_object().into_iter().flatten().filter(|(k, _)| k.ends_with(&format!("_{i}")) && !k.starts_with("list_item_title") && !k.starts_with("list_item_id") && !k.contains("voter_igids") && !k.contains("total_votes")).map(|(k, v)| format!("{k}={}", if v.is_boolean() || v.is_number() { v.to_string() } else { "…".into() })).collect();
                println!("  answer {i}: count {} voters {} me {} id given {} {other:?}", p[format!("list_item_total_votes_count_{i}")], voters.len(), voters.contains(&me), p.get(format!("list_item_id_{i}")).is_some());
            }
        }
    }

    /// Live check of a vote in a group chat's poll (`IG_PROBE_THREAD`: the chat), on the session
    /// `live_login` saved: the newest poll there, our choice before, a vote for `IG_POLL_VOTE`
    /// (answer places, comma-separated; empty takes the vote back), our choice as Instagram then
    /// gives it, and our choice before put back (`IG_POLL_KEEP=1` leaves the vote, to look at it
    /// in the app). A real vote the chat's members see. Prints
    /// places and counts only (no question, answer or name). Run with:
    ///   IG_LIVE_DIR=... IG_PROBE_THREAD=<thread id> IG_POLL_VOTE=1 cargo test --lib ig::native::polls::tests::live_dm_poll_vote -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_dm_poll_vote() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let (Ok(dir), Ok(tid), Ok(vote)) = (std::env::var("IG_LIVE_DIR"), std::env::var("IG_PROBE_THREAD"), std::env::var("IG_POLL_VOTE")) else {
            return println!("(set IG_LIVE_DIR, IG_PROBE_THREAD and IG_POLL_VOTE)");
        };
        let inbox = std::sync::Arc::new(Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        let me = n.saved_session().expect("a saved native session").user_id;
        // The newest poll item of the chat, as the engine keeps it.
        async fn read(n: &Native, tid: &str, me: &str) -> (DmPoll, Value) {
            let t = n.thread(tid, None, 30).await.expect("the chat");
            let it = t.items.iter().filter(|i| i.raw.get("direct_group_poll_v1").is_some()).max_by_key(|i| i.raw["timestamp"].as_i64().unwrap_or(0)).expect("a poll in the chat");
            let p = parse_list_poll(&it.raw).expect("the poll read");
            let c = dm_poll_content(&p, me);
            (p, c)
        }
        let mine = |c: &Value| c[IG]["mine"].clone();
        let (p, c) = read(&n, &tid, &me).await;
        println!("poll: {} answers, ids given {}, poll id given {}, multiple {}", p.options.len(), c[IG].get("option_ids").is_some(), p.poll_id.is_some(), p.multiple);
        println!("counts before {} ours {}", c[IG]["counts"], mine(&c));
        let before: Vec<String> = mine(&c).as_array().unwrap().iter().filter_map(|x| x.as_str().map(String::from)).collect();
        let want: Vec<String> = vote.split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect();
        let pid = p.poll_id.clone().expect("the poll's id");
        let had = voted_ids(&n.group_poll(&pid).await.expect("the app's poll read")).unwrap_or_default();
        println!("app's read: ours {:?}", had.iter().map(|h| p.options.iter().position(|o| o.id.as_deref() == Some(h.as_str()))).collect::<Vec<_>>());
        let opts = vote_options(&c, &want).unwrap();
        println!("vote sends {} answers: {:?}", opts.len(), opts.iter().map(|(_, on)| on).collect::<Vec<_>>());
        match n.vote_dm_poll(&tid, &pid, &opts).await {
            Ok(()) => println!("VOTE: accepted"),
            Err(e) => return println!("VOTE error: {e}"),
        }
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        let (p2, c2) = read(&n, &tid, &me).await;
        let had2 = voted_ids(&n.group_poll(&pid).await.expect("the app's poll read")).unwrap_or_default();
        let me_in: Vec<bool> = p2.options.iter().map(|o| o.voters.iter().flatten().any(|v| *v == me)).collect();
        // The items may list the answers in another order now: compared by their IDs.
        let wanted: Vec<String> = want.iter().filter_map(|w| w.parse::<usize>().ok()).filter_map(|i| p.options.get(i)?.id.clone()).collect();
        let chosen: Vec<String> = p2.options.iter().filter(|o| o.voters.iter().flatten().any(|v| *v == me)).filter_map(|o| o.id.clone()).collect();
        println!("counts after {} (me in voters {me_in:?}); our answers as wanted: items {}, the app's read {}", c2[IG]["counts"], chosen == wanted, { let mut h = had2.clone(); h.sort(); let mut w = wanted.clone(); w.sort(); h == w });
        let per: Vec<usize> = p2.options.iter().map(|o| o.voters.as_ref().map_or(0, Vec::len)).collect();
        println!("voters listed per answer after {per:?}");
        if std::env::var("IG_POLL_KEEP").as_deref() == Ok("1") {
            return println!("KEPT: the vote stays (take it back with IG_POLL_VOTE= and no IG_POLL_KEEP)");
        }
        let back = vote_options(&c2, &before).unwrap();
        match n.vote_dm_poll(&tid, &pid, &back).await {
            Ok(()) => println!("RESTORE: accepted"),
            Err(e) => return println!("RESTORE error: {e}"),
        }
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        let (_, c3) = read(&n, &tid, &me).await;
        let had3 = voted_ids(&n.group_poll(&pid).await.expect("the app's poll read")).unwrap_or_default();
        println!("counts restored {} ours from the app's read {} answers (before {before:?})", c3[IG]["counts"], had3.len());
    }

    /// Live check of the story poll calls on the session `live_login` saved. Who voted on a poll
    /// of the user's own story (`IG_STORY_MEDIA`, `IG_STORY_POLL`), printed as counts per answer
    /// (no names); with `IG_STORY_VOTE` (an answer's index) it votes instead, on someone else's
    /// story: a real vote they see. Run with:
    ///   IG_LIVE_DIR=... IG_STORY_MEDIA=<media id> IG_STORY_POLL=<poll id> [IG_STORY_VOTE=0] cargo test --lib ig::native::polls::tests::live_story_poll -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_story_poll() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let (Ok(dir), Ok(media), Ok(poll)) = (std::env::var("IG_LIVE_DIR"), std::env::var("IG_STORY_MEDIA"), std::env::var("IG_STORY_POLL")) else {
            return println!("(set IG_LIVE_DIR, IG_STORY_MEDIA and IG_STORY_POLL)");
        };
        let inbox = std::sync::Arc::new(Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        if let Some(vote) = std::env::var("IG_STORY_VOTE").ok().and_then(|v| v.parse::<u32>().ok()) {
            match n.story_poll_vote(&media, &poll, vote).await {
                Ok(v) => println!("VOTE OK: answer shape {}", shape(&v, 0)),
                Err(e) => println!("VOTE error: {e}"),
            }
            return;
        }
        let mut max_id: Option<String> = None;
        let mut counts = std::collections::BTreeMap::<i64, usize>::new();
        for page in 0..5 {
            match n.story_poll_voters(&media, &poll, max_id.as_deref()).await {
                Ok(p) => {
                    for v in &p.voters {
                        *counts.entry(v.vote).or_default() += 1;
                    }
                    println!("VOTERS page {page}: {} voters", p.voters.len());
                    max_id = p.next_max_id;
                }
                Err(e) => return println!("VOTERS error: {e}"),
            }
            if max_id.is_none() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        }
        println!("VOTERS by answer: {counts:?}, more: {}", max_id.is_some());
    }
}
