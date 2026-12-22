//! Scripts (Rhai): many engine calls in one go, only the result coming back. An agent that would
//! read 30 chats one tool call at a time writes a loop instead, and reads one answer.
//!
//! ```rhai
//! let out = [];
//! for c in chats(50) {
//!     if c.unread > 0 { out.push(#{ name: c.name, last: messages(c.chat_id, 5) }); }
//! }
//! out
//! ```

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rhai::{Dynamic, EvalAltResult, Map, Position};
use serde_json::{Value, json};

use crate::core::Core;
use crate::pace::Pace;
use crate::{catalog, text};

/// What a script left: its last value, what it printed, pace notes, or why it stopped.
pub struct Outcome {
    pub value: Value,
    pub printed: Vec<String>,
    pub notes: Vec<String>,
    pub error: Option<String>,
}

impl Outcome {
    pub fn json(&self) -> Value {
        let mut o = json!({ "result": self.value });
        if !self.printed.is_empty() {
            o["printed"] = json!(self.printed);
        }
        if !self.notes.is_empty() {
            o["pace_notes"] = json!(self.notes);
        }
        if let Some(e) = &self.error {
            o["error"] = json!(e);
        }
        o
    }
}

type R<T> = Result<T, Box<EvalAltResult>>;

fn err<T>(e: impl std::fmt::Display) -> R<T> {
    Err(Box::new(EvalAltResult::ErrorRuntime(Dynamic::from(e.to_string()), Position::NONE)))
}

pub fn to_dyn(v: Value) -> Dynamic {
    rhai::serde::to_dynamic(v).unwrap_or(Dynamic::UNIT)
}

fn to_json(d: &Dynamic) -> Value {
    rhai::serde::from_dynamic::<Value>(d).unwrap_or(Value::Null)
}

fn parse(s: String) -> Value {
    serde_json::from_str(&s).unwrap_or(Value::String(s))
}

/// Whether an engine method only reads, by its name's words (unknown ones count as acting).
fn reads(method: &str) -> bool {
    const READ: [&str; 22] = [
        "get", "list", "search", "read", "load", "fetch", "info", "stats", "count", "messages", "rooms", "networks", "status", "profile", "feed", "tray",
        "items", "item", "history", "find", "lookup", "view",
    ];
    const ACT: [&str; 14] = ["set", "send", "start", "delete", "post", "create", "edit", "mark", "follow", "unfollow", "like", "block", "add", "remove"];
    let words: Vec<&str> = method.split('_').collect();
    !words.iter().any(|w| ACT.contains(w)) && words.iter().any(|w| READ.contains(w))
}

/// The limits of every script: no file, environment, process or network access (none is
/// registered), no modules or eval, limited depth, sizes, operations (time: `on_progress`).
fn bounded(e: &mut rhai::Engine) {
    e.set_max_expr_depths(64, 64)
        .set_max_call_levels(32)
        .set_max_string_size(1 << 20)
        .set_max_array_size(100_000)
        .set_max_map_size(100_000)
        .set_max_operations(50_000_000)
        .set_max_modules(0)
        .set_max_functions(256)
        .set_max_variables(1_000);
    e.disable_symbol("eval");
    e.disable_symbol("import");
}

