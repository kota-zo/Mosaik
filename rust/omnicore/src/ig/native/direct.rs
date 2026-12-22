//! Direct messages over the app's private API (`direct_v2`): the inbox, one thread's items,
//! sending text, reactions, unsending, and read receipts. The web client cannot run on a native session
//! (instagram.com sends it to /challenge/), so the engine reads DMs through here instead.
//!
//! Request and response shapes are written from the app's calls and from maintained reference
//! clients (instagrapi, aiograpi) read only as a specification, never copied. Every timestamp
//! the API returns in this family is in MICROseconds; the structs here carry milliseconds.

use serde_json::Value;

use super::{Device, Native, R, err};

/// A participant of a thread.
#[derive(Debug, Clone)]
pub struct NUser {
    pub pk: String,
    pub username: String,
    pub full_name: String,
    pub pic: String,
    /// Their Facebook (messaging) id, what calls name them by (`interop_messaging_user_fbid`);
    /// empty when not given.
    pub fbid: String,
}

/// One message ("item") of a thread.
#[derive(Debug, Clone)]
pub struct NItem {
    pub item_id: String,
    /// The sender's pk.
    pub user_id: String,
    pub ts_ms: i64,
    /// The API's `item_type`: "text", "media", "link", "like", "reel_share", "media_share",
    /// "clip", "voice_media", "raven_media", "action_log", "placeholder", ...
    pub kind: String,
    /// The text of a "text" item, the link text of a "link" item; None for other kinds.
    pub text: Option<String>,
    /// The item id this one replies to.
    pub reply_to: Option<String>,
    /// Its reactions as they are now, one per person (empty: none, or all taken back).
    pub reactions: Vec<NReaction>,
    /// The item as received, for kinds the engine renders itself.
    pub raw: Value,
}

/// One person's reaction to an item.
#[derive(Debug, Clone, PartialEq)]
pub struct NReaction {
    /// The reacting person's pk.
    pub sender: String,
    pub emoji: String,
    pub ts_ms: i64,
}

/// A thread (a conversation), with the page of items the request returned.
#[derive(Debug, Clone)]
pub struct NThread {
    pub thread_id: String,
    /// The short thread id (may be empty).
    pub thread_v2_id: String,
    pub title: String,
    pub is_group: bool,
    /// The other participants.
    pub users: Vec<NUser>,
    pub last_activity_ms: i64,
    /// Newest first, as the API gives them.
    pub items: Vec<NItem>,
    pub has_older: bool,
    /// The answer says where older items start, or that there are none (a preview may not).
    pub older_known: bool,
    /// Where the next (older) page of items starts.
    pub oldest_cursor: String,
    pub muted: bool,
    pub pinned: bool,
    /// Per participant pk, the timestamp (ms) of the last item they saw.
    pub read_upto: Vec<(String, i64)>,
    pub marked_unread: bool,
}

/// A page of the inbox. `seq_id` and `snapshot_at_ms` are what the realtime (IRIS) subscription
/// starts from, so it picks up exactly after this snapshot.
#[derive(Debug, Clone)]
pub struct NInbox {
    pub threads: Vec<NThread>,
    /// The logged-in account itself (its username and picture), when the answer names it.
    pub viewer: Option<NUser>,
    /// The cursor of the next (older) page, None at the end.
    pub next_cursor: Option<String>,
    pub seq_id: i64,
    pub snapshot_at_ms: i64,
}

/// The navigation chain the app reports with a send, in the header and the form alike (the
/// reference clients send this one: feed, then the inbox, then the thread).
pub(super) const NAV_CHAIN: &str = "1qT:feed_timeline:1,1qT:feed_timeline:2,1qT:feed_timeline:3,7Az:direct_inbox:4,7Az:direct_inbox:5,5rG:direct_thread:7";

impl Native {
    /// One page of the DM inbox (`direct_v2/inbox/`), with up to 10 recent items per thread.
    /// `cursor` is a previous page's `next_cursor`.
    pub async fn inbox(&self, cursor: Option<&str>, limit: u32) -> R<NInbox> {
        let mut q: Vec<(&str, String)> = vec![
            ("eb_device_id", "0".into()),
            ("igd_request_log_tracking_id", super::new_uuid()),
            ("visual_message_return_type", "unseen".into()),
            ("thread_message_limit", "10".into()),
            ("persistentBadging", "true".into()),
            ("limit", limit.to_string()),
            ("is_prefetching", "false".into()),
            ("include_old_mrs", "false".into()),
            ("no_pending_badge", "true".into()),
            ("push_disabled", "false".into()),
        ];
        match cursor.filter(|c| !c.is_empty()) {
            Some(c) => {
                q.push(("cursor", c.to_string()));
                q.push(("direction", "older".into()));
                q.push(("fetch_reason", "page_scroll".into()));
            }
            None => q.push(("fetch_reason", "initial_snapshot".into())),
        }
        let v = self.authed_get("direct_v2/inbox/", &q).await?;
        if v.get("inbox").is_none() {
            return Err(err("Instagram inbox: no inbox in the answer"));
        }
        Ok(parse_inbox(&v))
    }

