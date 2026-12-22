//! The REST API by resources: accounts, chats, messages, attachments, reactions, calls, events,
//! webhooks. Each route is one tool call (the same plans, limits, stop switch, confirmations and
//! access as the MCP), its answer as `{data, notes}` and its failure as `{error: {code, message}}`
//! with an HTTP status that says what to do. `Idempotency-Key` on a POST, PATCH or DELETE: the same
//! key again within 24 h gets the first answer, without doing it twice. The OpenAPI 3.1 document
//! (GET /v1/openapi.json, `mosaik-mcp openapi`) is made from the same table, with the tools'
//! own argument schemas.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use hyper::StatusCode;
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::server::Server;

pub struct Route {
    pub method: &'static str,
    pub path: &'static str,
    pub op: &'static str,
    pub tool: &'static str,
    /// Fixed arguments, as JSON (an action).
    pub fixed: &'static str,
    pub summary: &'static str,
    /// Query parameters: name (the tool's argument), type, what it is.
    pub query: &'static [(&'static str, &'static str, &'static str)],
    /// Whether it takes a JSON body (the tool's other arguments).
    pub body: bool,
    pub created: bool,
    pub tag: &'static str,
    /// The body's fields, for a tool whose other actions take more (empty: all of the tool's).
    pub only: &'static [&'static str],
    /// The body's fields this route can't go without, beyond the tool's own.
    pub needs: &'static [&'static str],
}

const R: Route = Route { method: "GET", path: "", op: "", tool: "", fixed: "{}", summary: "", query: &[], body: false, created: false, tag: "", only: &[], needs: &[] };