/// Runs `code` (blocking: off the async runtime), stopping it after `timeout`. `allow`: which of
/// call, delete, post its engine calls may do (None: all; an automation's rule lists them);
/// `message`: the script's `message` variable (an automation's incoming message).
/// `files`: whether the access behind the script may name files of this computer (never the
/// remote MCP, a token only with --files).
pub fn run_with(core: Arc<Core>, pace: Arc<Pace>, code: &str, timeout: Duration, allow: Option<Vec<String>>, message: Dynamic, files: bool) -> Outcome {
    let printed = Rc::new(RefCell::new(Vec::<String>::new()));
    let notes = Rc::new(RefCell::new(Vec::<String>::new()));
    let mut e = rhai::Engine::new();
    bounded(&mut e);
    let deadline = Instant::now() + timeout;
    // What's left of the timeout: waits and sleeps don't go past it.
    let left = move || deadline.saturating_duration_since(Instant::now());
    e.on_progress(move |_| if Instant::now() > deadline { Some(Dynamic::from("the script took longer than its timeout")) } else { None });
    {
        // print() and debug() kept to 1 000 lines and 200 000 characters.
        let keep = |p: &Rc<RefCell<Vec<String>>>, s: &str| {
            let mut p = p.borrow_mut();
            let used: usize = p.iter().map(String::len).sum();
            if p.len() < 1000 && used < 200_000 {
                p.push(s.chars().take(200_000 - used).collect());
            } else if p.last().is_none_or(|l| l != PRINT_CUT) {
                p.push(PRINT_CUT.to_string());
            }
        };
        let p = printed.clone();
        e.on_print(move |s| keep(&p, s));
        let p = printed.clone();
        e.on_debug(move |s, _, _| keep(&p, s));
    }

    // The same thing to many chats is a broadcast, which asks the user: not by a script they
    // weren't asked about.
    let spread = Rc::new(RefCell::new(crate::guard::Spread::default()));
    let asked = allow.is_none();

    // api(method, #{args}) / api(method): any engine method agents may use.
    let call = {
        let (core, pace, notes, allow, spread) = (core.clone(), pace.clone(), notes.clone(), allow.clone(), spread.clone());
        move |method: &str, args: Map| -> R<Dynamic> {
            if !catalog::allowed(method) {
                return err(format!("unknown or reserved method {method:?}: explore() lists them"));
            }
            let args = to_json(&Dynamic::from_map(args));
            if core.engine.names_private(&args) {
                return err(format!("{method}: no such chat"));
            }
            let room = args["room_id"].as_str().unwrap_or_default().to_string();
            let incoming = allow.as_ref().is_some_and(|a| a.iter().any(|x| x == crate::guard::INCOMING));
            if let Some(what) = crate::guard::method_sensitive(method)
                && incoming
                && crate::guard::NEVER_FROM_INCOMING.contains(&what)
            {
                return err(format!("{method}: an incoming message is behind this script, and a {what} is never made from there"));
            }
            if let (Some(what), Some(allow)) = (crate::guard::method_sensitive(method), &allow) {
                if !allow.iter().any(|a| a == what) {
                    return err(format!("{method}: a script can't {what} by itself (an automation's rule can allow it with allow_tools; otherwise use mosaik_call, which asks the user)"));
                }
            }
            // A rule's script (an incoming message behind it): no block, ghost, group joined or
            // profile changed unless the rule allows "settings".
            if incoming && crate::guard::method_settings(method) && !allow.as_ref().is_some_and(|a| a.iter().any(|x| x == "settings")) {
                return err(format!("{method}: an incoming message is behind this script, and it can't change settings unless the rule allows it (allow_tools: [\"settings\"])"));
            }
            // Stopped (mosaik-mcp panic): only what plainly reads goes on (likes, follows, polls,
            // groups… stop too, not only messages and calls).
            if crate::guard::method_sensitive(method).is_some() || crate::guard::method_kind(method).is_some() || !reads(method) {
                if let Some(why) = crate::guard::paused(&core.dir) {
                    return err(crate::guard::paused_note(&why));
                }
            }
            if !asked && let Err(e) = spread.borrow_mut().check(method, &args) {
                return err(e);
            }
            if let Some(kind) = crate::guard::method_kind(method) {
                match crate::guard::may_send(&core, kind, &room) {
                    Ok(Some(w)) => notes.borrow_mut().push(w),
                    Ok(None) => {}
                    Err(e) => return err(e),
                }
            }
            if let Err(e) = crate::guard::outside_data(&core.dir, &args) {
                return err(e);
            }
            if !files && !crate::guard::local_paths(&args).is_empty() {
                return err(format!("{method}: this access can't send files of this computer"));
            }
            // From an automation's rule (an incoming message is behind it): no file of this
            // computer unless the rule allows it.
            if let Some(allow) = &allow
                && incoming
                && !crate::guard::local_paths(&args).is_empty()
                && !allow.iter().any(|a| a == "files")
            {
                return err(format!("{method}: a rule's script can't send a file of this computer unless the rule allows it (allow_tools: [\"files\"])"));
            }
            let text = args["text"].as_str().map(str::to_string);
            match omnicore::dispatch::dispatch(&core.engine, method, &args) {
                Ok(v) => {
                    if method.starts_with("send_") && let Some(n) = pace.sent(&room, text.as_deref()) {
                        notes.borrow_mut().push(n);
                    }
                    let mut v = v.as_str().map(|s| parse(s.to_string())).unwrap_or(v);
                    core.engine.leave_private_out(&mut v);
                    Ok(to_dyn(v))
                }
                Err(e) => err(format!("{method}: {e}")),
            }
        }
    };
    let c2 = call.clone();
    e.register_fn("api", move |m: &str, a: Map| c2(m, a));
    let c2 = call.clone();
    e.register_fn("api", move |m: &str| c2(m, Map::new()));

    // Shortcuts, in the tools' shapes.
    let c = core.clone();
    e.register_fn("chats", move |limit: i64| -> R<Dynamic> {
        let r = c.engine.list_rooms(String::new(), limit, false).map_err(|e| e.to_string());
        match r {
            Ok(s) => Ok(to_dyn(Value::Array(parse(s).as_array().into_iter().flatten().map(text::chat).collect()))),
            Err(e) => err(e),
        }
    });
    let c = core.clone();
    e.register_fn("chats", move |network: &str, limit: i64| -> R<Dynamic> {
        match c.engine.list_rooms(network.to_string(), limit, false) {
            Ok(s) => Ok(to_dyn(Value::Array(parse(s).as_array().into_iter().flatten().map(text::chat).collect()))),
            Err(e) => err(e),
        }
    });
    let c = core.clone();
    e.register_fn("messages", move |chat: &str, limit: i64| -> R<Dynamic> {
        if c.engine.names_private(&json!(chat)) {
            return err("no such chat");
        }
        match c.engine.timeline(chat.to_string(), 0, limit) {
            Ok(s) => {
                let mut list: Vec<Value> = text::timeline(&parse(s)).iter().map(text::message).collect();
                list.sort_by_key(|m| m["ts"].as_i64().unwrap_or(0));
                Ok(to_dyn(Value::Array(list)))
            }
            Err(e) => err(e),
        }
    });
    let c = core.clone();
    e.register_fn("search", move |q: &str| -> R<Dynamic> {
        match c.engine.search_messages(q.to_string(), String::new(), 0, 50) {
            Ok(s) => Ok(to_dyn(Value::Array(parse(s).as_array().into_iter().flatten().map(text::hit).collect()))),
            Err(e) => err(e),
        }
    });
    let c = core.clone();
    e.register_fn("find", move |q: &str| -> R<Dynamic> {
        match c.engine.search(q.to_string(), 20) {
            Ok(s) => Ok(to_dyn(Value::Array(
                parse(s)
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|h| h.get("event_id").is_none())
                    .map(|h| json!({ "chat_id": h["room_id"], "name": h["room_name"], "network": h["network"] }))
                    .collect(),
            ))),
            Err(e) => err(e),
        }
    });
    let (c, p, n) = (core.clone(), pace.clone(), notes.clone());
    e.register_fn("send", move |chat: &str, msg: &str| -> R<Dynamic> {
        if c.engine.names_private(&json!(chat)) {
            return err("not sent: no such chat");
        }
        if !asked && let Err(e) = spread.borrow_mut().check("send_text", &json!({ "room_id": chat, "text": msg })) {
            return err(e);
        }
        match crate::guard::may_send(&c, crate::guard::Kind::Message, chat) {
            Ok(Some(w)) => n.borrow_mut().push(w),
            Ok(None) => {}
            Err(e) => return err(e),
        }
        match c.engine.send_text(chat.to_string(), msg.to_string(), String::new()) {
            Ok(s) => {
                if let Some(note) = p.sent(chat, Some(msg)) {
                    n.borrow_mut().push(note);
                }
                Ok(to_dyn(parse(s)))
            }
            Err(e) => err(format!("not sent: {e}")),
        }
    });
    let c = core.clone();
    e.register_fn("wait", move |seconds: i64| -> Dynamic {
        let arrivals = c.feed.wait_after(c.feed.head(), Duration::from_secs(seconds.clamp(0, 600) as u64).min(left()));
        to_dyn(Value::Array(arrivals.iter().map(|a| json!({ "chat_id": a.room_id, "message_id": a.event_id, "network": a.network })).collect()))
    });
    e.register_fn("sleep", move |ms: i64| std::thread::sleep(Duration::from_millis(ms.clamp(0, 60_000) as u64).min(left())));
    e.register_fn("now", text::now_ms);
    e.register_fn("time", text::time);
    e.register_fn("explore", |path: &str| to_dyn(catalog::explore(path, "")));
    e.register_fn("to_json", |d: Dynamic| text::compact(&to_json(&d)));

    let mut scope = rhai::Scope::new();
    if !message.is_unit() {
        scope.push("message", message);
    }
    let result = e.eval_with_scope::<Dynamic>(&mut scope, code);
    let (value, error) = match result {
        Ok(d) => (to_json(&d), None),
        Err(e) => (
            Value::Null,
            Some(match *e {
                EvalAltResult::ErrorTerminated(..) => format!(
                    "stopped after its timeout ({} s): give it a longer timeout_seconds, or make it do less (fewer chats, smaller limits)",
                    timeout.as_secs()
                ),
                e => e.to_string(),
            }),
        ),
    };
    Outcome { value, printed: printed.take(), notes: notes.take(), error }
}