    /// One thread with a page of its items (`direct_v2/threads/{id}/`), newest first; `cursor`
    /// is a previous page's `oldest_cursor`, to read further back.
    pub async fn thread(&self, thread_id: &str, cursor: Option<&str>, limit: u32) -> R<NThread> {
        let id = numeric_id(thread_id)?;
        let mut q: Vec<(&str, String)> =
            vec![("visual_message_return_type", "unseen".into()), ("direction", "older".into()), ("limit", limit.to_string())];
        if let Some(c) = cursor.filter(|c| !c.is_empty()) {
            q.push(("cursor", c.to_string()));
        }
        let v = self.authed_get(&format!("direct_v2/threads/{id}/"), &q).await?;
        v.get("thread").and_then(parse_thread).ok_or_else(|| err("Instagram thread: no thread in the answer"))
    }

    /// Sends `text` to a thread, as a reply to `reply_to` (an item id) when given. Returns the
    /// new item's id.
    pub async fn send_text(&self, thread_id: &str, text: &str, reply_to: Option<&str>) -> R<String> {
        let id = numeric_id(thread_id)?;
        let (endpoint, form) = send_text_form(&self.device, id, text, reply_to, &mutation_token());
        let path = format!("direct_v2/threads/broadcast/{endpoint}/");
        let rb = self.http.post(format!("{}{path}", super::API)).header("X-IG-Nav-Chain", NAV_CHAIN).form(&form);
        let v = self.authed_send(&path, rb).await?;
        v.pointer("/payload/item_id")
            .and_then(id_str)
            .ok_or_else(|| err(format!("Instagram send: no item id in the answer ({})", v.get("action").and_then(|a| a.as_str()).unwrap_or("?"))))
    }

    /// Reacts to an item with `emoji`, or takes the reaction back (`on` false: the API names
    /// the emoji it removes).
    pub async fn react(&self, thread_id: &str, item_id: &str, emoji: &str, on: bool) -> R<()> {
        let tid = numeric_id(thread_id)?;
        let iid = numeric_id(item_id)?;
        let form = reaction_form(&self.device, tid, iid, emoji, on, &mutation_token());
        let path = "direct_v2/threads/broadcast/reaction/";
        let rb = self.http.post(format!("{}{path}", super::API)).header("X-IG-Nav-Chain", NAV_CHAIN).form(&form);
        self.authed_send(path, rb).await.map(|_| ())
    }

    /// Unsends one of the user's items: it goes for everyone.
    pub async fn unsend(&self, thread_id: &str, item_id: &str) -> R<()> {
        let tid = numeric_id(thread_id)?;
        let iid = numeric_id(item_id)?;
        let path = format!("direct_v2/threads/{tid}/items/{iid}/delete/");
        let rb = self.http.post(format!("{}{path}", super::API)).form(&[("signed_body", unsend_body(&self.device))]);
        self.authed_send(&path, rb).await.map(|_| ())
    }

    /// Marks a thread read up to `item_id` (the read receipt the other side sees).
    pub async fn mark_seen(&self, thread_id: &str, item_id: &str) -> R<()> {
        let tid = numeric_id(thread_id)?;
        let iid = numeric_id(item_id)?;
        let token = mutation_token();
        let form = [
            ("thread_id", tid.to_string()),
            ("action", "mark_seen".to_string()),
            ("client_context", token.clone()),
            ("_uuid", self.device.device_id.clone()),
            ("offline_threading_id", token),
        ];
        self.authed_post_form(&format!("direct_v2/threads/{tid}/items/{iid}/seen/"), &form).await.map(|_| ())
    }

    /// The "active now" of these people (their pks), and from then on its changes pushed on the
    /// realtime connection, as the app asks when its inbox opens: answered as
    /// `user_presence: {pk: {is_active, last_activity_at_ms}}`. From aiograpi's
    /// `direct_users_presence` (MIT).
    pub async fn presence(&self, pks: &[String]) -> R<Value> {
        let ids: Vec<u64> = pks.iter().filter_map(|p| p.parse().ok()).collect();
        let form = [
            ("_uuid", self.device.device_id.clone()),
            ("subscriptions_off", "false".to_string()),
            ("request_data", serde_json::to_string(&ids).unwrap_or_else(|_| "[]".into())),
        ];
        self.authed_post_form("direct_v2/fetch_and_subscribe_presence/", &form).await
    }
}

