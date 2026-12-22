//! Managing chats over the app's private API (`direct_v2/threads/{thread_id}/…`): message
//! requests (read, accepted, declined), a chat's sound, pin and "unread" mark, pinned
//! messages, and groups (created, renamed, people in and out, left), and a chat deleted. The
//! web client does these with instagram.com's GraphQL, which an account logged in as the app
//! cannot use.
//!
//! Every call takes the thread's long id (`thread_id`, the part of a chat's portal after `|`)
//! and people's pks. Sources, with each call's confidence:
//! - APK 458.0.0.58.163 (lab/ig-apk), its dex strings and the request builders around them:
//!   the paths and form fields of `approve/` (`folder`), `mute/`/`unmute/` (`mute_seconds`),
//!   `mark_unread/` (`marked`), `pin_message/`/`unpin_message/` (`pin_message_item_id`,
//!   `unpin_message_item_id`, `client_context`), `leave/`, `remove_users/` (`user_ids`), the
//!   thread's `pinned_messages_metadata` (`item_id`, `pinned_timestamp_ms`), and the client
//!   doc id of `IGPinThreadMutation` (assets/ig4a-instagram-schema_client_persist_ids.json).
//! - aiograpi (MIT): `direct_pending_chunk`, `direct_spam_chunk`, `direct_pending_approve`,
//!   `direct_thread_hide`, `direct_thread_update_title`, `direct_thread_add_users`,
//!   `direct_thread_create`, `direct_thread_mute`, `direct_thread_mark_unread`.
//! - seen in mautrix-meta (AGPL, facts only): the pending inbox's query, the forms of
//!   `approve/`, `hide/`, `leave/`, `update_title/`, `add_user/`, `remove_users/` and
//!   `create_group_thread/` (plain forms with `_uuid`, the last one signed), and the thread
//!   pin as the app's GraphQL mutation `IGPinThreadMutation` (`{thread_id, pin}`, answered as
//!   `xdt_pin_thread`); GraphQL error 1675004 is Instagram's rate limit.

use serde_json::{Value, json};

use super::direct::{NThread, id_str, mutation_token, numeric_id, parse_thread};
use super::{Native, R, err};

/// The app's GraphQL endpoint (Pando), on the API's host.
const GRAPHQL: &str = "https://i.instagram.com/graphql_www";

/// The app's thread pin: (friendly name, root field, client doc id of APK 458).
const PIN_THREAD: (&str, &str, &str) = ("IGPinThreadMutation", "xdt_pin_thread", "145368383111570453979600531829");

/// The app's message edit: (friendly name, root field, client doc id of APK 458). Its
/// variables, `offline_threading_id` (the item's `client_context`), `ig_thread_igid`,
/// `target_item_id` and `body: {sensitive_string_value}`, as mautrix-meta names them (AGPL,
/// facts only); the answer's `direct_edit_message` is true once edited.
const EDIT_MESSAGE: (&str, &str, &str) = ("IGDirectEditMessageMutation", "direct_edit_message", "230942130613574727333027324333");

/// Instagram's GraphQL error code for "too many requests" (seen in mautrix-meta).
const RATE_LIMITED: i64 = 1675004;

/// A folder of message requests.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Requests {
    /// The requests the app shows (`direct_v2/pending_inbox/`).
    Pending,
    /// The hidden ones (`direct_v2/spam_inbox/`).
    Hidden,
}

impl Requests {
    fn path(self) -> &'static str {
        match self {
            Requests::Pending => "direct_v2/pending_inbox/",
            Requests::Hidden => "direct_v2/spam_inbox/",
        }
    }
}

/// The query of a requests page, as the app's inbox reads (aiograpi's `direct_pending_chunk`,
/// MIT, with the inbox's own fields: `thread_message_limit`, `limit`, `fetch_reason`).
fn requests_query(cursor: Option<&str>) -> Vec<(&'static str, String)> {
    let mut q: Vec<(&'static str, String)> = vec![
        ("visual_message_return_type", "unseen".into()),
        ("persistentBadging", "true".into()),
        ("is_prefetching", "false".into()),
        ("include_old_mrs", "false".into()),
        ("igd_request_log_tracking_id", super::new_uuid()),
        ("thread_message_limit", "5".into()),
        ("limit", "20".into()),
    ];
    match cursor.filter(|c| !c.is_empty()) {
        Some(c) => {
            q.push(("cursor", c.to_string()));
            q.push(("direction", "older".into()));
        }
        None => q.push(("fetch_reason", "secondary_snapshot".into())),
    }
    q
}

