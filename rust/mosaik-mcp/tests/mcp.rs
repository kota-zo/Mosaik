//! The server as an AI client sees it: the binary started on stdio with an empty data folder,
//! spoken to in JSON-RPC. No account and no network needed (nothing is signed in).

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde_json::{Value, json};

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    id: u64,
}

fn data_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mosaik-mcp-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

impl Client {
    fn start(dir: &PathBuf) -> Client {
        Client::start_with(dir, json!({}))
    }

    /// The client declaring these capabilities (e.g. elicitation: it can ask the user).
    fn start_with(dir: &PathBuf, capabilities: Value) -> Client {
        Client::start_in(dir, capabilities, "en")
    }

    /// In a language: what the user is asked comes in it (the system's, here MOSAIK_MCP_LANG).
    fn start_in(dir: &PathBuf, capabilities: Value, lang: &str) -> Client {
        Client::start_args(dir, capabilities, lang, &[])
    }

    fn start_args(dir: &PathBuf, capabilities: Value, lang: &str, args: &[&str]) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_mosaik-mcp"))
            .arg("--data-dir")
            .arg(dir)
            .args(args)
            .env("MOSAIK_MCP_NO_KEYRING", "1")
            .env("MOSAIK_MCP_LANG", lang)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start mosaik-mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut c = Client { child, stdin, stdout, id: 0 };
        let init = c.rpc("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": capabilities, "clientInfo": { "name": "test", "version": "0" } }));
        assert_eq!(init["result"]["serverInfo"]["name"], "mosaik");
        assert!(init["result"]["instructions"].as_str().unwrap().contains("get_status"));
        c.notify("notifications/initialized");
        c
    }

    fn send(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").unwrap();
        self.stdin.flush().unwrap();
    }

    fn notify(&mut self, method: &str) {
        self.send(json!({ "jsonrpc": "2.0", "method": method }));
    }

    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let id = self.id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let mut line = String::new();
            assert!(self.stdout.read_line(&mut line).unwrap() > 0, "server closed stdout");
            let v: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON on stdout ({e}): {line}"));
            if v["id"] == id {
                return v;
            }
        }
    }

    /// (text of the result, isError)
    fn tool(&mut self, name: &str, args: Value) -> (String, bool) {
        let r = self.rpc("tools/call", json!({ "name": name, "arguments": args }));
        let res = &r["result"];
        let text = res["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n");
        (text, res["isError"] == true)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn tools_skill_catalog_scripts_and_plans() {
    let dir = data_dir("main");
    let mut c = Client::start(&dir);

    let tools = c.rpc("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for t in ["get_status", "list_chats", "read_messages", "send_message", "explore", "mosaik_call", "run_script", "login_start", "wait_for_messages", "automations", "broadcast", "call", "voice", "voice_message", "view_media", "manage_message", "manage_chat", "polls", "stories"] {
        assert!(names.contains(&t), "missing tool {t}");
    }
    // The grid of the plans (omnicore's MCP_TOOLS) names exactly the tools the server has.
    let mut served: Vec<&str> = names.clone();
    let mut grid: Vec<&str> = omnicore::MCP_TOOLS.iter().map(|t| t.0).collect();
    served.sort_unstable();
    grid.sort_unstable();
    assert_eq!(served, grid, "the 31 tools of the grid and the server's tools differ");
    // Every tool says what it does and takes an object.
    for t in tools["result"]["tools"].as_array().unwrap() {
        assert!(t["description"].as_str().unwrap().len() > 30, "{} needs a description", t["name"]);
        assert_eq!(t["inputSchema"]["type"], "object");
    }

    // The skill, as resources.
    let res = c.rpc("resources/list", json!({}));
    let uris: Vec<&str> = res["result"]["resources"].as_array().unwrap().iter().map(|r| r["uri"].as_str().unwrap()).collect();
    assert!(uris.contains(&"skill://mosaik/SKILL.md"));
    let skill = c.rpc("resources/read", json!({ "uri": "skill://mosaik/SKILL.md" }));
    assert!(skill["result"]["contents"][0]["text"].as_str().unwrap().contains("Notice to AI agents"));

    // Status: no account, the plan, the pace.
    let (s, err) = c.tool("get_status", json!({}));
    assert!(!err);
    let s: Value = serde_json::from_str(&s).unwrap();
    assert_eq!(s["mosaik_plan"]["plan"], "Free");
    assert_eq!(s["mosaik_plan"]["discovery_pack"]["trial_sends_left"], "15/15");
    assert!(s["mosaik_plan"]["discovery_pack"]["trial_calls_left"].as_str().unwrap().starts_with("3/3"));
    assert!(s["mosaik_plan"]["discovery_pack"]["trial_runs_left"].as_str().unwrap().starts_with("10/10"));
    // The 6 networks of this version, not the experimental ones.
    let offered: Vec<&str> = s["not_connected"].as_array().unwrap().iter().map(|n| n["network"].as_str().unwrap()).collect();
    for n in ["snapchat", "tiktok", "linkedin", "slack", "rcs", "sms"] {
        assert!(!offered.contains(&n), "{n} is experimental: {offered:?}");
    }
    assert!(s["pace"].as_str().unwrap().contains("per minute"));
    assert!(s["not_connected"].as_array().unwrap().iter().any(|n| n["network"] == "whatsapp"));

    // The tree: topics, a topic, a method, a search, a typo.
    let (t, _) = c.tool("explore", json!({}));
    assert!(t.contains("\"topic\":\"chats\""));
    let (t, _) = c.tool("explore", json!({ "path": "instagram" }));
    assert!(t.contains("instagram/posts"));
    let (t, _) = c.tool("explore", json!({ "path": "set_muted" }));
    assert!(t.contains("set_muted(room_id: string, until: integer)"));
    let (t, _) = c.tool("explore", json!({ "path": "schedule_message" }));
    assert!(t.contains("MCP Pro") && !t.contains("Plus"), "paid methods say their MCP plan: {t}");
    let (t, _) = c.tool("explore", json!({ "path": "set_chat_lock" }));
    assert!(t.contains("no topic or method"), "the app's own features aren't offered: {t}");
    let (t, _) = c.tool("explore", json!({ "query": "poll vote" }));
    assert!(t.contains("vote_poll"));
    let (t, _) = c.tool("explore", json!({ "path": "set_mutd" }));
    assert!(t.contains("no topic or method"));

    // Engine calls: allowed, reserved, wrong arguments.
    let (t, err) = c.tool("mosaik_call", json!({ "method": "network_capabilities", "args": { "network": "signal" } }));
    assert!(!err && t.contains("send_text"), "{t}");
    let (t, err) = c.tool("mosaik_call", json!({ "method": "seed_demo" }));
    assert!(err && t.contains("not a method agents can call"));
    let (t, err) = c.tool("mosaik_call", json!({ "method": "set_muted", "args": {} }));
    assert!(err && t.contains("Expected: set_muted("), "{t}");

    // Paid features: refused on Free with the MCP plan they need, never an app plan.
    let r = c.rpc("tools/call", json!({ "name": "mosaik_call", "arguments": { "method": "set_ghost", "args": { "settings_json": "{\"read\":true}" } } }));
    let t = text(&r["result"]);
    assert!(r["result"]["isError"] == true && t.contains("MCP Pro") && t.contains("never work around it"), "{t}");
    assert!(!t.contains("Plus") && !t.contains("Premium"), "{t}");
    assert_eq!(r["result"]["structuredContent"]["error"], "mcp_plan_required");
    assert_eq!(r["result"]["structuredContent"]["required_plan"], "MCP Pro");
    // Whether a trial is left is said by the plan list, never promised by a refusal.
    assert!(r["result"]["structuredContent"]["free_trial_days"].is_null());
    assert!(r["result"]["structuredContent"]["checkout_url"].is_null(), "a refusal opens no payment page");
    assert_eq!(r["result"]["structuredContent"]["upgrade"]["command"], "mosaik-mcp upgrade");
    let (t, _) = c.tool("mosaik_call", json!({ "method": "premium_status" }));
    assert!(!t.contains("\"key\""), "the licence key never reaches the agent");

    // A suggestion of a paid plan comes once.
    let (t, _) = c.tool("mosaik_call", json!({ "method": "statuses" }));
    assert!(t.contains("mosaik_tip"));
    let (t, _) = c.tool("mosaik_call", json!({ "method": "statuses" }));
    assert!(!t.contains("mosaik_tip"));

    // Scripts, rules that run and broadcasts: MCP Agent, refused on Free (no trial for them).
    let r = c.rpc("tools/call", json!({ "name": "run_script", "arguments": { "code": "chats(5)" } }));
    assert_eq!(r["result"]["structuredContent"]["required_plan"], "MCP Agent", "{r}");
    let rule = json!({ "action": "set", "name": "reels", "rule": { "networks": ["instagram"], "shared": "reel", "queue": true } });
    let r = c.rpc("tools/call", json!({ "name": "automations", "arguments": rule }));
    let sc = &r["result"]["structuredContent"];
    assert_eq!(sc["error"], "mcp_plan_required", "{r}");
    assert_eq!(sc["required_plan"], "MCP Agent");
    assert_eq!(sc["current_plan"], "Free");
    assert!(!text(&r["result"]).contains("Premium"));
    // Templates, lists and the queue stay open.
    let (t, err) = c.tool("automations", json!({ "action": "list" }));
    assert!(!err && t.contains("\"rules\""), "{t}");
    let (t, err) = c.tool("automations", json!({ "action": "queue" }));
    assert!(!err && t.contains("\"items\": []"), "{t}");
    let r = c.rpc("tools/call", json!({ "name": "broadcast", "arguments": { "chat_ids": ["a", "b"], "text": "hi" } }));
    assert_eq!(r["result"]["structuredContent"]["required_plan"], "MCP Agent", "{r}");

    // A send that fails gives its trial back: still 15.
    let (_, err) = c.tool("send_message", json!({ "chat_id": "nope", "text": "hi" }));
    assert!(err);
    let (t, _) = c.tool("plan", json!({ "action": "status" }));
    assert!(t.contains("15/15"), "{t}");

    // Networks not in this version: refused, as unknown.
    let (t, err) = c.tool("login_start", json!({ "network": "linkedin" }));
    assert!(err && !t.contains("phone_number"), "{t}");

    // Calls: nothing ringing; what speaks here; an unknown call explains itself.
    let (t, err) = c.tool("call", json!({ "action": "list" }));
    assert!(!err && t.contains("\"calls\": []"), "{t}");
    let (t, err) = c.tool("voice", json!({ "action": "status" }));
    assert!(!err && t.contains("local_transcription_runs"), "{t}");
    let (t, err) = c.tool("voice", json!({ "action": "set", "speech_to_text": { "provider": "openai", "base_url": "http://127.0.0.1:9/v1", "api_key": "sk-test-secret" } }));
    assert!(!err && t.contains("\"set\"") && !t.contains("sk-test-secret"), "{t}");
    let (t, err) = c.tool("voice", json!({ "action": "set", "text_to_speech": { "provider": "nope" } }));
    assert!(err, "{t}");
    let (t, err) = c.tool("voice_message", json!({ "action": "listen", "chat_id": "nope", "message_id": "x" }));
    assert!(err, "{t}");
    let (t, err) = c.tool("call", json!({ "action": "say", "call_id": "nope", "audio_path": "/nonexistent.wav" }));
    assert!(err, "{t}");
    let (t, err) = c.tool("call", json!({ "action": "listen", "call_id": "nope" }));
    assert!(err && t.contains("No call"), "{t}");
    let (t, err) = c.tool("call", json!({ "action": "start" }));
    assert!(err && t.contains("chat_id"), "{t}");

    let (t, err) = c.tool("manage_message", json!({ "action": "edit", "chat_id": "x", "message_id": "y" }));
    assert!(err && t.contains("new text"), "{t}");
    let (_, err) = c.tool("view_media", json!({ "chat_id": "x", "message_id": "y" }));
    assert!(err);

    let (t, err) = c.tool("polls", json!({ "action": "create", "chat_id": "x", "question": "q", "answers": ["a"] }));
    assert!(err && t.contains("2 answers"), "{t}");
    let (t, err) = c.tool("stories", json!({ "action": "list" }));
    assert!(!err && t.contains("whatsapp_statuses"), "{t}");
    let (t, err) = c.tool("manage_chat", json!({ "action": "nope", "chat_id": "x" }));
    assert!(err, "{t}");

    // Messages tools on an unknown chat explain themselves.
    let (_, err) = c.tool("read_messages", json!({ "chat_id": "nope" }));
    assert!(err);
    let (t, err) = c.tool("send_message", json!({ "chat_id": "nope", "text": " " }));
    assert!(err && t.contains("Empty text"));

    // Sign-in: WhatsApp starts with the phone number; a bad session explains itself.
    let (t, err) = c.tool("login_start", json!({ "network": "whatsapp" }));
    assert!(!err && t.contains("phone_number"), "{t}");
    let id = t.split("session_id \"").nth(1).unwrap().split('"').next().unwrap().to_string();
    let (t, _) = c.tool("login_status", json!({ "session_id": id, "cancel": true }));
    assert!(t.contains("cancelled"));
    let (_, err) = c.tool("login_continue", json!({ "session_id": "nope", "values": {} }));
    assert!(err);

    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A second server on the same data relays to the first instead of opening the engine twice.
#[test]
fn second_server_relays() {
    let dir = data_dir("relay");
    let mut first = Client::start(&dir);
    let (a, _) = first.tool("explore", json!({ "path": "polls" }));
    let mut second = Client::start(&dir);
    let (s, err) = second.tool("get_status", json!({}));
    assert!(!err && s.contains("mosaik_plan"), "{s}");
    let (b, _) = second.tool("explore", json!({ "path": "polls" }));
    assert_eq!(a, b);
    // A script from the CLI goes through the running server too.
    let out = Command::new(env!("CARGO_BIN_EXE_mosaik-mcp"))
        .args(["--data-dir", dir.to_str().unwrap(), "call", "network_capabilities", "{\"network\":\"telegram\"}"])
        .env("MOSAIK_MCP_NO_KEYRING", "1")
        .env("MOSAIK_MCP_LANG", "en")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).contains("polls"));
    drop(second);
    drop(first);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A tool call during which the server may ask the user (elicitation): `answer` is the user's
/// reply. Returns (the question asked, if any; the tool's result).
fn call_answering(c: &mut Client, name: &str, args: Value, answer: Value) -> (Option<String>, Value) {
    c.id += 1;
    let id = c.id;
    c.send(json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": name, "arguments": args } }));
    let mut asked = None;
    loop {
        let mut line = String::new();
        assert!(c.stdout.read_line(&mut line).unwrap() > 0, "server closed stdout");
        let v: Value = serde_json::from_str(&line).unwrap();
        if v["method"] == "elicitation/create" {
            asked = v["params"]["message"].as_str().map(str::to_string);
            c.send(json!({ "jsonrpc": "2.0", "id": v["id"], "result": answer }));
        } else if v["id"] == id && v.get("method").is_none() {
            return (asked, v["result"].clone());
        }
    }
}

fn text(r: &Value) -> String {
    r["content"].as_array().unwrap().iter().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
}

#[test]
fn the_user_says_yes_first() {
    let dir = data_dir("confirm");
    let mut c = Client::start_with(&dir, json!({ "elicitation": { "form": {} } }));
    let start = json!({ "action": "start", "chat_id": "!nobody:omni.local" });

    // No: nothing done.
    let (asked, r) = call_answering(&mut c, "call", start.clone(), json!({ "action": "decline" }));
    assert!(asked.unwrap().contains("call"));
    assert!(r["isError"] == true && text(&r).contains("said no"), "{r}");

    // Yes: it goes on (and fails further, the chat doesn't exist).
    let (asked, r) = call_answering(&mut c, "call", start.clone(), json!({ "action": "accept", "content": { "confirm": true } }));
    assert!(asked.is_some());
    assert!(!text(&r).contains("said no"), "{r}");

    // A broadcast says how many chats and what.
    let (asked, _) = call_answering(&mut c, "broadcast", json!({ "chat_ids": ["!a", "!b"], "text": "Hello all" }), json!({ "action": "decline" }));
    let q = asked.unwrap();
    assert!(q.contains("2 chats") && q.contains("Hello all"), "{q}");

    // A rule acts later without the user: what it sends away, posts or sends to several chats is
    // asked when it is set.
    let set = |rule: Value| json!({ "action": "set", "name": "x", "rule": rule });
    let (asked, r) = call_answering(&mut c, "automations", set(json!({ "webhook": "https://example.com/in" })), json!({ "action": "decline" }));
    assert!(asked.unwrap().contains("https://example.com/in"));
    assert!(text(&r).contains("said no"), "{r}");
    let (asked, _) = call_answering(&mut c, "automations", set(json!({ "words": ["a"], "script": "1", "allow_tools": ["post"] })), json!({ "action": "decline" }));
    assert!(asked.unwrap().contains("post publicly"));
    let (asked, _) = call_answering(&mut c, "automations", set(json!({ "at": { "time": "09:00" }, "chats": ["!a", "!b"], "reply": "Hello team" })), json!({ "action": "decline" }));
    let q = asked.unwrap();
    assert!(q.contains("2 chats") && q.contains("09:00") && q.contains("Hello team"), "{q}");
    let (asked, _) = call_answering(&mut c, "automations", set(json!({ "queue": true })), json!({ "action": "decline" }));
    assert!(asked.is_none());

    // Their own message in place of the sentence that announces an AI: shown, with what it must say.
    let own = json!({ "action": "configure", "settings": { "defaults": { "announcement": "Garage Martin" } } });
    let (asked, r) = call_answering(&mut c, "call", own.clone(), json!({ "action": "decline" }));
    let q = asked.unwrap();
    assert!(q.contains("Garage Martin") && q.contains("must know that they are speaking to an AI"), "{q}");
    assert!(text(&r).contains("said no") && !dir.join("call_agent.json").exists(), "{r}");
    let (_, r) = call_answering(&mut c, "call", own, json!({ "action": "accept", "content": { "confirm": true } }));
    assert!(text(&r).contains("Your message must say so"), "{r}");
    let (asked, r) = call_answering(&mut c, "call", json!({ "action": "configure", "settings": { "defaults": { "announcement": "" } } }), json!({ "action": "decline" }));
    assert!(asked.is_none() && !text(&r).contains("Your message must say so"), "{r}");
    // Never on a call already on.
    let (_, r) = call_answering(&mut c, "call", json!({ "action": "agent", "call_id": "1", "goal": "x", "announcement": "Hi" }), json!({}));
    assert!(r["isError"] == true && text(&r).contains("during a call"), "{r}");

    // Reading or replying is never asked.
    let (asked, _) = call_answering(&mut c, "send_message", json!({ "chat_id": "!a", "text": "hi" }), json!({ "action": "decline" }));
    assert!(asked.is_none());
    drop(c);

    // The question in the user's language; the answer to the AI stays in English.
    let mut c = Client::start_in(&dir, json!({ "elicitation": { "form": {} } }), "fr");
    let (asked, r) = call_answering(&mut c, "broadcast", json!({ "chat_ids": ["!a", "!b"], "text": "Bonjour" }), json!({ "action": "decline" }));
    let q = asked.unwrap();
    assert!(q.contains("Laisser l'IA envoyer ceci à 2 discussions") && q.contains("Bonjour"), "{q}");
    assert!(text(&r).contains("said no"), "{r}");
    drop(c);

    // Strict, with a client that can't ask: refused.
    std::fs::write(dir.join("limits.json"), r#"{"confirm":"strict"}"#).unwrap();
    let mut c = Client::start(&dir);
    let (asked, r) = call_answering(&mut c, "call", start, json!({}));
    assert!(asked.is_none() && r["isError"] == true && text(&r).contains("can't ask"), "{r}");
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The first question on a new install, before any account: told what is missing.
#[test]
fn without_an_account_it_says_so() {
    let dir = data_dir("no-account");
    let mut c = Client::start(&dir);
    for (tool, args) in [("list_chats", json!({})), ("search_messages", json!({ "query": "a" })), ("send_message", json!({ "chat_id": "!a", "text": "hi" }))] {
        let (r, _) = c.tool(tool, args);
        assert!(r.contains("No account is connected") && r.contains("mosaik-mcp login"), "{tool}: {r}");
    }
    let (r, refused) = c.tool("login_start", json!({ "network": "slack" }));
    assert!(refused && r.contains("--experimental"), "{r}");
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// What an assistant never reaches, even with every network on: accepting a network's terms, and
/// the private space.
#[test]
fn terms_and_the_private_space_are_the_users_only() {
    let dir = data_dir("reserved");
    let mut c = Client::start_args(&dir, json!({}), "en", &["--experimental"]);
    let (s, _) = c.tool("get_status", json!({}));
    let s: Value = serde_json::from_str(&s).unwrap();
    let methods = |net: &str| -> Vec<String> {
        let n = s["not_connected"].as_array().unwrap().iter().find(|n| n["network"] == net).unwrap_or_else(|| panic!("{net}: {s}"));
        n["methods"].as_array().unwrap().iter().map(|m| m["method"].as_str().unwrap().to_string()).collect()
    };
    assert!(methods("slack").contains(&"email".to_string()));
    assert!(!methods("snapchat").is_empty());

    for (method, args) in [
        ("snap_accept_terms", json!({ "login_id": "", "version": 1 })),
        (" snap_accept_terms ", json!({ "login_id": "", "version": 1 })),
        ("private_setup", json!({ "gesture": "title" })),
        ("private_knock", json!({ "gesture": "title" })),
        ("private_open", json!({ "gesture": "title" })),
        ("private_rooms", json!({})),
        ("private_settings", json!({})),
        ("private_move", json!({ "room_id": "!a", "private": false })),
        ("private_remove", json!({})),
        ("set_private_settings", json!({ "settings_json": "{}" })),
    ] {
        let (t, err) = c.tool("mosaik_call", json!({ "method": method, "args": args }));
        assert!(err && (t.contains("isn't available in mosaik-mcp") || t.contains("not a method agents can call")), "{method}: {t}");
        let (t, _) = c.tool("explore", json!({ "path": method.trim() }));
        assert!(t.contains("no topic or method"), "{method}: {t}");
    }
    let (t, _) = c.tool("explore", json!({ "path": "snapchat" }));
    assert!(t.contains("snap_terms") && !t.contains("accept_terms"), "{t}");
    let (t, _) = c.tool("explore", json!({ "path": "groups" }));
    assert!(t.contains("slack_channels"), "{t}");
    drop(c);

    // Without --experimental, nothing of Slack or Snapchat shows.
    let mut c = Client::start(&dir);
    for q in ["slack", "snap"] {
        let (t, _) = c.tool("explore", json!({ "query": q }));
        assert!(!t.contains("\"method\":\"slack_") && !t.contains("\"method\":\"snap") && !t.contains("send_snap("), "{t}");
    }
    let (t, _) = c.tool("explore", json!({}));
    assert!(!t.contains("\"topic\":\"snapchat\""), "{t}");
    let (t, err) = c.tool("login_start", json!({ "network": "slack" }));
    assert!(err && t.contains("experimental"), "{t}");
    drop(c);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The grid of the plans is written once, in the engine (omnicore::MCP_TOOLS): the README and
/// SKILL.md (the same file the server serves) show it word for word.
#[test]
fn plans_grid_is_the_same_everywhere() {
    let table = omnicore::mcp_tools_table();
    let root = env!("CARGO_MANIFEST_DIR");
    for doc in ["README.md", "skills/mosaik/SKILL.md"] {
        // A Windows checkout may end the lines with CRLF.
        let text = std::fs::read_to_string(format!("{root}/{doc}")).unwrap().replace("\r\n", "\n");
        assert!(text.contains(&table), "{doc}: the grid differs from omnicore::mcp_tools_table(); paste it again:\n{table}");
    }
}

/// `mosaik-mcp --help | head -1`: no panic when the reader leaves before the end.
#[cfg(unix)]
#[test]
fn a_closed_output_ends_quietly() {
    use std::process::{Command, Stdio};
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = Command::new(env!("CARGO_BIN_EXE_mosaik-mcp")).arg("--help").stdout(writer).stderr(Stdio::piped()).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!String::from_utf8_lossy(&out.stderr).contains("panicked"));
}