pub const ROUTES: &[Route] = &[
    Route { path: "/v1/accounts", op: "listAccounts", tool: "get_status", summary: "Connected accounts and their state, the networks that can be added, the plan.", tag: "Accounts", ..R },
    Route { method: "POST", path: "/v1/accounts", op: "connectAccount", tool: "login_start", summary: "Start connecting an account (QR, pairing code, password and 2FA): a login session to follow.", body: true, created: true, tag: "Accounts", only: &["network", "method"], ..R },
    Route { path: "/v1/logins/{session_id}", op: "getLogin", tool: "login_status", summary: "A login session's step (the QR to show, the code to ask for, done).", query: &[("version", "integer", "the last version seen: waits for a newer step"), ("wait_seconds", "integer", "wait up to this long for a change")], tag: "Accounts", ..R },
    Route { method: "POST", path: "/v1/logins/{session_id}", op: "continueLogin", tool: "login_continue", summary: "Give the values a login step asks for (code, password).", body: true, tag: "Accounts", ..R },
    Route { method: "DELETE", path: "/v1/logins/{session_id}", op: "cancelLogin", tool: "login_status", fixed: r#"{"cancel":true}"#, summary: "Cancel a login session.", tag: "Accounts", ..R },
    Route { method: "DELETE", path: "/v1/accounts/{network}/{account}", op: "disconnectAccount", tool: "logout", summary: "Disconnect an account and forget its session.", tag: "Accounts", ..R },
    Route { path: "/v1/chats", op: "listChats", tool: "list_chats", summary: "Chats: pinned first, then the most recent activity. Page with next.cursor.", query: &[("network", "string", "only this network"), ("unread_only", "boolean", "only chats with unread messages"), ("archived", "boolean", "the archived chats"), ("limit", "integer", "at most this many (200)"), ("cursor", "string", "the next page: next.cursor of the last answer"), ("before_ts", "integer", "older form of the next page: chats whose last activity is before this time (ms); chats of the same time can be skipped")], tag: "Chats", ..R },
    Route { method: "POST", path: "/v1/chats", op: "startChat", tool: "start_chat", summary: "Open a chat with someone (a phone number, a username): sends nothing.", body: true, created: true, tag: "Chats", ..R },
    Route { path: "/v1/chats/search", op: "findChats", tool: "find_chats", summary: "Chats by a person's or group's name, and messages with the words.", query: &[("query", "string", "the name or words")], tag: "Chats", ..R },
    Route { path: "/v1/chats/{chat_id}", op: "getChat", tool: "read_messages", fixed: r#"{"limit":1}"#, summary: "One chat and its last message.", tag: "Chats", ..R },
    Route { method: "POST", path: "/v1/chats/{chat_id}/read", op: "markChatRead", tool: "mark_read", summary: "Mark a chat read (the other side sees it, as on the phone).", tag: "Chats", ..R },
    Route { path: "/v1/chats/{chat_id}/messages", op: "listMessages", tool: "read_messages", summary: "A chat's messages, oldest first. Older ones: next.before_ts (asked from the network when not kept here).", query: &[("limit", "integer", "at most this many (default 30)"), ("before_ts", "integer", "messages before this time (ms): the next page")], tag: "Messages", ..R },
    Route { method: "POST", path: "/v1/chats/{chat_id}/messages", op: "sendMessage", tool: "send_message", summary: "Send a text message (reply_to: answer a message).", body: true, created: true, tag: "Messages", ..R },
    Route { method: "POST", path: "/v1/chats/{chat_id}/attachments", op: "sendAttachment", tool: "send_file", summary: "Send a photo, video, audio or document: content_base64 and file_name (or a path on this computer), a caption.", body: true, created: true, tag: "Messages", ..R },
    Route { method: "PATCH", path: "/v1/chats/{chat_id}/messages/{message_id}", op: "editMessage", tool: "manage_message", fixed: r#"{"action":"edit"}"#, summary: "Edit a message you sent.", body: true, tag: "Messages", only: &["text"], needs: &["text"], ..R },
    Route { method: "DELETE", path: "/v1/chats/{chat_id}/messages/{message_id}", op: "deleteMessage", tool: "manage_message", fixed: r#"{"action":"delete"}"#, summary: "Delete a message for everyone (the user may be asked).", tag: "Messages", ..R },
    Route { method: "POST", path: "/v1/chats/{chat_id}/messages/{message_id}/forward", op: "forwardMessage", tool: "manage_message", fixed: r#"{"action":"forward"}"#, summary: "Forward a message to another chat (to_chat_id).", body: true, created: true, tag: "Messages", only: &["to_chat_id"], needs: &["to_chat_id"], ..R },
    Route { method: "POST", path: "/v1/chats/{chat_id}/messages/{message_id}/reactions", op: "react", tool: "react", summary: "React with an emoji (the same again takes it back).", body: true, tag: "Messages", ..R },
    Route { path: "/v1/chats/{chat_id}/messages/{message_id}/media", op: "getMedia", tool: "view_media", summary: "A message's photo, video, audio or file (include_file: the file in base64).", query: &[("include_file", "boolean", "the file itself, in base64")], tag: "Messages", ..R },
    Route { path: "/v1/messages/search", op: "searchMessages", tool: "search_messages", summary: "Full-text search in the messages kept on this computer.", query: &[("query", "string", "the words"), ("chat_id", "string", "only this chat"), ("limit", "integer", "at most this many (100)")], tag: "Messages", ..R },
    Route { path: "/v1/people/search", op: "searchPeople", tool: "search_people", summary: "Find someone on a network (username, name, phone) to start a chat with.", query: &[("network", "string", "the network"), ("query", "string", "a username, name or phone number")], tag: "Chats", ..R },
    Route { path: "/v1/events", op: "listEvents", tool: "events", fixed: r#"{"action":"list"}"#, summary: "Events after a seq (long poll with wait_seconds): messages, reactions, statuses, calls, account states.", query: &[("after", "integer", "the last seq you saw (next_after of the last answer)"), ("types", "array", "only these types, comma-separated (message.*, account.status…)"), ("limit", "integer", "at most this many (500)"), ("wait_seconds", "integer", "wait up to this long for the first one (300)")], tag: "Events", ..R },
    Route { path: "/v1/webhooks", op: "listWebhooks", tool: "events", fixed: r#"{"action":"webhooks"}"#, summary: "The webhooks, their delivery state (never their secret).", tag: "Events", ..R },
    Route { method: "POST", path: "/v1/webhooks", op: "createWebhook", tool: "events", fixed: r#"{"action":"webhook_add"}"#, summary: "Send events to a URL, signed (MCP Agent; the user may be asked). Its secret is in this answer only.", body: true, created: true, tag: "Events", only: &["url", "types"], needs: &["url"], ..R },
    Route { method: "DELETE", path: "/v1/webhooks/{id}", op: "deleteWebhook", tool: "events", fixed: r#"{"action":"webhook_remove"}"#, summary: "Remove a webhook.", tag: "Events", ..R },
    Route { method: "POST", path: "/v1/webhooks/{id}/test", op: "testWebhook", tool: "events", fixed: r#"{"action":"webhook_test"}"#, summary: "POST a webhook.test event to it now.", tag: "Events", ..R },
    Route { path: "/v1/calls", op: "listCalls", tool: "call", fixed: r#"{"action":"list"}"#, summary: "Calls ringing or going on.", tag: "Calls", ..R },
    Route { method: "POST", path: "/v1/calls", op: "startCall", tool: "call", fixed: r#"{"action":"start"}"#, summary: "Call a chat (MCP Agent): with a goal, the agent holds the call with your own model until it is reached.", body: true, created: true, tag: "Calls", only: &["chat_id", "goal", "first_words", "max_turns", "language", "record", "video"], needs: &["chat_id"], ..R },
    Route { method: "POST", path: "/v1/calls/{call_id}/answer", op: "answerCall", tool: "call", fixed: r#"{"action":"answer"}"#, summary: "Answer a ringing call (with a goal: the agent holds it).", body: true, tag: "Calls", only: &["goal", "first_words", "max_turns", "language", "record"], ..R },
    Route { method: "POST", path: "/v1/calls/{call_id}/say", op: "sayInCall", tool: "call", fixed: r#"{"action":"say"}"#, summary: "Speak a text (or play an audio file) in the call.", body: true, tag: "Calls", only: &["text", "audio_path", "language", "no_wait"], ..R },
    Route { method: "POST", path: "/v1/calls/{call_id}/listen", op: "listenInCall", tool: "call", fixed: r#"{"action":"listen"}"#, summary: "What the other side says next, as text (this computer's voice model).", body: true, only: &["wait_seconds", "silence_ms", "transcribe", "language"], tag: "Calls", ..R },
    Route { path: "/v1/calls/{call_id}/agent", op: "getCallAgent", tool: "call", fixed: r#"{"action":"agent_status"}"#, summary: "The call agent's state and transcript so far.", tag: "Calls", ..R },
    Route { method: "DELETE", path: "/v1/calls/{call_id}/agent", op: "stopCallAgent", tool: "call", fixed: r#"{"action":"agent_stop"}"#, summary: "Stop the call agent: it finishes its sentence and hangs up.", tag: "Calls", ..R },
    Route { method: "DELETE", path: "/v1/calls/{call_id}", op: "hangUp", tool: "call", fixed: r#"{"action":"hangup"}"#, summary: "Hang up.", tag: "Calls", ..R },
];

/// The route for a method and path, with what the path holds.
pub fn find(method: &str, path: &str) -> Result<(&'static Route, Map<String, Value>), bool> {
    let got: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    let mut path_known = false;
    for r in ROUTES {
        let want: Vec<&str> = r.path.split('/').collect();
        if want.len() != got.len() {
            continue;
        }
        let mut args = Map::new();
        let fits = want.iter().zip(&got).all(|(w, g)| match w.strip_prefix('{').and_then(|w| w.strip_suffix('}')) {
            Some(name) if !g.is_empty() => {
                args.insert(name.to_string(), json!(decode(g, false)));
                true
            }
            Some(_) => false,
            None => w == g,
        });
        if !fits {
            continue;
        }
        path_known = true;
        if r.method == method {
            return Ok((r, args));
        }
    }
    Err(path_known)
}

/// %XX decoded (and + as a space in a query).
pub fn decode(v: &str, plus: bool) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' if plus => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(x) => {
                        out.push(x);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            x => out.push(x),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The query string's parameters this route takes, typed.
pub fn query_args(r: &Route, query: &str) -> Result<Map<String, Value>, String> {
    let given: HashMap<String, String> = query.split('&').filter(|kv| !kv.is_empty()).map(|kv| kv.split_once('=').unwrap_or((kv, ""))).map(|(k, v)| (decode(k, true), decode(v, true))).collect();
    let mut out = Map::new();
    for (name, ty, _) in r.query {
        let Some(v) = given.get(*name) else { continue };
        let value = match *ty {
            "integer" => json!(v.parse::<i64>().map_err(|_| format!("{name} must be a whole number"))?),
            "boolean" => json!(match v.as_str() {
                "true" | "1" | "" => true,
                "false" | "0" => false,
                _ => return Err(format!("{name} must be true or false")),
            }),
            "array" => json!(v.split(',').map(str::trim).filter(|s| !s.is_empty()).collect::<Vec<_>>()),
            _ => json!(v),
        };
        out.insert(name.to_string(), value);
    }
    Ok(out)
}

/// A failure, as every route gives it.
pub fn error(status: StatusCode, code: &str, message: &str, details: Option<Value>) -> (StatusCode, Value) {
    let mut e = json!({ "code": code, "message": message });
    if let Some(d) = details {
        e["details"] = d;
    }
    (status, json!({ "error": e }))
}

/// A tool's failure as an HTTP status and code.
fn failure(r: &CallToolResult, text: &str) -> (StatusCode, Value) {
    let t = text.to_ascii_lowercase();
    if let Some(d) = r.structured_content.clone() {
        return error(StatusCode::PAYMENT_REQUIRED, "plan_required", text, Some(d));
    }
    let has = |w: &[&str]| w.iter().any(|w| t.contains(w));
    let (status, code) = if has(&["deserialize", "missing field", "invalid type", "needs ", "must be", "unknown action", "unknown option", "unknown event", "must start with"]) {
        (StatusCode::BAD_REQUEST, "invalid_request")
    } else if has(&["user said no", "didn't say yes", "strict", "stopped:", "everything is stopped", "not allowed", "isn't allowed", "can't be used", "this access"]) {
        (StatusCode::FORBIDDEN, "forbidden")
    } else if has(&["limit reached", "too many", "slow down", "per hour", "per minute", "pace"]) {
        (StatusCode::TOO_MANY_REQUESTS, "rate_limited")
    } else if has(&["no such", "not found", "unknown chat", "no chat", "no call", "no message", "isn't here any more"]) {
        (StatusCode::NOT_FOUND, "not_found")
    } else {
        (StatusCode::UNPROCESSABLE_ENTITY, "failed")
    };
    error(status, code, text, None)
}

/// A tool's answer as a route gives it: `{data, notes, images}`, `next` for a page.
pub fn answer(r: &Route, result: &CallToolResult) -> (StatusCode, Value) {
    let texts: Vec<String> = result.content.iter().filter_map(|c| c.as_text().map(|t| t.text.clone())).collect();
    let first = texts.first().cloned().unwrap_or_default();
    if result.is_error == Some(true) {
        return failure(result, &first);
    }
    let mut data = serde_json::from_str::<Value>(&first).unwrap_or_else(|_| match r.op {
        // An empty list said in words: an empty list.
        "listChats" => json!({ "chats": [] }),
        _ => json!({ "message": first }),
    });
    let mut out = json!({});
    // A page: the cursor for the next one, as a value.
    if let Some(more) = data.get("more").and_then(Value::as_str)
        && let Some(n) = more.split("before_ts=").nth(1).and_then(|n| n.trim().split(|c: char| !c.is_ascii_digit()).next()).and_then(|n| n.parse::<i64>().ok())
    {
        out["next"] = json!({ "before_ts": n });
    }
    // list_chats: its cursor, and the older before_ts for clients that only know it.
    if let Some(c) = data.get("next_cursor").and_then(Value::as_str) {
        out["next"] = json!({ "cursor": c, "before_ts": data["next_before_ts"] });
    }
    if r.op == "listEvents" {
        out["next"] = json!({ "after": data["next_after"] });
    }
    if let Some(o) = data.as_object_mut() {
        o.remove("mosaik_tip");
        o.remove("more");
        o.remove("next_cursor");
        o.remove("next_before_ts");
    }
    out["data"] = data;
    if texts.len() > 1 {
        out["notes"] = json!(texts[1..]);
    }
    let images: Vec<Value> = result.content.iter().filter_map(|c| c.as_image().map(|i| json!({ "mime": i.mime_type, "base64": i.data }))).collect();
    if !images.is_empty() {
        out["images"] = json!(images);
    }
    (if r.created { StatusCode::CREATED } else { StatusCode::OK }, out)
}

/// Runs a route: the path's, the query's and the body's arguments, the fixed ones last.
pub async fn run(server: &Server, r: &Route, mut args: Map<String, Value>, query: &str, body: Option<Map<String, Value>>) -> (StatusCode, Value) {
    match query_args(r, query) {
        Ok(q) => args.extend(q),
        Err(e) => return error(StatusCode::BAD_REQUEST, "invalid_request", &e, None),
    }
    if let Some(n) = r.needs.iter().find(|n| body.as_ref().is_none_or(|b| b.get(**n).is_none_or(Value::is_null))) {
        return error(StatusCode::BAD_REQUEST, "invalid_request", &format!("The body needs {n}."), None);
    }
    if let Some(b) = body {
        for (k, v) in b {
            if !r.only.is_empty() && !r.only.contains(&k.as_str()) {
                return error(StatusCode::BAD_REQUEST, "invalid_request", &format!("Unknown field {k}: {}.", r.only.join(", ")), None);
            }
            // The path says which chat or message: a body can't change it.
            args.entry(k).or_insert(v);
        }
    }
    if let Ok(Value::Object(f)) = serde_json::from_str::<Value>(r.fixed) {
        args.extend(f);
    }
    let result = server.run_tool(r.tool, args).await;
    answer(r, &result)
}

// ---- Idempotency ----

struct Kept {
    hash: String,
    /// None while the first request runs.
    answer: Option<(u16, Value)>,
    at: i64,
}

fn kept() -> &'static Mutex<HashMap<String, Kept>> {
    static K: OnceLock<Mutex<HashMap<String, Kept>>> = OnceLock::new();
    K.get_or_init(|| Mutex::new(HashMap::new()))
}

const IDEM_FILE: &str = "idempotency.json";
const IDEM_MS: i64 = 86_400_000;

fn load(dir: &Path, map: &mut HashMap<String, Kept>) {
    if !map.is_empty() {
        return;
    }
    let Ok(v) = std::fs::read(dir.join(IDEM_FILE)).map(|b| serde_json::from_slice::<Value>(&b).unwrap_or_default()) else { return };
    let cut = crate::text::now_ms() - IDEM_MS;
    for (k, e) in v.as_object().into_iter().flatten() {
        let at = e["at"].as_i64().unwrap_or(0);
        if at >= cut {
            // Still running when that process stopped: whether it took effect is unknown.
            let answer = if e["pending"] == true { unknown() } else { (e["status"].as_u64().unwrap_or(200) as u16, e["body"].clone()) };
            map.insert(k.clone(), Kept { hash: e["hash"].as_str().unwrap_or("").into(), answer: Some(answer), at });
        }
    }
}

/// The answer to a key whose first request stopped midway (cancelled, or mosaik-mcp stopped):
/// never run again, since it may have taken effect.
fn unknown() -> (u16, Value) {
    let (_, b) = error(StatusCode::CONFLICT, "outcome_unknown", "The first request with this Idempotency-Key stopped midway (cancelled, or mosaik-mcp stopped): it may or may not have taken effect. Check (e.g. the chat's last messages) before trying again with a new key.", None);
    (409, b)
}

/// A request with a key that ended without an answer (its connection dropped): kept as unknown.
pub fn idem_abandon(dir: &Path, id: &str) {
    let mut map = kept().lock().unwrap();
    if let Some(e) = map.get_mut(id)
        && e.answer.is_none()
    {
        e.answer = Some(unknown());
        let _ = save(dir, &map);
    }
}

/// Kept on disk: the answers, and the requests still running (written before they act).
fn save(dir: &Path, map: &HashMap<String, Kept>) -> std::io::Result<()> {
    let v: Map<String, Value> = map
        .iter()
        .map(|(k, e)| {
            (k.clone(), match &e.answer {
                Some((s, b)) => json!({ "hash": e.hash, "status": s, "body": b, "at": e.at }),
                None => json!({ "hash": e.hash, "pending": true, "at": e.at }),
            })
        })
        .collect();
    crate::fsx::write_private(&dir.join(IDEM_FILE), &serde_json::to_vec(&v).unwrap_or_default())
}

pub enum Idem {
    /// Go on, and keep the answer under this key.
    Run(String),
    /// The answer given the first time.
    Replay(StatusCode, Value),
    Refuse(StatusCode, Value),
}

/// Before a request with an Idempotency-Key: run it, give the first answer, or refuse.
pub fn idem_begin(dir: &Path, token_hint: &str, key: &str, method: &str, path: &str, body: &[u8]) -> Idem {
    if key.is_empty() || key.len() > 255 {
        let (s, b) = error(StatusCode::BAD_REQUEST, "invalid_request", "Idempotency-Key: 1 to 255 characters.", None);
        return Idem::Refuse(s, b);
    }
    let id = format!("{token_hint}:{key}");
    let hash: String = Sha256::new().chain_update(method).chain_update(path).chain_update(body).finalize().iter().map(|b| format!("{b:02x}")).collect();
    let mut map = kept().lock().unwrap();
    load(dir, &mut map);
    let cut = crate::text::now_ms() - IDEM_MS;
    map.retain(|_, e| e.at >= cut || e.answer.is_none());
    match map.get(&id) {
        Some(e) if e.hash != hash => {
            let (s, b) = error(StatusCode::UNPROCESSABLE_ENTITY, "idempotency_mismatch", "This Idempotency-Key was used for another request.", None);
            Idem::Refuse(s, b)
        }
        Some(Kept { answer: None, .. }) => {
            let (s, b) = error(StatusCode::CONFLICT, "in_progress", "A request with this Idempotency-Key is still running: try again in a moment.", None);
            Idem::Refuse(s, b)
        }
        Some(Kept { answer: Some((s, b)), .. }) => Idem::Replay(StatusCode::from_u16(*s).unwrap_or(StatusCode::OK), b.clone()),
        None => {
            map.insert(id.clone(), Kept { hash, answer: None, at: crate::text::now_ms() });
            // On disk before it acts: a stop midway leaves it known as started. Not written: not run
            // (a restart wouldn't know it ran, and the same key would run it twice).
            if let Err(e) = save(dir, &map) {
                map.remove(&id);
                let (s, b) = error(StatusCode::SERVICE_UNAVAILABLE, "unavailable", &format!("The Idempotency-Key can't be kept ({e}): nothing was done. Try again later."), None);
                return Idem::Refuse(s, b);
            }
            Idem::Run(id)
        }
    }
}

/// After it: its answer kept (a failure that may pass later, 409/429/5xx, is not: tried again).
pub fn idem_end(dir: &Path, id: &str, status: StatusCode, body: &Value) {
    let mut map = kept().lock().unwrap();
    let retry = matches!(status.as_u16(), 409 | 429) || status.is_server_error();
    if retry {
        map.remove(id);
    } else if let Some(e) = map.get_mut(id) {
        e.answer = Some((status.as_u16(), body.clone()));
    }
    if let Err(e) = save(dir, &map) {
        log::warn!("Idempotency-Key answers not kept: {e}");
    }
}

// ---- OpenAPI ----

/// The OpenAPI 3.1 document of the REST API, the request bodies from the tools' schemas.
pub fn openapi(tools: &[rmcp::model::Tool]) -> Value {
    let schema_of = |name: &str| tools.iter().find(|t| t.name == name).map(|t| Value::Object((*t.input_schema).clone())).unwrap_or(json!({ "type": "object" }));
    let mut paths = Map::new();
    for r in ROUTES {
        let path_params: Vec<&str> = r.path.split('/').filter_map(|s| s.strip_prefix('{').and_then(|s| s.strip_suffix('}'))).collect();
        let fixed: Map<String, Value> = serde_json::from_str(r.fixed).unwrap_or_default();
        let mut params: Vec<Value> = path_params.iter().map(|p| json!({ "name": p, "in": "path", "required": true, "schema": { "type": "string" } })).collect();
        for (name, ty, what) in r.query {
            let schema = if *ty == "array" { json!({ "type": "array", "items": { "type": "string" } }) } else { json!({ "type": ty }) };
            params.push(json!({ "name": name, "in": "query", "required": false, "description": what, "schema": schema, "style": "form", "explode": false }));
        }
        let mut op = json!({
            "operationId": r.op, "summary": r.summary, "tags": [r.tag], "x-mosaik-tool": r.tool,
            "parameters": params,
            "responses": {
                if r.created { "201" } else { "200" }: { "description": "Done.", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Answer" } } } },
                "400": { "$ref": "#/components/responses/Error" }, "401": { "description": "The token is missing, wrong or revoked." },
                "402": { "$ref": "#/components/responses/Error" }, "403": { "$ref": "#/components/responses/Error" },
                "404": { "$ref": "#/components/responses/Error" }, "409": { "$ref": "#/components/responses/Error" },
                "422": { "$ref": "#/components/responses/Error" }, "429": { "$ref": "#/components/responses/Error" },
            },
        });
        if r.method != "GET" {
            op["parameters"].as_array_mut().unwrap().push(json!({ "name": "Idempotency-Key", "in": "header", "required": false, "description": "The same key again within 24 h gets the first answer, without doing it twice.", "schema": { "type": "string", "maxLength": 255 } }));
        }
        if r.body {
            let mut s = schema_of(r.tool);
            let keep = |k: &str| !path_params.contains(&k) && !fixed.contains_key(k) && (r.only.is_empty() || r.only.contains(&k));
            if let Some(props) = s.get_mut("properties").and_then(Value::as_object_mut) {
                props.retain(|k, _| keep(k));
            }
            let mut req: Vec<Value> = s.get("required").and_then(Value::as_array).cloned().unwrap_or_default();
            req.retain(|k| k.as_str().is_some_and(keep));
            for n in r.needs {
                if !req.iter().any(|k| k == n) {
                    req.push(json!(n));
                }
            }
            s["required"] = json!(req);
            if let Some(o) = s.as_object_mut() {
                o.remove("title");
                o.remove("$schema");
            }
            op["requestBody"] = json!({ "required": true, "content": { "application/json": { "schema": s } } });
        }
        let entry = paths.entry(r.path.to_string()).or_insert_with(|| json!({}));
        entry[r.method.to_ascii_lowercase()] = op;
    }
    // Connection links (http.rs, connect.rs): not a tool, MCP Pro.
    paths.insert("/v1/connect-links".into(), json!({
        "get": { "operationId": "listConnectLinks", "summary": "The connection links, their state (open, used, expired).", "tags": ["Accounts"], "responses": { "200": { "description": "Done.", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Answer" } } } } } },
        "post": { "operationId": "createConnectLink", "summary": "A link to a page where someone connects an account (QR, pairing code, password and 2FA), valid once for `minutes` (30, at most 1440). MCP Pro.", "tags": ["Accounts"],
            "requestBody": { "content": { "application/json": { "schema": { "type": "object", "properties": {
                "network": { "type": "string", "description": "Only this network (empty: the user picks)." },
                "minutes": { "type": "integer", "minimum": 1, "maximum": 1440 }, "label": { "type": "string", "maxLength": 80 } } } } } },
            "responses": { "201": { "description": "data.url: the page (send it as is; it is the only credential).", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Answer" } } } },
                "402": { "$ref": "#/components/responses/Error" }, "403": { "$ref": "#/components/responses/Error" } } },
    }));
    paths.insert("/v1/connect-links/{id}".into(), json!({ "delete": { "operationId": "revokeConnectLink", "summary": "Revoke a connection link.", "tags": ["Accounts"],
        "parameters": [{ "name": "id", "in": "path", "required": true, "schema": { "type": "string" } }],
        "responses": { "200": { "description": "Done." }, "404": { "$ref": "#/components/responses/Error" } } } }));
    let event_types: Vec<&str> = crate::events::TYPES.to_vec();
    let mut webhooks = Map::new();
    webhooks.insert("event".into(), json!({ "post": {
        "summary": "An event, POSTed to each webhook that wants its type, in order, at least once.",
        "parameters": [
            { "name": "X-Mosaik-Signature", "in": "header", "required": true, "description": "t=<unix seconds>,v1=<hex HMAC-SHA256 of \"<t>.<body>\" keyed with the webhook's secret>", "schema": { "type": "string" } },
            { "name": "X-Mosaik-Event", "in": "header", "required": true, "schema": { "type": "string", "enum": event_types } },
            { "name": "X-Mosaik-Delivery", "in": "header", "required": true, "description": "The event's seq: drop a duplicate with it.", "schema": { "type": "string" } },
        ],
        "requestBody": { "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Event" } } } },
        "responses": { "2XX": { "description": "Received. Anything else (or no answer in 15 s): sent again, 2 s, 10 s, 1 min, 5 min, then every 15 min, for 3 days." } },
    }}));
    let tags: Vec<Value> = ["Accounts", "Chats", "Messages", "Calls", "Events"].iter().map(|t| json!({ "name": t })).collect();
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "mosaik-mcp REST API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "WhatsApp, Instagram, Telegram, Signal, Messenger, Discord… from your own computer, as resources. The same plans, limits and stop switch as the MCP. Start it with `mosaik-mcp http`; the token is in `mosaik-mcp token`.",
        },
        "servers": [{ "url": "http://127.0.0.1:8765" }],
        "security": [{ "bearer": [] }],
        "tags": tags,
        "paths": paths,
        "webhooks": webhooks,
        "components": {
            "securitySchemes": { "bearer": { "type": "http", "scheme": "bearer" } },
            "schemas": {
                "Answer": { "type": "object", "required": ["data"], "properties": {
                    "data": { "description": "The result (the tool's own JSON)." },
                    "next": { "type": "object", "description": "The next page's parameters (cursor for chats, before_ts for messages, after for events), when there are more." },
                    "notes": { "type": "array", "items": { "type": "string" }, "description": "A trial left, a pace note." },
                    "images": { "type": "array", "items": { "type": "object", "properties": { "mime": { "type": "string" }, "base64": { "type": "string" } } } },
                } },
                "Error": { "type": "object", "required": ["error"], "properties": { "error": { "type": "object", "required": ["code", "message"], "properties": {
                    "code": { "type": "string", "enum": ["invalid_request", "unauthorized", "plan_required", "forbidden", "not_found", "method_not_allowed", "in_progress", "idempotency_mismatch", "failed", "rate_limited", "too_large"] },
                    "message": { "type": "string", "description": "What happened, in words to show or to act on." },
                    "details": { "description": "plan_required: the plan that does it and how to get it." },
                } } } },
                "Event": { "type": "object", "required": ["seq", "type", "time", "data"], "properties": {
                    "seq": { "type": "integer", "description": "Grows, never reused." },
                    "type": { "type": "string", "enum": event_types },
                    "time": { "type": "string" }, "ts": { "type": "integer", "description": "ms since 1970" },
                    "data": { "type": "object", "description": "message.*: chat_id, name, network, account, group, message; call.*: call_id, network, who, outgoing, video; account.status: network, account, status (connected, connecting, needs_login, error, removed), action." },
                } },
            },
            "responses": { "Error": { "description": "Failed: error.code says what to do.", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } } } },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_match_and_decode() {
        let (r, a) = find("GET", "/v1/chats/%21abc%3Amosaik/messages").unwrap();
        assert_eq!(r.op, "listMessages");
        assert_eq!(a["chat_id"], "!abc:mosaik");
        assert_eq!(find("GET", "/v1/chats/search").unwrap().0.op, "findChats");
        assert_eq!(find("DELETE", "/v1/chats/x/messages/y").unwrap().0.op, "deleteMessage");
        assert_eq!(find("PUT", "/v1/chats/x").err(), Some(true), "known path, other method: 405");
        assert_eq!(find("GET", "/v1/nope").err(), Some(false));
        let q = query_args(find("GET", "/v1/events").unwrap().0, "after=5&types=message.*,call.ended&wait_seconds=3").unwrap();
        assert_eq!(q["after"], 5);
        assert_eq!(q["types"], json!(["message.*", "call.ended"]));
        assert!(query_args(find("GET", "/v1/events").unwrap().0, "after=x").is_err());
        assert_eq!(decode("a+b%20c%2", true), "a b c%2");
        // Every operation once.
        let mut ops: Vec<&str> = ROUTES.iter().map(|r| r.op).collect();
        ops.sort();
        ops.dedup();
        assert_eq!(ops.len(), ROUTES.len());
    }

    #[test]
    fn idempotency_replays_the_first_answer() {
        let dir = std::env::temp_dir().join(format!("mosaik-idem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let Idem::Run(id) = idem_begin(&dir, "t", "k1", "POST", "/v1/x", b"{}") else { panic!() };
        assert!(matches!(idem_begin(&dir, "t", "k1", "POST", "/v1/x", b"{}"), Idem::Refuse(StatusCode::CONFLICT, _)));
        idem_end(&dir, &id, StatusCode::CREATED, &json!({ "data": 1 }));
        assert!(matches!(idem_begin(&dir, "t", "k1", "POST", "/v1/x", b"{}"), Idem::Replay(StatusCode::CREATED, _)));
        assert!(matches!(idem_begin(&dir, "t", "k1", "POST", "/v1/x", b"{\"a\":1}"), Idem::Refuse(StatusCode::UNPROCESSABLE_ENTITY, _)));
        // Another token's key is another key.
        assert!(matches!(idem_begin(&dir, "u", "k1", "POST", "/v1/x", b"{}"), Idem::Run(_)));
        // Its client went away midway: never run again, never stuck.
        let Idem::Run(id) = idem_begin(&dir, "t", "k2", "POST", "/v1/x", b"{}") else { panic!() };
        idem_abandon(&dir, &id);
        assert!(matches!(idem_begin(&dir, "t", "k2", "POST", "/v1/x", b"{}"), Idem::Replay(StatusCode::CONFLICT, _)));
        // Running when the process stopped: known as started after a restart.
        let Idem::Run(_) = idem_begin(&dir, "t", "k3", "POST", "/v1/x", b"{}") else { panic!() };
        kept().lock().unwrap().clear();
        match idem_begin(&dir, "t", "k3", "POST", "/v1/x", b"{}") {
            Idem::Replay(StatusCode::CONFLICT, b) => assert_eq!(b["error"]["code"], "outcome_unknown"),
            _ => panic!("a request running at the stop is never run again"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