/// The requests of a `pending_inbox`/`spam_inbox` answer, in the shape the app shows them
/// (the website's: `thread_id`, `title`, `group`, `hidden`, `users`, `preview`, `ts`,
/// `unread`). `thread_id` is the long id here: accepting and declining take it.
pub fn requests_out(v: &Value, hidden: bool) -> Vec<Value> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let b = |v: &Value, k: &str| v.get(k).and_then(Value::as_bool).unwrap_or(false);
    v.pointer("/inbox/threads")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let thread_id = t.get("thread_id").and_then(id_str)?;
            // The thread's `users` are the other people (the viewer is apart, in `viewer`).
            let users: Vec<Value> = t
                .get("users")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|u| {
                    json!({
                        "id": u.get("pk").or_else(|| u.get("pk_id")).and_then(id_str).unwrap_or_default(),
                        "username": s(u, "username"), "full_name": s(u, "full_name"), "pic": s(u, "profile_pic_url"),
                        "verified": b(u, "is_verified"), "private": b(u, "is_private"),
                    })
                })
                .collect();
            let mut title = s(t, "thread_title");
            if title.is_empty()
                && let Some(u) = users.first()
            {
                title = if s(u, "full_name").is_empty() { s(u, "username") } else { s(u, "full_name") };
            }
            let last = t.pointer("/items/0").or_else(|| t.get("last_permanent_item")).unwrap_or(&Value::Null);
            let preview = super::direct::parse_item(last).and_then(|i| i.text).unwrap_or_default();
            let ts = t.get("last_activity_at").map(|x| x.as_i64().or_else(|| x.as_str().and_then(|s| s.parse().ok())).unwrap_or(0) / 1000).unwrap_or(0);
            let unread = b(t, "marked_as_unread") || t.get("read_state").and_then(Value::as_i64) == Some(1);
            Some(json!({
                "thread_id": thread_id, "title": title, "group": t.get("is_group").and_then(Value::as_bool).unwrap_or(users.len() > 1),
                "hidden": hidden, "users": users, "preview": preview, "ts": ts, "unread": unread,
            }))
        })
        .collect()
}

/// A thread action's path and plain form, `_uuid` last (as the app's request builder adds it).
fn action(thread_id: &str, what: &str, uuid: &str, mut form: Vec<(&'static str, String)>) -> R<(String, Vec<(&'static str, String)>)> {
    let tid = numeric_id(thread_id)?;
    form.push(("_uuid", uuid.to_string()));
    Ok((format!("direct_v2/threads/{tid}/{what}/"), form))
}