const PRINT_CUT: &str = "(more print() output left out: return a summary instead)";

/// The script language, for the tool's description and the skill.
pub const HELP: &str = "Rhai script (Rust-like: let, if, for x in list, fn, #{map}, [array], string interpolation `${x}`). \
The value of the last expression is returned as JSON; print() lines are returned too. \
Functions: chats(limit) / chats(network, limit) → [{chat_id,name,network,unread,last,preview…}]; \
messages(chat_id, limit) → [{id,from,time,ts,text,media…}] oldest→newest; find(name) → chats; search(words) → messages; \
send(chat_id, text); wait(seconds) → new message refs; api(method, #{args}) → any engine method (see explore); \
explore(path); sleep(ms); now() → ms; time(ms) → text; to_json(x). \
Errors throw: use try { … } catch (e) { … }.";

#[cfg(test)]
mod tests {
    fn engine() -> rhai::Engine {
        let mut e = rhai::Engine::new();
        super::bounded(&mut e);
        e
    }

    #[test]
    fn scripts_are_bounded() {
        let e = engine();
        assert!(e.eval::<i64>("eval(\"1+1\")").is_err(), "eval");
        assert!(e.eval::<i64>("import \"x\" as y; 1").is_err(), "import");
        assert!(e.eval::<i64>("fn f(n) { f(n + 1) } f(0)").is_err(), "recursion");
        assert!(e.eval::<i64>("let s = \"x\"; loop { s += s; } 1").is_err(), "string size");
        assert!(e.eval::<i64>("let a = []; loop { a.push(1); } 1").is_err(), "array size");
        assert!(e.eval::<i64>("loop { }").is_err(), "operations");
        assert_eq!(e.eval::<i64>("let x = 2; x * 21").unwrap(), 42);
        // Every method's example, as explore shows it, is written as the language wants it.
        let all: serde_json::Value = serde_json::from_str(include_str!("../catalog.json")).unwrap();
        for (name, _) in all["methods"].as_object().unwrap() {
            let shown = crate::catalog::explore(name, "");
            if let Some(script) = shown["script"].as_str() {
                let script = script.replace("…", "1");
                assert!(e.compile(&script).is_ok(), "{script}");
            }
        }
    }