/// The broadcast endpoint and form for a text send. A text holding URLs goes out as a "link"
/// item (`link_text` + `link_urls`), as the app does, so the other side gets the preview.
/// `client_context`, `mutation_token` and `offline_threading_id` are one id: the app matches
/// its optimistic copy of the message to the server's echo by it.
fn send_text_form(device: &Device, thread_id: &str, text: &str, reply_to: Option<&str>, token: &str) -> (&'static str, Vec<(&'static str, String)>) {
    let mut f: Vec<(&'static str, String)> = vec![
        ("action", "send_item".into()),
        ("is_x_transport_forward", "false".into()),
        ("send_silently", "false".into()),
        ("is_shh_mode", "0".into()),
        ("send_attribution", "message_button".into()),
        ("client_context", token.into()),
        ("device_id", device.android_id.clone()),
        ("mutation_token", token.into()),
        ("_uuid", device.device_id.clone()),
        ("btt_dual_send", "false".into()),
        ("nav_chain", NAV_CHAIN.into()),
        ("is_ae_dual_send", "false".into()),
        ("offline_threading_id", token.into()),
        // A bare number in a JSON list: the thread id is past i64, but it is sent as digits.
        ("thread_ids", format!("[{thread_id}]")),
    ];
    let urls = find_urls(text);
    let endpoint = if urls.is_empty() {
        f.push(("text", text.into()));
        "text"
    } else {
        f.push(("link_text", text.into()));
        f.push(("link_urls", Value::from(urls).to_string()));
        "link"
    };
    if let Some(r) = reply_to.filter(|r| !r.is_empty()) {
        // The references also send the replied item's `client_context`; only the id is known
        // here, and the id is what identifies it.
        f.push(("replied_to_action_source", "swipe".into()));
        f.push(("replied_to_item_id", r.into()));
    }
    (endpoint, f)
}

/// The form of a reaction (added or taken back), sent as an item of type "reaction" on the
/// broadcast endpoint like a send. `thread_ids` is a list of strings here, as the references
/// send it (the text send's is bare digits).
fn reaction_form(device: &Device, thread_id: &str, item_id: &str, emoji: &str, on: bool, token: &str) -> Vec<(&'static str, String)> {
    vec![
        ("action", "send_item".into()),
        ("is_x_transport_forward", "false".into()),
        ("send_silently", "false".into()),
        ("is_shh_mode", "0".into()),
        ("send_attribution", "message_reaction".into()),
        ("client_context", token.into()),
        ("device_id", device.android_id.clone()),
        ("mutation_token", token.into()),
        ("_uuid", device.device_id.clone()),
        ("btt_dual_send", "false".into()),
        ("nav_chain", NAV_CHAIN.into()),
        ("is_ae_dual_send", "false".into()),
        ("offline_threading_id", token.into()),
        ("thread_ids", Value::from(vec![thread_id]).to_string()),
        ("item_type", "reaction".into()),
        // "like" for every emoji: the emoji field says which.
        ("reaction_type", "like".into()),
        ("reaction_status", if on { "created" } else { "deleted" }.into()),
        ("node_type", "item".into()),
        ("item_id", item_id.into()),
        ("emoji", emoji_sent(emoji)),
        ("reaction_action_source", "double_tap".into()),
    ]
}

/// The signed body of an unsend: only the device's uuid (the literal "SIGNATURE" stands where
/// old apps put a signature).
fn unsend_body(device: &Device) -> String {
    format!("SIGNATURE.{}", serde_json::json!({ "_uuid": device.device_id }))
}

/// The `http://`/`https://` URLs in a text, each up to the next whitespace.
fn find_urls(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = [rest.find("http://"), rest.find("https://")].into_iter().flatten().min() {
        let tail = &rest[i..];
        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        out.push(tail[..end].to_string());
        rest = &tail[end..];
    }
    out
}

/// A fresh client id for a send, in the range the app draws them from (a 19-digit number
/// starting 68000...).
pub(super) fn mutation_token() -> String {
    const LO: u64 = 6_800_011_111_111_111_111;
    const HI: u64 = 6_800_099_999_999_999_999;
    let mut b = [0u8; 8];
    // On a failed RNG, the clock still makes the id unique enough for one send.
    if getrandom::getrandom(&mut b).is_err() {
        b = (crate::inbox::now_ms() as u64).to_le_bytes();
    }
    (LO + u64::from_le_bytes(b) % (HI - LO + 1)).to_string()
}