/// A request accepted: `folder` 0 is the main inbox (APK 458's `approve` builder; seen in
/// mautrix-meta). High confidence.
fn approve_form(thread_id: &str, uuid: &str) -> R<(String, Vec<(&'static str, String)>)> {
    action(thread_id, "approve", uuid, vec![("folder", "0".into())])
}

/// A chat deleted from the account (hidden until a new message comes), or a request declined,
/// as the website's "Delete" does both. aiograpi's `direct_thread_hide` (MIT). High confidence.
fn hide_form(thread_id: &str, uuid: &str) -> R<(String, Vec<(&'static str, String)>)> {
    action(thread_id, "hide", uuid, vec![("should_move_future_requests_to_spam", "false".into())])
}

/// A mute (`mute_seconds`: a length, -1 for good, 0 to unmute) as the app's REST mute sends
/// it: `mute/` with `mute_seconds` for a length, without for good; `unmute/` to end it (APK
/// 458's mute builder, aiograpi's `direct_thread_mute`, MIT). Medium-high confidence.
fn mute_form(thread_id: &str, mute_seconds: i64, uuid: &str) -> R<(String, Vec<(&'static str, String)>)> {
    match mute_seconds {
        0 => action(thread_id, "unmute", uuid, vec![]),
        s if s < 0 => action(thread_id, "mute", uuid, vec![]),
        s => action(thread_id, "mute", uuid, vec![("mute_seconds", s.to_string())]),
    }
}

/// "Mark as unread", or its end (`marked`, APK 458's builder; aiograpi only marks).
/// Medium-high confidence.
fn unread_form(thread_id: &str, on: bool, uuid: &str) -> R<(String, Vec<(&'static str, String)>)> {
    action(thread_id, "mark_unread", uuid, vec![("marked", on.to_string())])
}

/// A message pinned or unpinned for everyone (APK 458's builders). Medium confidence: no
/// reference client sends it.
fn pin_item_form(thread_id: &str, item_id: &str, on: bool, uuid: &str) -> R<(String, Vec<(&'static str, String)>)> {
    let iid = numeric_id(item_id)?.to_string();
    let (what, key) = if on { ("pin_message", "pin_message_item_id") } else { ("unpin_message", "unpin_message_item_id") };
    action(thread_id, what, uuid, vec![(key, iid), ("client_context", mutation_token())])
}

/// A group renamed (aiograpi's `direct_thread_update_title`, MIT). High confidence.
fn title_form(thread_id: &str, title: &str, uuid: &str) -> R<(String, Vec<(&'static str, String)>)> {
    action(thread_id, "update_title", uuid, vec![("title", title.trim().to_string())])
}

/// People (pks) as `user_ids`: a JSON list of strings.
fn user_ids(pks: &[String]) -> R<String> {
    let ids = pks.iter().map(|p| numeric_id(p).map(str::to_string)).collect::<R<Vec<String>>>()?;
    if ids.is_empty() {
        return Err(err("Instagram: nobody to add or remove"));
    }
    Ok(Value::from(ids).to_string())
}

/// People added to a group (aiograpi's `direct_thread_add_users`, MIT). High confidence.
fn add_form(thread_id: &str, pks: &[String], uuid: &str) -> R<(String, Vec<(&'static str, String)>)> {
    action(thread_id, "add_user", uuid, vec![("user_ids", user_ids(pks)?)])
}

/// Someone removed from a group (APK 458's `remove_users/`; seen in mautrix-meta). Medium-high
/// confidence.
fn remove_form(thread_id: &str, pk: &str, uuid: &str) -> R<(String, Vec<(&'static str, String)>)> {
    action(thread_id, "remove_users", uuid, vec![("user_ids", user_ids(&[pk.to_string()])?)])
}

/// The user leaving a group (APK 458's `leave/` builder; seen in mautrix-meta). Medium-high
/// confidence.
fn leave_form(thread_id: &str, uuid: &str) -> R<(String, Vec<(&'static str, String)>)> {
    action(
        thread_id,
        "leave",
        uuid,
        vec![("client_context", mutation_token()), ("send_next_group_add_to_spam_opt_in_status", "did_not_get_choice".into())],
    )
}

/// The signed body of a group's creation (aiograpi's `direct_thread_create`, MIT; the
/// `creation_method`/`entry_point` seen in mautrix-meta). Medium-high confidence.
fn create_group_body(pks: &[String], title: &str, uid: &str, uuid: &str) -> R<Value> {
    let mut body = json!({
        "_uid": uid,
        "_uuid": uuid,
        "client_context": mutation_token(),
        "creation_method": "unknown",
        "entry_point": "unknown",
        "is_partnership_folder": "false",
        "recipient_users": user_ids(pks)?,
    });
    if !title.trim().is_empty() {
        body["thread_title"] = json!(title.trim());
    }
    Ok(body)
}

/// The form of an app GraphQL (Pando) call.
fn graphql_form(name: &str, doc_id: &str, variables: &Value) -> Vec<(&'static str, String)> {
    vec![
        ("method", "post".into()),
        ("format", "json".into()),
        ("server_timestamps", "true".into()),
        ("locale", "user".into()),
        ("fb_api_req_friendly_name", name.to_string()),
        ("client_doc_id", doc_id.to_string()),
        ("variables", variables.to_string()),
    ]
}

/// The data of a GraphQL answer, or its error (Instagram's rate limit told apart).
/// The message edit's variables.
fn edit_variables(thread_id: &str, item_id: &str, client_context: &str, text: &str) -> Value {
    json!({
        "offline_threading_id": client_context,
        "ig_thread_igid": thread_id,
        "target_item_id": item_id,
        "body": { "sensitive_string_value": text },
    })
}

fn graphql_data(v: &Value) -> R<&Value> {
    if let Some(e) = v.get("errors").and_then(Value::as_array).and_then(|e| e.first()) {
        if e.get("code").and_then(Value::as_i64) == Some(RATE_LIMITED) || v.get("error").and_then(Value::as_i64) == Some(RATE_LIMITED) {
            return Err(err("Instagram: too many requests, try again later"));
        }
        let msg = e.get("message").and_then(Value::as_str).or_else(|| e.get("summary").and_then(Value::as_str)).unwrap_or("the request failed");
        return Err(err(format!("Instagram: {msg}")));
    }
    v.get("data").filter(|d| d.is_object()).ok_or_else(|| err("Instagram: no data in the answer"))
}

/// The ids of a thread's pinned messages (`pinned_messages_metadata: [{item_id,
/// pinned_timestamp_ms}]`, APK 458's thread model), newest pin first. Medium confidence.
pub fn pinned_of(thread: &Value) -> Vec<String> {
    let t = thread.get("thread").filter(|t| t.is_object()).unwrap_or(thread);
    let mut pins: Vec<(i64, String)> = t
        .get("pinned_messages_metadata")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|p| !p.get("is_deleted_for_self").and_then(Value::as_bool).unwrap_or(false))
        .filter_map(|p| {
            let id = p.get("item_id").and_then(id_str)?;
            let at = p.get("pinned_timestamp_ms").map(|x| x.as_i64().or_else(|| x.as_str().and_then(|s| s.parse().ok())).unwrap_or(0)).unwrap_or(0);
            Some((at, id))
        })
        .collect();
    pins.sort_by(|a, b| b.0.cmp(&a.0));
    pins.into_iter().map(|(_, id)| id).collect()
}

/// Pages of requests read at most in one folder (20 a page).
const REQUEST_PAGES: usize = 10;

/// A folder's requests, page after page (`fetch`: one page, from its cursor). A later page
/// that fails leaves the ones already read.
async fn all_requests<F, Fut>(hidden: bool, fetch: F) -> R<Vec<Value>>
where
    F: Fn(Option<String>) -> Fut,
    Fut: std::future::Future<Output = R<Value>>,
{
    let mut out: Vec<Value> = Vec::new();
    let mut cursor: Option<String> = None;
    for i in 0..REQUEST_PAGES {
        if i > 0 {
            tokio::time::sleep(crate::client_id::jitter(std::time::Duration::from_millis(500), 0.3)).await;
        }
        let v = match fetch(cursor.clone()).await {
            Ok(v) => v,
            Err(e) if i > 0 => {
                log::warn!("instagram (app) requests, page {}: {e}", i + 1);
                break;
            }
            Err(e) => return Err(e),
        };
        for r in requests_out(&v, hidden) {
            if !out.iter().any(|o| o["thread_id"] == r["thread_id"]) {
                out.push(r);
            }
        }
        let next = super::direct::parse_inbox(&v).next_cursor;
        if next.is_none() || next == cursor {
            break;
        }
        cursor = next;
    }
    Ok(out)
}

/// A thread action's answer: done only when Instagram says so (`status: "ok"`).
fn done(v: &Value) -> R<()> {
    if v.get("status").and_then(Value::as_str) == Some("ok") { Ok(()) } else { Err(err("Instagram did not confirm the change")) }
}

impl Native {
    async fn thread_action(&self, (path, form): (String, Vec<(&'static str, String)>)) -> R<()> {
        done(&self.authed_post_form(&path, &form).await?)
    }

    /// One page of message requests, raw (`inbox: {threads, oldest_cursor, has_older}`).
    pub async fn requests_page(&self, folder: Requests, cursor: Option<&str>) -> R<Value> {
        self.authed_get(folder.path(), &requests_query(cursor)).await
    }

    /// The message requests, then the hidden ones, as the app shows them. Reading them does not
    /// tell the senders. The hidden ones are left out when Instagram doesn't give them.
    pub async fn message_requests(&self) -> R<Vec<Value>> {
        let mut out = all_requests(false, |c| async move { self.requests_page(Requests::Pending, c.as_deref()).await }).await?;
        match all_requests(true, |c| async move { self.requests_page(Requests::Hidden, c.as_deref()).await }).await {
            Ok(more) => out.extend(more),
            Err(e) => log::info!("instagram (app) hidden requests: {e}"),
        }
        Ok(out)
    }

    /// Accepts a message request: the chat joins the inbox.
    pub async fn approve_thread(&self, thread_id: &str) -> R<()> {
        self.thread_action(approve_form(thread_id, &self.device.device_id)?).await
    }

    /// Deletes a chat from the account, or declines a request.
    pub async fn hide_thread(&self, thread_id: &str) -> R<()> {
        self.thread_action(hide_form(thread_id, &self.device.device_id)?).await
    }

    /// Mutes a chat (`mute_seconds`: a length, -1 for good, 0 to unmute).
    pub async fn mute_thread(&self, thread_id: &str, mute_seconds: i64) -> R<()> {
        self.thread_action(mute_form(thread_id, mute_seconds, &self.device.device_id)?).await
    }

    /// "Mark as unread", or its end.
    pub async fn mark_thread_unread(&self, thread_id: &str, on: bool) -> R<()> {
        self.thread_action(unread_form(thread_id, on, &self.device.device_id)?).await
    }

    /// Pins or unpins a message for everyone in the chat.
    pub async fn pin_item(&self, thread_id: &str, item_id: &str, on: bool) -> R<()> {
        self.thread_action(pin_item_form(thread_id, item_id, on, &self.device.device_id)?).await
    }

    /// The ids of a chat's pinned messages, newest pin first.
    pub async fn pinned_items(&self, thread_id: &str) -> R<Vec<String>> {
        let tid = numeric_id(thread_id)?;
        let v = self.authed_get(&format!("direct_v2/threads/{tid}/"), &[("visual_message_return_type", "unseen".into()), ("limit", "1".into())]).await?;
        Ok(pinned_of(&v))
    }

    /// Renames a group.
    pub async fn update_title(&self, thread_id: &str, title: &str) -> R<()> {
        self.thread_action(title_form(thread_id, title, &self.device.device_id)?).await
    }

    /// Adds people (pks) to a group.
    pub async fn add_users(&self, thread_id: &str, pks: &[String]) -> R<()> {
        self.thread_action(add_form(thread_id, pks, &self.device.device_id)?).await
    }

    /// Removes someone (a pk) from a group.
    pub async fn remove_user(&self, thread_id: &str, pk: &str) -> R<()> {
        self.thread_action(remove_form(thread_id, pk, &self.device.device_id)?).await
    }

    /// Leaves a group.
    pub async fn leave_thread(&self, thread_id: &str) -> R<()> {
        self.thread_action(leave_form(thread_id, &self.device.device_id)?).await
    }

    /// Creates a group with people (pks), named [title] when there is one. Returns the new
    /// thread, with its ids and people.
    pub async fn create_group(&self, pks: &[String], title: &str) -> R<NThread> {
        let uid = self.saved_session().map(|s| s.user_id).ok_or_else(|| err("Instagram: no native session, log in again"))?;
        let body = create_group_body(pks, title, &uid, &self.device.device_id)?;
        let v = self.authed_post_signed("direct_v2/create_group_thread/", &body).await?;
        let mut t = parse_thread(&v).ok_or_else(|| err("Instagram did not create the group"))?;
        // A title the creation didn't take is set after it, as the website does.
        if !title.trim().is_empty() && t.title.is_empty() {
            match self.update_title(&t.thread_id, title).await {
                Ok(()) => t.title = title.trim().to_string(),
                Err(e) => log::warn!("instagram (app) new group: not renamed: {e}"),
            }
        }
        Ok(t)
    }

    /// Pins or unpins a chat, with the app's GraphQL mutation (no REST call of the app's does
    /// it).
    pub async fn pin_thread(&self, thread_id: &str, on: bool) -> R<()> {
        let tid = numeric_id(thread_id)?;
        let (name, root, doc) = PIN_THREAD;
        let v = self.pando_graphql(name, root, doc, &json!({ "thread_id": tid, "pin": on })).await?;
        if graphql_data(&v)?.get(root).is_none_or(Value::is_null) {
            return Err(err("Instagram did not pin the chat"));
        }
        Ok(())
    }

    /// Edits the text of one of the account's messages. The mutation wants the item's
    /// `client_context`, which the engine does not keep: it is read from the thread's newest
    /// items (Instagram lets a message be edited for a short while only, so two pages are enough).
    pub async fn edit_message(&self, thread_id: &str, item_id: &str, text: &str) -> R<()> {
        let tid = super::direct::numeric_id(thread_id)?;
        let iid = super::direct::numeric_id(item_id)?;
        if text.trim().is_empty() {
            return Err(err("an edit needs text"));
        }
        let mut cursor: Option<String> = None;
        let mut token = None;
        for _ in 0..2 {
            let page = self.thread(tid, cursor.as_deref(), 20).await?;
            if let Some(it) = page.items.iter().find(|i| i.item_id == iid) {
                token = it.raw.get("client_context").and_then(|c| c.as_str().map(String::from).or_else(|| c.as_u64().map(|n| n.to_string())));
                break;
            }
            if !page.has_older || page.oldest_cursor.is_empty() {
                break;
            }
            cursor = Some(page.oldest_cursor);
        }
        let token = token.filter(|t| !t.is_empty()).ok_or_else(|| err("Instagram: this message can no longer be edited"))?;
        let (name, root, doc) = EDIT_MESSAGE;
        let v = self.pando_graphql(name, root, doc, &edit_variables(tid, iid, &token, text)).await?;
        if graphql_data(&v)?.get(root).and_then(Value::as_bool) != Some(true) {
            return Err(err("Instagram did not edit the message"));
        }
        Ok(())
    }

    /// A call to the app's GraphQL (Pando) with the logged-in app's headers.
    async fn pando_graphql(&self, name: &str, root: &str, doc_id: &str, variables: &Value) -> R<Value> {
        let rb = self
            .http
            .post(GRAPHQL)
            .header("X-FB-Friendly-Name", name)
            .header("X-Root-Field-Name", root)
            .header("X-GraphQL-Client-Library", "pando")
            .header("X-Client-Doc-Id", doc_id)
            .form(&graphql_form(name, doc_id, variables));
        self.authed_send(name, rb).await
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const TID: &str = "340282366841710300949128100000000001";

    fn form_has(form: &[(&'static str, String)], key: &str, val: &str) -> bool {
        form.iter().any(|(k, v)| *k == key && v == val)
    }

    #[test]
    fn an_edit_names_the_item_its_client_context_and_the_new_text() {
        let v = edit_variables(TID, "32100000000000000000000000000001", "6800012345678901234", "new text");
        assert_eq!(v["ig_thread_igid"], TID);
        assert_eq!(v["target_item_id"], "32100000000000000000000000000001");
        assert_eq!(v["offline_threading_id"], "6800012345678901234");
        assert_eq!(v["body"]["sensitive_string_value"], "new text");
        assert_eq!(EDIT_MESSAGE.1, "direct_edit_message");
    }

    #[test]
    fn an_action_is_done_only_when_instagram_says_so() {
        assert!(done(&json!({ "status": "ok" })).is_ok());
        assert!(done(&json!({ "status": "fail", "message": "x" })).is_err());
        assert!(done(&json!({})).is_err() && done(&json!([1])).is_err());
    }

    /// Requests past the first page come too; a later page that fails keeps the first ones.
    #[test]
    fn requests_are_read_past_their_first_page() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let page = |id: &str, next: Option<&str>| json!({ "inbox": { "threads": [{ "thread_id": id, "users": [] }], "has_older": next.is_some(), "oldest_cursor": next } });
        let ids = |v: Vec<Value>| v.iter().map(|r| r["thread_id"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        let all = rt.block_on(all_requests(false, |c| async move { Ok(if c.is_none() { page("1", Some("c2")) } else { page("2", None) }) })).unwrap();
        assert_eq!(ids(all), ["1", "2"]);
        let cut = rt.block_on(all_requests(false, |c| async move { if c.is_none() { Ok(page("1", Some("c2"))) } else { Err(err("HTTP 500")) } })).unwrap();
        assert_eq!(ids(cut), ["1"]);
        assert!(rt.block_on(all_requests(false, |_| async { Err(err("HTTP 500")) })).is_err());
    }

    #[test]
    fn thread_actions_are_built_as_the_app_sends_them() {
        let (p, f) = approve_form(TID, "dev").unwrap();
        assert_eq!(p, format!("direct_v2/threads/{TID}/approve/"));
        assert!(form_has(&f, "folder", "0") && form_has(&f, "_uuid", "dev"));
        let (p, f) = hide_form(TID, "dev").unwrap();
        assert_eq!(p, format!("direct_v2/threads/{TID}/hide/"));
        assert!(form_has(&f, "should_move_future_requests_to_spam", "false"));
        // Mutes: for a length, for good, and its end.
        let (p, f) = mute_form(TID, 3600, "dev").unwrap();
        assert!(p.ends_with("/mute/") && form_has(&f, "mute_seconds", "3600"));
        let (p, f) = mute_form(TID, -1, "dev").unwrap();
        assert!(p.ends_with("/mute/") && !f.iter().any(|(k, _)| *k == "mute_seconds"));
        let (p, _) = mute_form(TID, 0, "dev").unwrap();
        assert!(p.ends_with("/unmute/"));
        let (p, f) = unread_form(TID, true, "dev").unwrap();
        assert!(p.ends_with("/mark_unread/") && form_has(&f, "marked", "true"));
        let (_, f) = unread_form(TID, false, "dev").unwrap();
        assert!(form_has(&f, "marked", "false"));
        let (p, f) = pin_item_form(TID, "321", true, "dev").unwrap();
        assert!(p.ends_with("/pin_message/") && form_has(&f, "pin_message_item_id", "321"));
        assert!(f.iter().any(|(k, v)| *k == "client_context" && v.starts_with("68000")));
        let (p, f) = pin_item_form(TID, "321", false, "dev").unwrap();
        assert!(p.ends_with("/unpin_message/") && form_has(&f, "unpin_message_item_id", "321"));
        let (p, f) = title_form(TID, "  Group  ", "dev").unwrap();
        assert!(p.ends_with("/update_title/") && form_has(&f, "title", "Group"));
        let (p, f) = add_form(TID, &["1".into(), "2".into()], "dev").unwrap();
        assert!(p.ends_with("/add_user/") && form_has(&f, "user_ids", r#"["1","2"]"#));
        let (p, f) = remove_form(TID, "7", "dev").unwrap();
        assert!(p.ends_with("/remove_users/") && form_has(&f, "user_ids", r#"["7"]"#));
        let (p, f) = leave_form(TID, "dev").unwrap();
        assert!(p.ends_with("/leave/") && form_has(&f, "send_next_group_add_to_spam_opt_in_status", "did_not_get_choice"));
        // `_uuid` comes last, every time.
        assert_eq!(f.last().unwrap(), &("_uuid", "dev".to_string()));
    }

    #[test]
    fn ids_that_could_reshape_a_path_are_refused() {
        assert!(approve_form("12/../34", "dev").is_err());
        assert!(hide_form("", "dev").is_err());
        assert!(pin_item_form(TID, "1;2", true, "dev").is_err());
        assert!(add_form(TID, &["1\"]".into()], "dev").is_err());
        assert!(add_form(TID, &[], "dev").is_err());
    }

    #[test]
    fn a_group_is_created_with_its_people_and_title() {
        let b = create_group_body(&["11".into(), "22".into()], " Trip ", "99", "dev").unwrap();
        assert_eq!(b["recipient_users"], r#"["11","22"]"#);
        assert_eq!(b["thread_title"], "Trip");
        assert_eq!((b["_uid"].as_str(), b["_uuid"].as_str()), (Some("99"), Some("dev")));
        assert_eq!(b["is_partnership_folder"], "false");
        assert!(create_group_body(&["11".into()], "", "99", "dev").unwrap().get("thread_title").is_none());
        // The answer is the thread itself.
        let v = json!({ "thread_id": TID, "thread_v2_id": "17840000000000001", "is_group": true,
                        "users": [{ "pk": "11" }, { "pk": "22" }], "thread_title": "", "status": "ok" });
        let t = parse_thread(&v).unwrap();
        assert_eq!((t.thread_id.as_str(), t.is_group, t.users.len()), (TID, true, 2));
    }

    #[test]
    fn requests_read_as_the_website_gave_them() {
        let v = json!({ "inbox": { "threads": [
            { "thread_id": TID, "thread_v2_id": "1", "thread_title": "", "is_group": false, "last_activity_at": 1_765_000_000_123_456i64,
              "read_state": 1, "users": [{ "pk": 5, "username": "ann", "full_name": "", "profile_pic_url": "p", "is_verified": true, "is_private": true }],
              "items": [{ "item_id": "9", "item_type": "text", "text": "hi", "user_id": 5, "timestamp": 1_765_000_000_123_456i64 }] },
            { "thread_id": "2", "thread_title": "Club", "users": [{ "pk": "6", "username": "b" }, { "pk": "7", "username": "c" }],
              "items": [{ "item_id": "8", "item_type": "media" }], "marked_as_unread": false },
            { "no_id": true }
        ] }, "status": "ok" });
        let out = requests_out(&v, false);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0]["thread_id"], TID);
        assert_eq!(out[0]["title"], "ann");
        assert_eq!(out[0]["preview"], "hi");
        assert_eq!(out[0]["ts"], 1_765_000_000_123i64);
        assert_eq!(out[0]["unread"], true);
        assert_eq!(out[0]["hidden"], false);
        assert_eq!(out[0]["users"][0], json!({ "id": "5", "username": "ann", "full_name": "", "pic": "p", "verified": true, "private": true }));
        assert_eq!((out[1]["title"].as_str(), out[1]["group"].as_bool(), out[1]["preview"].as_str()), (Some("Club"), Some(true), Some("")));
        assert_eq!(requests_out(&v, true)[1]["hidden"], true);
        assert!(requests_out(&json!({ "status": "ok" }), false).is_empty());
        // The first page asks for a snapshot, a later one goes on from its cursor.
        let q = requests_query(None);
        assert!(q.iter().any(|(k, v)| *k == "fetch_reason" && v == "secondary_snapshot"));
        let q = requests_query(Some("CUR"));
        assert!(q.iter().any(|(k, v)| *k == "cursor" && v == "CUR") && !q.iter().any(|(k, _)| *k == "fetch_reason"));
    }

    #[test]
    fn pinned_messages_newest_first() {
        let t = json!({ "thread": { "thread_id": "1", "pinned_messages_metadata": [
            { "item_id": "10", "message_id": "mid.a", "pinned_timestamp_ms": 1000 },
            { "item_id": 11, "pinned_timestamp_ms": "3000" },
            { "item_id": "12", "pinned_timestamp_ms": 2000, "is_deleted_for_self": true },
            { "message_id": "mid.x" }
        ] } });
        assert_eq!(pinned_of(&t), vec!["11".to_string(), "10".to_string()]);
        assert!(pinned_of(&json!({ "thread_id": "1" })).is_empty());
    }

    #[test]
    fn the_apps_graphql_answers_are_read() {
        let f = graphql_form("IGPinThreadMutation", "145", &json!({ "thread_id": "1", "pin": true }));
        assert!(form_has(&f, "client_doc_id", "145") && form_has(&f, "fb_api_req_friendly_name", "IGPinThreadMutation"));
        assert!(form_has(&f, "variables", r#"{"pin":true,"thread_id":"1"}"#));
        let ok = json!({ "data": { "xdt_pin_thread": { "thread_id": "1", "is_pin": true } }, "extensions": {} });
        assert!(graphql_data(&ok).unwrap().get("xdt_pin_thread").is_some());
        let limited = json!({ "errors": [{ "code": 1675004, "message": "Rate limit exceeded" }], "data": null });
        assert!(graphql_data(&limited).unwrap_err().to_string().contains("too many requests"));
        let other = json!({ "errors": [{ "code": 1, "message": "nope" }] });
        assert!(graphql_data(&other).unwrap_err().to_string().contains("nope"));
        assert!(graphql_data(&json!({})).is_err());
    }

    /// An account logged in as the app (and connected, without any request made).
    fn native_account(name: &str) -> (std::path::PathBuf, crate::ig::Ig) {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("omni-ig-threads-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(&dir, std::sync::Arc::new(Quiet)).unwrap());
        let ig = crate::ig::Ig::new(inbox, 0);
        ig.inbox.set_setting(&ig.skey("user_id"), "1111");
        ig.set_native_mode(true);
        ig.lock().native = Some(std::sync::Arc::new(Native::new(ig.inbox.clone(), 0).unwrap()));
        (dir, ig)
    }

    #[test]
    fn chat_management_goes_to_the_apps_api() {
        let (dir, ig) = native_account("route");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        // A chat without the app's thread id is refused before any request: proof each call
        // went the app's way (the web's would say NATIVE_ONLY).
        let portal = "17890000000000001|mid.x";
        let errors = [
            rt.block_on(ig.push_mute(portal, -1)).unwrap_err(),
            rt.block_on(ig.push_pin(portal, true)).unwrap_err(),
            rt.block_on(ig.push_unread_mark(portal, true)).unwrap_err(),
            rt.block_on(ig.pin(portal, "1", true)).unwrap_err(),
            rt.block_on(ig.pinned(portal)).unwrap_err(),
            rt.block_on(ig.rename_thread(portal, "x")).unwrap_err(),
            rt.block_on(ig.add_users(portal, &["5".into()])).unwrap_err(),
            rt.block_on(ig.remove_user(portal, "5")).unwrap_err(),
            rt.block_on(ig.leave_thread(portal)).unwrap_err(),
            rt.block_on(ig.hide_thread(portal)).unwrap_err(),
        ];
        for e in errors {
            assert!(e.to_string().contains("not a valid id"), "{e}");
        }
        // A web message id is no item id of the app's.
        let portal = format!("17890000000000001|{TID}");
        assert!(rt.block_on(ig.pin(&portal, "mid.$x", true)).unwrap_err().to_string().contains("not a valid id"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dm_names_its_other_person_and_web_read_deltas_stay_out() {
        let (dir, ig) = native_account("dm");
        let me = crate::inbox::Inbox::user_id(crate::ig::NET, "1111");
        let them = crate::inbox::Inbox::user_id(crate::ig::NET, "2222");
        let (room, _) = ig.inbox.room_for(crate::ig::NET, "1111", &format!("1|{TID}"), true, "B");
        for (uid, pk) in [(&me, "1111"), (&them, "2222")] {
            ig.inbox.set_profile(uid, pk, "");
            ig.inbox.set_member(&room, uid, pk, "");
            ig.inbox.db().execute("UPDATE profile SET extra=json_set(extra, '$.igid', ?) WHERE user_id=?", rusqlite::params![pk, uid]).unwrap();
        }
        // Without a web session the account is still told apart by its pk.
        assert_eq!(ig.dm_igid(&room).as_deref(), Some("2222"));
        // The web sync socket's "Mark as unread" is not applied (the app's inbox says it).
        ig.apply_read_delta(&room, crate::ig::read_sync::ReadDelta::Unread(true));
        let marked: bool = ig.inbox.db().query_row("SELECT marked_unread FROM room WHERE room_id=?", [&room], |r| r.get(0)).unwrap();
        assert!(!marked);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Live (ignored) ----

    pub(crate) fn live_native() -> Option<Native> {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let Ok(dir) = std::env::var("IG_LIVE_DIR") else {
            println!("(set IG_LIVE_DIR to the directory live_login used)");
            return None;
        };
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(std::path::Path::new(&dir), std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        if n.saved_session().is_none() {
            println!("(no saved native session: run live_login first)");
            return None;
        }
        Some(n)
    }

    /// Reads the message requests (both folders) and prints their counts and the keys of the
    /// first one (never a value). Reads only. Run with:
    ///   IG_LIVE_DIR=... cargo test --lib ig::native::threads::tests::live_requests_probe -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_requests_probe() {
        let Some(n) = live_native() else { return };
        for folder in [Requests::Pending, Requests::Hidden] {
            match n.requests_page(folder, None).await {
                Ok(v) => {
                    let out = requests_out(&v, folder == Requests::Hidden);
                    let keys: Vec<&String> = v.pointer("/inbox/threads/0").and_then(Value::as_object).map(|o| o.keys().collect()).unwrap_or_default();
                    println!("{folder:?}: {} request(s), more: {:?}; first thread's keys: {keys:?}", out.len(), v.pointer("/inbox/has_older"));
                }
                Err(e) => println!("{folder:?}: error {e}"),
            }
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        }
    }

    /// Mutes, pins and marks unread ONE chat, each then put back as it was (unmuted, unpinned,
    /// read when it started so), checking each state on the thread as Instagram then gives it;
    /// prints states only. The chat must be
    /// the 1:1 with test_account (`IG_LIVE_THREAD=test_account`) or a group whose title holds
    /// "test" (`IG_LIVE_THREAD=<its thread id>`); anything else is refused. Run with:
    ///   IG_LIVE_DIR=... IG_LIVE_THREAD=test_account cargo test --lib ig::native::threads::tests::live_thread_state_roundtrip -- --ignored --nocapture
    /// Sends a short text to test_account and edits it, then reads it back: prints whether the
    /// edit was taken and the text changed, never the text. Run with:
    ///   IG_LIVE_DIR=... IG_LIVE_EDIT=test_account cargo test --lib ig::native::threads::tests::live_edit_message -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "sends and edits a message on Instagram"]
    async fn live_edit_message() {
        if std::env::var("IG_LIVE_EDIT").as_deref() != Ok(crate::ig::native::TEST_ACCOUNT) {
            return println!("(set IG_LIVE_EDIT=test_account: this sends and edits a message there)");
        }
        let Some(n) = live_native() else { return };
        let pause = || tokio::time::sleep(std::time::Duration::from_millis(3000));
        let page = n.inbox(None, 20).await.expect("inbox read");
        let Some(t) = page.threads.iter().find(|t| !t.is_group && t.users.len() == 1 && t.users[0].username == crate::ig::native::TEST_ACCOUNT) else {
            return println!("(test_account's chat is not in the inbox's first page)");
        };
        let tid = t.thread_id.clone();
        let item = match n.send_text(&tid, "Mosaik check", None).await {
            Ok(id) => id,
            Err(e) => return println!("SEND error: {e}"),
        };
        println!("sent: ok");
        pause().await;
        match n.edit_message(&tid, &item, "Mosaik check (edited)").await {
            Ok(()) => println!("edit: ok"),
            Err(e) => return println!("EDIT error: {e}"),
        }
        pause().await;
        let back = n.thread(&tid, None, 20).await.expect("thread read");
        let it = back.items.iter().find(|i| i.item_id == item);
        println!(
            "read back: found {}, text changed {}, edit keys {:?}",
            it.is_some(),
            it.and_then(|i| i.text.as_deref()) == Some("Mosaik check (edited)"),
            it.and_then(|i| i.raw.as_object()).map(|o| o.keys().filter(|k| k.contains("edit")).cloned().collect::<Vec<_>>())
        );
    }

    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_thread_state_roundtrip() {
        let Ok(target) = std::env::var("IG_LIVE_THREAD") else {
            return println!("(set IG_LIVE_THREAD to test_account or a test group's thread id)");
        };
        let Some(n) = live_native() else { return };
        let pause = || tokio::time::sleep(std::time::Duration::from_millis(2000));
        let page = n.inbox(None, 20).await.expect("inbox read");
        let thread = page.threads.iter().find(|t| {
            if target == crate::ig::native::TEST_ACCOUNT {
                !t.is_group && t.users.len() == 1 && t.users[0].username == crate::ig::native::TEST_ACCOUNT
            } else {
                t.thread_id == target && t.is_group && t.title.to_lowercase().contains("test")
            }
        });
        let Some(t) = thread else { return println!("(no such chat in the inbox's first page, or not an allowed one)") };
        let tid = t.thread_id.clone();
        println!("start: muted {}, pinned {}, marked unread {}", t.muted, t.pinned, t.marked_unread);
        let state = |t: &NThread| (t.muted, t.pinned, t.marked_unread);

        // Each state is changed, then put back as it was.
        for what in ["mute", "pin", "unread"] {
            let was = match what {
                "mute" => t.muted,
                "pin" => t.pinned,
                _ => t.marked_unread,
            };
            for on in [!was, was] {
                pause().await;
                let r = match what {
                    "mute" => n.mute_thread(&tid, if on { -1 } else { 0 }).await,
                    "pin" => n.pin_thread(&tid, on).await,
                    _ => n.mark_thread_unread(&tid, on).await,
                };
                println!("{what} -> {on}: {:?}", r.map_err(|e| e.to_string()));
                pause().await;
                println!("  then (muted, pinned, marked unread) = {:?}", n.thread(&tid, None, 1).await.map(|t| state(&t)).map_err(|e| e.to_string()));
            }
        }

        pause().await;
        match n.pinned_items(&tid).await {
            Ok(p) => println!("pinned messages: {}", p.len()),
            Err(e) => println!("pinned messages: error {e}"),
        }
    }
}