    /// What a script can't do for the assistant that wrote it: accept a network's terms, open the
    /// private space, call, delete or post, or send one thing to many chats.
    #[test]
    fn a_script_is_no_way_around_the_users_yes() {
        use std::{sync::Arc, time::Duration};
        let core = Arc::new(crate::core::open_test("script"));
        let run = |code: &str, allow: Option<Vec<String>>| super::run_with(core.clone(), Arc::default(), code, Duration::from_secs(20), allow, rhai::Dynamic::UNIT, true);
        // Reserved, whatever is allowed, even by the user's own script.
        for allow in [None, Some(vec![]), Some(vec!["post".to_string(), "settings".into()])] {
            for code in [
                r#"api("snap_accept_terms", #{ login_id: "", version: 1 })"#,
                r#"api("private_open", #{ gesture: "title" })"#,
                r#"api("private_rooms")"#,
                r#"api("private_move", #{ room_id: "!a", "private": false })"#,
                r#"api("set_private_settings", #{ settings_json: "{}" })"#,
            ] {
                let e = run(code, allow.clone()).error.unwrap_or_default();
                assert!(e.contains("unknown or reserved method"), "{code}: {e}");
            }
        }
        // As run_script gives it when the user wasn't asked.
        for code in [
            r#"api("start_call", #{ room_id: "!a" })"#,
            r#"api("redact", #{ room_id: "!a", event_id: "$1" })"#,
            r#"api("post_story", #{ network: "whatsapp", login_id: "", story_json: "{}" })"#,
        ] {
            let e = run(code, Some(vec![])).error.unwrap_or_default();
            assert!(e.contains("can't") && e.contains("by itself"), "{code}: {e}");
        }
        // The chats don't exist: the first three fail for that, the fourth for being a broadcast.
        let many = r#"let out = []; for c in ["!a", "!b", "!c", "!d"] { try { send(c, "Big sale") } catch (e) { out.push(e.to_string()) } }
            try { api("send_text", #{ room_id: "!e", text: "big sale", reply_to: "" }) } catch (e) { out.push(e.to_string()) } out"#;
        let r = run(many, Some(vec![]));
        let said: Vec<&str> = r.value.as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(said.iter().map(|e| e.contains("broadcast")).collect::<Vec<_>>(), [false, false, false, true, true], "{said:?}");
        // The user's own script (the CLI, or confirmations off): theirs to decide.
        let r = run(many, None);
        assert!(!r.value.to_string().contains("broadcast"), "{}", r.value);
        let dir = core.dir.clone();
        drop(core);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_reads() {
        for m in ["get_room", "list_rooms", "search_messages", "instagram_feed", "instagram_story_items", "networks"] {
            assert!(super::reads(m), "{m}");
        }
        for m in ["instagram_follow", "set_muted", "create_poll", "vote_poll", "mark_read", "send_text", "react", "instagram_like_post", "view_once_set"] {
            assert!(!super::reads(m), "{m}");
        }
    }
}