/// An id that goes into a URL path or a JSON list: digits only, so it cannot reshape either.
pub(super) fn numeric_id(id: &str) -> R<&str> {
    if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
        Ok(id)
    } else {
        Err(err(format!("Instagram: not a valid id: {id:?}")))
    }
}

/// An id the API gives as a string or a number.
pub(super) fn id_str(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string).or_else(|| v.as_u64().map(|n| n.to_string())).or_else(|| v.as_i64().map(|n| n.to_string())).filter(|s| !s.is_empty())
}

/// A number the API gives as a JSON number or a string of digits (it does both).
fn num(v: Option<&Value>) -> i64 {
    let Some(v) = v else { return 0 };
    v.as_i64()
        .or_else(|| v.as_u64().map(|n| n as i64))
        .or_else(|| v.as_f64().map(|f| f as i64))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
        .unwrap_or(0)
}

/// A microsecond timestamp as milliseconds.
fn us_to_ms(v: Option<&Value>) -> i64 {
    num(v) / 1000
}

fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(|x| x.as_str()).unwrap_or_default().to_string()
}

fn b(v: &Value, key: &str) -> bool {
    v.get(key).and_then(|x| x.as_bool()).unwrap_or(false)
}

pub(super) fn parse_user(v: &Value) -> Option<NUser> {
    let pk = ["pk", "pk_id", "id"].iter().find_map(|k| v.get(*k).and_then(id_str))?;
    let fbid = v.get("interop_messaging_user_fbid").and_then(id_str).filter(|f| f != "0").unwrap_or_default();
    Some(NUser { pk, username: s(v, "username"), full_name: s(v, "full_name"), pic: s(v, "profile_pic_url"), fbid })
}

/// One inbox page (the whole `direct_v2/inbox/` answer). Threads that don't parse are skipped.
pub fn parse_inbox(v: &Value) -> NInbox {
    let inbox = v.get("inbox").unwrap_or(&Value::Null);
    let threads = inbox.get("threads").and_then(|t| t.as_array()).map(|t| t.iter().filter_map(parse_thread).collect()).unwrap_or_default();
    // The cursor stays valid after the last page on some answers; `has_older` says if there is
    // more. An answer without `has_older` is trusted on its cursor.
    let more = inbox.get("has_older").and_then(|h| h.as_bool()).unwrap_or(true);
    let next_cursor = inbox.get("oldest_cursor").and_then(id_str).filter(|_| more);
    let viewer = v.get("viewer").and_then(parse_user);
    NInbox { threads, viewer, next_cursor, seq_id: num(v.get("seq_id")), snapshot_at_ms: num(v.get("snapshot_at_ms")) }
}

/// One thread: the thread object itself, or a `direct_v2/threads/{id}/` answer wrapping it in
/// `thread`. None without a `thread_id`.
pub fn parse_thread(v: &Value) -> Option<NThread> {
    let t = v.get("thread").filter(|t| t.is_object()).unwrap_or(v);
    let thread_id = t.get("thread_id").and_then(id_str)?;
    let users: Vec<NUser> = t.get("users").and_then(|u| u.as_array()).map(|u| u.iter().filter_map(parse_user).collect()).unwrap_or_default();
    let items = t.get("items").and_then(|i| i.as_array()).map(|i| i.iter().filter_map(parse_item).collect()).unwrap_or_default();
    let read_upto = t
        .get("last_seen_at")
        .and_then(|l| l.as_object())
        .map(|m| m.iter().map(|(pk, seen)| (pk.clone(), us_to_ms(seen.get("timestamp")))).collect())
        .unwrap_or_default();
    let oldest_cursor = t.get("oldest_cursor").and_then(id_str);
    // Older answers leave `is_group` out; more than one other participant is a group.
    let is_group = t.get("is_group").and_then(|g| g.as_bool()).unwrap_or(users.len() > 1);
    Some(NThread {
        thread_id,
        thread_v2_id: t.get("thread_v2_id").and_then(id_str).unwrap_or_default(),
        title: s(t, "thread_title"),
        is_group,
        users,
        last_activity_ms: us_to_ms(t.get("last_activity_at")),
        items,
        // Left out: trusted on its cursor, as the inbox's.
        has_older: t.get("has_older").and_then(|h| h.as_bool()).unwrap_or(oldest_cursor.is_some()),
        older_known: t.get("has_older").is_some_and(Value::is_boolean) || oldest_cursor.is_some(),
        oldest_cursor: oldest_cursor.unwrap_or_default(),
        muted: b(t, "muted"),
        pinned: b(t, "is_pin"),
        read_upto,
        marked_unread: b(t, "marked_as_unread"),
    })
}

