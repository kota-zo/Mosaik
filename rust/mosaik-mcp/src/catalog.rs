//! The engine's methods as a tree of topics (catalog.json, made by tools/gen-catalog.py), walked
//! a branch at a time: the agent loads the topics, then one topic's methods, then one method's
//! detail, never the whole catalog.

use std::sync::OnceLock;

use serde_json::{Value, json};

static RAW: &str = include_str!("../catalog.json");

fn catalog() -> &'static Value {
    static C: OnceLock<Value> = OnceLock::new();
    C.get_or_init(|| {
        let mut c: Value = serde_json::from_str(RAW).expect("catalog.json");
        // The engine's docs speak of the app's plans; here only mosaik-mcp's count (plans.rs).
        for m in c["methods"].as_object_mut().into_iter().flat_map(|o| o.values_mut()) {
            if let Some(doc) = m["doc"].as_str() {
                m["doc"] = json!(mcp_doc(doc));
            }
            if let Some(o) = m.as_object_mut() {
                o.remove("plan");
            }
        }
        c
    })
}

/// An engine doc without the app's plans (Plus, Premium, Extra Privacy): the asides naming them
/// are taken out, and the sentences about them dropped.
fn mcp_doc(doc: &str) -> String {
    let mut d = doc.to_string();
    for aside in [" (Plus/Premium)", " (Plus or Premium)", " (Premium)", " (Plus)", " (Extra Privacy)", ", or without Plus", " or without Plus", ", with Premium,"] {
        d = d.replace(aside, "");
    }
    // Sentences: split after ". " outside brackets.
    let mut out: Vec<&str> = vec![];
    let (mut depth, mut start) = (0i32, 0usize);
    for (i, c) in d.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '.' if depth <= 0 && d[i + 1..].starts_with(' ') && !d[..i].ends_with("e.g") && !d[..i].ends_with("i.e") => {
                out.push(&d[start..=i]);
                start = i + 2;
            }
            _ => {}
        }
    }
    if start < d.len() {
        out.push(&d[start..]);
    }
    let app_plan = |s: &str| s.split(|c: char| !c.is_alphanumeric()).any(|w| w == "Plus" || w == "Premium") || s.contains("Extra Privacy");
    out.into_iter().map(str::trim).filter(|s| !s.is_empty() && !app_plan(s)).collect::<Vec<_>>().join(" ")
}

pub fn method(name: &str) -> Option<&'static Value> {
    catalog()["methods"].get(name)
}

/// Whether agents may call it here (a few would break this computer's data; the app's own
/// plans and internals, and the networks not in this version, aren't in mosaik-mcp).
pub fn allowed(name: &str) -> bool {
    method(name).is_some_and(|m| m["blocked"] != true) && shown(name)
}

/// Whether mosaik-mcp offers the method (plans.rs).
fn shown(name: &str) -> bool {
    crate::plans::method_need(name, &Value::Null) != crate::plans::Need::Hidden
}

/// Whether a topic holds something here ("sms", "snapchat" and "tiktok" only with --experimental).
fn topic_shown(t: &str) -> bool {
    catalog()["methods"].as_object().into_iter().flatten().any(|(n, m)| {
        m["blocked"] != true && shown(n) && m["topic"].as_str().is_some_and(|mt| mt.strip_prefix(t).is_some_and(|r| r.is_empty() || r.starts_with('/')))
    })
}

fn first_sentence(doc: &str) -> String {
    // The first ". " outside brackets, and not an abbreviation ("e.g. ", "i.e. ").
    let mut depth = 0i32;
    let mut end = doc.len();
    for (i, c) in doc.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '.' if depth <= 0 && doc[i + 1..].starts_with(' ') && !doc[..i].ends_with("e.g") && !doc[..i].ends_with("i.e") => {
                end = i + 1;
                break;
            }
            _ => {}
        }
    }
    let s = &doc[..end];
    if s.chars().count() > 140 { format!("{}…", s.chars().take(140).collect::<String>()) } else { s.to_string() }
}

fn signature(name: &str, m: &Value) -> String {
    let args: Vec<String> = m["args"].as_array().into_iter().flatten().map(|a| format!("{}: {}", a[0].as_str().unwrap_or(""), a[1].as_str().unwrap_or(""))).collect();
    format!("{name}({})", args.join(", "))
}

fn methods_of(topic: &str) -> Vec<(&'static str, &'static Value)> {
    catalog()["methods"].as_object().into_iter().flatten().filter(|(n, m)| m["topic"] == topic && m["blocked"] != true && shown(n)).map(|(n, m)| (n.as_str(), m)).collect()
}

/// `path`: "" (the topics), a topic ("chats", "instagram", "instagram/posts"), or a method's name.
/// `query`: words to find in method names and docs, anywhere.
pub fn explore(path: &str, query: &str) -> Value {
    let c = catalog();
    let topics = c["topics"].as_object().unwrap();
    let path = path.trim().trim_matches('/');
    if !query.trim().is_empty() {
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();
        let hits: Vec<Value> = c["methods"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(n, m)| {
                let hay = format!("{n} {} {}", m["doc"].as_str().unwrap_or(""), m["topic"].as_str().unwrap_or("")).to_lowercase().replace('_', " ");
                m["blocked"] != true && shown(n) && words.iter().all(|w| hay.contains(w.as_str()))
            })
            .take(25)
            .map(|(n, m)| json!({ "method": signature(n, m), "topic": m["topic"], "does": first_sentence(m["doc"].as_str().unwrap_or("")), "plan": crate::plans::method_label(n) }))
            .collect();
        return json!({ "query": query, "found": hits, "next": "explore(path=<method name>) for its detail" });
    }
    if path.is_empty() {
        // The app's own internals last: rarely what an agent wants.
        let mut ordered: Vec<(&String, &Value)> = topics.iter().collect();
        ordered.sort_by_key(|(t, _)| *t == "app");
        let list: Vec<Value> = ordered
            .into_iter()
            .filter(|(t, _)| !t.contains('/') && topic_shown(t))
            .map(|(t, v)| {
                let n = c["methods"].as_object().unwrap().iter().filter(|(name, m)| m["blocked"] != true && shown(name) && m["topic"].as_str().is_some_and(|mt| mt == t || mt.starts_with(&format!("{t}/")))).count();
                json!({ "topic": t, "title": v["title"], "holds": v["summary"], "methods": n })
            })
            .collect();
        return json!({
            "topics": list,
            "next": "explore(path=<topic>) lists its methods; explore(query=\"words\") searches every topic. The everyday ones also have their own tools (list_chats, read_messages, send_message…).",
        });
    }
    if let Some(t) = topics.get(path).filter(|_| topic_shown(path)) {
        let subtopics: Vec<Value> = topics
            .iter()
            .filter(|(k, _)| k.starts_with(&format!("{path}/")))
            .map(|(k, v)| json!({ "topic": k, "title": v["title"], "holds": v["summary"], "methods": methods_of(k).len() }))
            .collect();
        let methods: Vec<Value> = methods_of(path).into_iter().map(|(n, m)| json!({ "method": signature(n, m), "does": first_sentence(m["doc"].as_str().unwrap_or("")), "plan": crate::plans::method_label(n) })).collect();
        let mut out = json!({ "topic": path, "title": t["title"], "holds": t["summary"], "next": "explore(path=<method name>) for the full detail; call it with mosaik_call, or api() in run_script" });
        if !subtopics.is_empty() {
            out["subtopics"] = json!(subtopics);
        }
        if !methods.is_empty() {
            out["methods"] = json!(methods);
        }
        return out;
    }
    if let Some(m) = method(path).filter(|_| shown(path)) {
        let args: serde_json::Map<String, Value> = m["args"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|a| {
                let (n, t) = (a[0].as_str().unwrap_or(""), a[1].as_str().unwrap_or(""));
                let example = match t {
                    "boolean" => json!(true),
                    "integer" | "number" => json!(0),
                    _ if n.ends_with("_json") => json!("<JSON text>"),
                    _ => json!(format!("<{n}>")),
                };
                (n.to_string(), example)
            })
            .collect();
        let mut out = json!({
            "method": signature(path, m),
            "topic": m["topic"],
            "doc": m["doc"],
            "returns": m["returns"],
            "conventions": "room_id = a chat_id; event_id = a message id; login_id = an account id from get_status (\"\" = the default account); times in ms since 1970. Every argument is required (\"\", 0 or false for none).",
            "call": { "tool": "mosaik_call", "arguments": { "method": path, "args": args } },
            "script": format!("api(\"{path}\", #{{ {} }})", m["args"].as_array().into_iter().flatten().map(|a| format!("{}: …", script_key(a[0].as_str().unwrap_or("")))).collect::<Vec<_>>().join(", ")),
        });
        if let Some(p) = crate::plans::method_label(path) {
            out["plan"] = json!(format!("{p} (get_status shows this install's plan)"));
        }
        if m["blocked"] == true {
            out["blocked"] = json!("reserved to the Mosaik apps: agents can't call it");
        }
        return out;
    }
    // A misspelt name: the nearest ones.
    let near = explore("", &path.replace(['_', '/'], " "));
    json!({ "error": format!("no topic or method {path:?}"), "maybe": near["found"], "next": "explore() for the topics" })
}

/// An argument's name as a script writes it: quoted when the script language keeps that word.
fn script_key(name: &str) -> String {
    const KEPT: [&str; 6] = ["private", "public", "thread", "until", "default", "with"];
    if KEPT.contains(&name) { format!("\"{name}\"") } else { name.to_string() }
}

#[cfg(test)]
mod app_plans {
    /// No method mosaik-mcp shows speaks of the app's plans (only MCP Pro and MCP Agent count here).
    #[test]
    fn docs_name_no_app_plan() {
        crate::plans::set_experimental(false);
        for (n, m) in super::catalog()["methods"].as_object().unwrap() {
            if !super::shown(n) || m["blocked"] == true {
                continue;
            }
            let doc = m["doc"].as_str().unwrap_or("");
            let words: Vec<&str> = doc.split(|c: char| !c.is_alphanumeric()).collect();
            assert!(!words.contains(&"Plus") && !words.contains(&"Premium") && !doc.contains("Extra Privacy"), "{n}: {doc}");
        }
        assert_eq!(super::mcp_doc("Changes ghost mode: JSON {read} (Plus/Premium)."), "Changes ghost mode: JSON {read}.");
        assert_eq!(super::mcp_doc("Premium only, checked here."), "");
    }
}