/// One item. None without an `item_id`.
pub fn parse_item(v: &Value) -> Option<NItem> {
    let item_id = v.get("item_id").and_then(id_str)?;
    let kind = s(v, "item_type");
    let text = match kind.as_str() {
        "text" => v.get("text").and_then(|t| t.as_str()).map(str::to_string),
        "link" => v.pointer("/link/text").or_else(|| v.get("text")).and_then(|t| t.as_str()).map(str::to_string),
        _ => None,
    };
    Some(NItem {
        item_id,
        user_id: v.get("user_id").and_then(id_str).unwrap_or_default(),
        ts_ms: us_to_ms(v.get("timestamp")),
        kind,
        text,
        reply_to: v.pointer("/replied_to_message/item_id").and_then(id_str),
        reactions: parse_reactions(v.get("reactions").unwrap_or(&Value::Null)),
        raw: v.clone(),
    })
}

/// Instagram keeps reaction emojis without the variation selector (U+FE0F): "❤️" sent comes
/// back "❤", and a reaction is taken back only under the form Instagram kept.
fn emoji_sent(emoji: &str) -> String {
    emoji.replace('\u{FE0F}', "")
}

/// A kept emoji as it is shown: a lone symbol that reads as text without the selector (the
/// heart, ☺, ✌…) gets it back, so the app's emoji and Instagram's are the same reaction here.
pub(super) fn emoji_shown(emoji: &str) -> String {
    let mut c = emoji.chars();
    match (c.next(), c.next()) {
        (Some(ch), None) if (ch as u32) < 0x1F000 => format!("{ch}\u{FE0F}"),
        _ => emoji.to_string(),
    }
}

/// An item's `reactions`: `emojis` (any emoji) and `likes` (the old double-tap heart), one per
/// person; someone in both keeps their emoji, the newer kind.
fn parse_reactions(r: &Value) -> Vec<NReaction> {
    let list = |k: &str| r.get(k).and_then(|l| l.as_array()).cloned().unwrap_or_default();
    let mut out: Vec<NReaction> = Vec::new();
    let mut put = |x: &Value, emoji: Option<&str>| {
        let (Some(sender), Some(emoji)) = (x.get("sender_id").and_then(id_str), emoji.filter(|e| !e.is_empty())) else { return };
        out.retain(|o| o.sender != sender);
        out.push(NReaction { sender, emoji: emoji_shown(emoji), ts_ms: us_to_ms(x.get("timestamp")) });
    };
    for l in list("likes") {
        put(&l, Some("❤️"));
    }
    for e in list("emojis") {
        put(&e, e.get("emoji").and_then(|x| x.as_str()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live check of the account's own "active now" as Instagram gives it (reads only):
    /// every 20 s for `IG_LIVE_WATCH_S` seconds (default 300), whether it is active and how
    /// long since its last activity. Run with:
    ///   IG_LIVE_DIR=... cargo test --lib ig::native::direct::tests::live_own_presence -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "hits the live Instagram servers"]
    async fn live_own_presence() {
        let Some(n) = super::super::threads::tests::live_native() else { return };
        let me = n.saved_session().map(|s| s.user_id).unwrap_or_default();
        let secs: u64 = std::env::var("IG_LIVE_WATCH_S").ok().and_then(|s| s.parse().ok()).unwrap_or(300);
        let t0 = std::time::Instant::now();
        while t0.elapsed().as_secs() <= secs {
            match n.presence(std::slice::from_ref(&me)).await {
                Ok(v) => {
                    let p = v.pointer(&format!("/user_presence/{me}"));
                    let active = p.and_then(|p| p.get("is_active")).and_then(serde_json::Value::as_bool);
                    let last = p.and_then(|p| p.get("last_activity_at_ms")).and_then(|x| x.as_i64().or_else(|| x.as_str().and_then(|s| s.parse().ok())));
                    let ago = last.map(|l| (crate::inbox::now_ms() - l) / 1000);
                    println!("{:>4} s: own presence given {}, active {active:?}, last activity {ago:?} s ago", t0.elapsed().as_secs(), p.is_some());
                }
                Err(e) => println!("{:>4} s: PRESENCE error: {e}", t0.elapsed().as_secs()),
            }
            tokio::time::sleep(std::time::Duration::from_secs(20)).await;
        }
    }

    #[test]
    fn a_user_carries_its_facebook_id() {
        let u = parse_user(&serde_json::json!({ "pk": "11", "username": "a", "interop_messaging_user_fbid": 1784000000001i64 })).unwrap();
        assert_eq!(u.fbid, "1784000000001");
        assert_eq!(parse_user(&serde_json::json!({ "pk": "11", "interop_messaging_user_fbid": 0 })).unwrap().fbid, "");
    }
    use serde_json::json;

    fn text_item() -> Value {
        json!({
            "item_id": "31958491200000000000000000000000001",
            "user_id": 1111,
            "timestamp": "1765600000123456",
            "item_type": "text",
            "text": "hello",
            "client_context": "6800012345678901234",
            "replied_to_message": {"item_id": "31958491200000000000000000000000000", "user_id": 2222, "timestamp": 1765599990000000_i64, "item_type": "text", "text": "hi"}
        })
    }

    fn media_item() -> Value {
        json!({
            "item_id": "31958491200000000000000000000000002",
            "user_id": "2222",
            "timestamp": 1765600001000000_i64,
            "item_type": "media",
            "media": {"media_type": 1, "image_versions2": {"candidates": [{"url": "https://example.invalid/a.jpg", "width": 1080, "height": 1080}]}}
        })
    }

    fn link_item() -> Value {
        json!({
            "item_id": "31958491200000000000000000000000003",
            "user_id": "1111",
            "timestamp": 1765600002000000_i64,
            "item_type": "link",
            "link": {"text": "see https://example.invalid/x", "link_context": {"link_url": "https://example.invalid/x", "link_title": "X"}}
        })
    }

    fn thread() -> Value {
        json!({
            "thread_id": "340282366841710300949128100000000001",
            "thread_v2_id": "17890000000000001",
            "thread_title": "Group",
            "is_group": true,
            "users": [
                {"pk": 2222, "username": "alice", "full_name": "Alice", "profile_pic_url": "https://example.invalid/a.jpg"},
                {"pk_id": "3333", "username": "bob", "full_name": "Bob"}
            ],
            "last_activity_at": 1765600002000000_i64,
            "items": [link_item(), media_item(), text_item()],
            "has_older": true,
            "oldest_cursor": "31958491200000000000000000000000001",
            "muted": false,
            "is_pin": true,
            "last_seen_at": {
                "2222": {"item_id": "31958491200000000000000000000000002", "timestamp": "1765600001500000", "created_at": "1765600001000000"},
                "3333": {"item_id": "31958491200000000000000000000000001", "timestamp": 1765600000200000_i64}
            }
        })
    }

    #[test]
    fn text_item_parses_with_reply_and_ms() {
        let it = parse_item(&text_item()).unwrap();
        assert_eq!(it.item_id, "31958491200000000000000000000000001");
        assert_eq!(it.user_id, "1111");
        assert_eq!(it.ts_ms, 1_765_600_000_123);
        assert_eq!(it.kind, "text");
        assert_eq!(it.text.as_deref(), Some("hello"));
        assert_eq!(it.reply_to.as_deref(), Some("31958491200000000000000000000000000"));
        assert_eq!(it.raw["client_context"], "6800012345678901234");
    }

    #[test]
    fn media_item_has_no_text() {
        let it = parse_item(&media_item()).unwrap();
        assert_eq!(it.kind, "media");
        assert_eq!(it.text, None);
        assert_eq!(it.reply_to, None);
        assert_eq!(it.ts_ms, 1_765_600_001_000);
        assert!(it.raw.pointer("/media/image_versions2").is_some());
    }

    #[test]
    fn link_item_takes_link_text() {
        let it = parse_item(&link_item()).unwrap();
        assert_eq!(it.kind, "link");
        assert_eq!(it.text.as_deref(), Some("see https://example.invalid/x"));
    }

    #[test]
    fn item_without_id_is_skipped() {
        assert!(parse_item(&json!({"item_type": "text", "text": "x"})).is_none());
        let bare = parse_item(&json!({"item_id": 5})).unwrap();
        assert_eq!((bare.item_id.as_str(), bare.user_id.as_str(), bare.ts_ms, bare.kind.as_str()), ("5", "", 0, ""));
    }

    #[test]
    fn thread_parses() {
        let t = parse_thread(&thread()).unwrap();
        assert_eq!(t.thread_id, "340282366841710300949128100000000001");
        assert_eq!(t.thread_v2_id, "17890000000000001");
        assert_eq!(t.title, "Group");
        assert!(t.is_group && t.pinned && t.has_older && !t.muted && !t.marked_unread);
        assert_eq!(t.users.len(), 2);
        assert_eq!((t.users[0].pk.as_str(), t.users[0].username.as_str(), t.users[0].pic.as_str()), ("2222", "alice", "https://example.invalid/a.jpg"));
        assert_eq!((t.users[1].pk.as_str(), t.users[1].full_name.as_str(), t.users[1].pic.as_str()), ("3333", "Bob", ""));
        assert_eq!(t.last_activity_ms, 1_765_600_002_000);
        assert_eq!(t.items.iter().map(|i| i.kind.as_str()).collect::<Vec<_>>(), ["link", "media", "text"]);
        assert_eq!(t.oldest_cursor, "31958491200000000000000000000000001");
        // `has_older` left out: the cursor says it; neither: not known (a preview).
        let cut = parse_thread(&json!({ "thread_id": "1", "oldest_cursor": "9" })).unwrap();
        assert!(cut.has_older && cut.older_known);
        assert!(!parse_thread(&json!({ "thread_id": "1" })).unwrap().older_known);
        let mut seen = t.read_upto.clone();
        seen.sort();
        assert_eq!(seen, vec![("2222".to_string(), 1_765_600_001_500), ("3333".to_string(), 1_765_600_000_200)]);
    }

    #[test]
    fn thread_answer_wrapper_and_missing_fields() {
        let t = parse_thread(&json!({"thread": {"thread_id": "1", "users": [{"pk": "9"}], "marked_as_unread": true}, "status": "ok"})).unwrap();
        assert_eq!(t.thread_id, "1");
        assert!(!t.is_group && !t.pinned && !t.has_older && t.marked_unread);
        assert_eq!((t.thread_v2_id.as_str(), t.title.as_str(), t.oldest_cursor.as_str(), t.last_activity_ms), ("", "", "", 0));
        assert!(t.items.is_empty() && t.read_upto.is_empty());
        assert!(parse_thread(&json!({"users": []})).is_none());
    }

    #[test]
    fn inbox_parses_with_cursor() {
        let v = json!({
            "inbox": {"threads": [thread(), {"no_thread_id": true}], "has_older": true, "oldest_cursor": "340282366841710300949128100000000001", "unseen_count": 1},
            "seq_id": 41234,
            "snapshot_at_ms": 1765600003000_i64,
            "viewer": {"pk": 1111, "username": "me_here", "full_name": "Me"},
            "status": "ok"
        });
        let i = parse_inbox(&v);
        assert_eq!(i.threads.len(), 1);
        assert_eq!(i.viewer.as_ref().map(|u| (u.pk.as_str(), u.username.as_str())), Some(("1111", "me_here")));
        assert_eq!(i.next_cursor.as_deref(), Some("340282366841710300949128100000000001"));
        assert_eq!((i.seq_id, i.snapshot_at_ms), (41234, 1_765_600_003_000));
    }

    #[test]
    fn inbox_last_page_has_no_cursor() {
        let v = json!({"inbox": {"threads": [], "has_older": false, "oldest_cursor": "1"}, "seq_id": "7"});
        let i = parse_inbox(&v);
        assert!(i.threads.is_empty());
        assert_eq!(i.next_cursor, None);
        assert_eq!((i.seq_id, i.snapshot_at_ms), (7, 0));
        assert!(i.viewer.is_none());
        assert_eq!(parse_inbox(&json!({})).next_cursor, None);
    }

    fn form_get<'a>(f: &'a [(&'static str, String)], k: &str) -> Option<&'a str> {
        f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str())
    }

    #[test]
    fn send_form_text_and_reply() {
        let d = Device::generate();
        let (ep, f) = send_text_form(&d, "340282366841710300949128100000000001", "hello", Some("319"), "6800012345678901234");
        assert_eq!(ep, "text");
        assert_eq!(form_get(&f, "text"), Some("hello"));
        assert_eq!(form_get(&f, "thread_ids"), Some("[340282366841710300949128100000000001]"));
        for k in ["client_context", "mutation_token", "offline_threading_id"] {
            assert_eq!(form_get(&f, k), Some("6800012345678901234"));
        }
        assert_eq!(form_get(&f, "_uuid"), Some(d.device_id.as_str()));
        assert_eq!(form_get(&f, "device_id"), Some(d.android_id.as_str()));
        assert_eq!(form_get(&f, "action"), Some("send_item"));
        assert_eq!(form_get(&f, "replied_to_item_id"), Some("319"));
        assert_eq!(form_get(&f, "link_text"), None);
    }

    #[test]
    fn send_form_link() {
        let d = Device::generate();
        let (ep, f) = send_text_form(&d, "1", "look https://example.invalid/a and http://x.invalid", None, "6800012345678901234");
        assert_eq!(ep, "link");
        assert_eq!(form_get(&f, "text"), None);
        assert_eq!(form_get(&f, "link_text"), Some("look https://example.invalid/a and http://x.invalid"));
        assert_eq!(form_get(&f, "link_urls"), Some(r#"["https://example.invalid/a","http://x.invalid"]"#));
        assert_eq!(form_get(&f, "replied_to_item_id"), None);
        assert!(find_urls("http is fine").is_empty());
    }

    #[test]
    fn mutation_token_in_range() {
        for _ in 0..50 {
            let t: u64 = mutation_token().parse().unwrap();
            assert!((6_800_011_111_111_111_111..=6_800_099_999_999_999_999).contains(&t));
        }
    }

    #[test]
    fn reactions_parse_one_per_person() {
        let mut v = text_item();
        v["reactions"] = json!({
            "likes": [{"sender_id": 2222, "timestamp": 1765600005000000_i64}, {"sender_id": "3333", "timestamp": 1765600006000000_i64}],
            "likes_count": 2,
            "emojis": [
                {"sender_id": 3333, "emoji": "😂", "timestamp": "1765600007000000", "super_react_type": "none"},
                {"sender_id": 1111, "emoji": "👍", "timestamp": 1765600008000000_i64},
                {"sender_id": 4444, "emoji": ""}
            ]
        });
        let r = parse_item(&v).unwrap().reactions;
        let got: Vec<(&str, &str, i64)> = r.iter().map(|x| (x.sender.as_str(), x.emoji.as_str(), x.ts_ms)).collect();
        assert_eq!(got, [("2222", "❤️", 1_765_600_005_000), ("3333", "😂", 1_765_600_007_000), ("1111", "👍", 1_765_600_008_000)]);
        assert!(parse_item(&text_item()).unwrap().reactions.is_empty());
        assert!(parse_item(&json!({"item_id": "1", "reactions": {"likes_count": 0}})).unwrap().reactions.is_empty());
    }

    #[test]
    fn reaction_form_added_and_taken_back() {
        let d = Device::generate();
        let f = reaction_form(&d, "340282366841710300949128100000000001", "31958491200000000000000000000000001", "😂", true, "6800012345678901234");
        assert_eq!(form_get(&f, "thread_ids"), Some(r#"["340282366841710300949128100000000001"]"#));
        assert_eq!(form_get(&f, "item_id"), Some("31958491200000000000000000000000001"));
        assert_eq!(form_get(&f, "emoji"), Some("😂"));
        assert_eq!(form_get(&f, "item_type"), Some("reaction"));
        assert_eq!(form_get(&f, "reaction_type"), Some("like"));
        assert_eq!(form_get(&f, "reaction_status"), Some("created"));
        assert_eq!(form_get(&f, "node_type"), Some("item"));
        assert_eq!(form_get(&f, "action"), Some("send_item"));
        assert_eq!(form_get(&f, "send_attribution"), Some("message_reaction"));
        assert_eq!(form_get(&f, "reaction_action_source"), Some("double_tap"));
        for k in ["client_context", "mutation_token", "offline_threading_id"] {
            assert_eq!(form_get(&f, k), Some("6800012345678901234"));
        }
        assert_eq!(form_get(&f, "_uuid"), Some(d.device_id.as_str()));
        assert_eq!(form_get(&f, "device_id"), Some(d.android_id.as_str()));
        let off = reaction_form(&d, "1", "2", "❤️", false, "6800012345678901234");
        // Sent as Instagram keeps it (no U+FE0F), else the removal matches nothing (seen live).
        assert_eq!((form_get(&off, "reaction_status"), form_get(&off, "emoji")), (Some("deleted"), Some("\u{2764}")));
        assert_eq!(emoji_shown("\u{2764}"), "❤️");
        assert_eq!(emoji_shown("😂"), "😂");
        assert_eq!(emoji_shown("👍🏽"), "👍🏽");
    }

    #[test]
    fn unsend_body_is_signed_uuid() {
        let d = Device::generate();
        let b = unsend_body(&d);
        let json = b.strip_prefix("SIGNATURE.").unwrap();
        assert_eq!(serde_json::from_str::<Value>(json).unwrap(), json!({"_uuid": d.device_id}));
    }

    #[test]
    fn ids_must_be_digits() {
        assert!(numeric_id("340282366841710300949128100000000001").is_ok());
        assert!(numeric_id("").is_err());
        assert!(numeric_id("1/../x").is_err());
        assert!(numeric_id("1]").is_err());
    }
}
