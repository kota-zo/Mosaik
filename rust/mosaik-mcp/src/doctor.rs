//! `mosaik-mcp doctor`: everything that decides whether the MCP works, in one look, and the
//! configuration to paste into each client. Never shows a secret.

use std::path::Path;

use serde_json::{Value, json};

use crate::i18n;

/// What a shared report hides, replaced by what it stands for (doctor --share).
static HIDE: std::sync::OnceLock<Vec<(String, &'static str)>> = std::sync::OnceLock::new();

fn hidden(s: String) -> String {
    HIDE.get().into_iter().flatten().fold(s, |s, (what, by)| s.replace(what.as_str(), by))
}

macro_rules! say {
    ($($a:tt)*) => { println!("{}", hidden(format!($($a)*))) };
}

/// A path as a shell takes it, quoted when it needs to be.
fn shell(s: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-~:\\".contains(c);
    if s.chars().all(plain) { s.into() } else if cfg!(windows) { format!("\"{s}\"") } else { format!("'{}'", s.replace('\'', "'\\''")) }
}

fn text_of(r: &Value) -> Value {
    let t = r["content"][0]["text"].as_str().unwrap_or("");
    serde_json::from_str(t).unwrap_or_else(|_| json!(t))
}

fn line(ok: Option<bool>, what: &str, detail: &str) {
    let mark = match ok {
        Some(true) => "\x1b[32m✓\x1b[0m",
        Some(false) => "\x1b[31m✗\x1b[0m",
        None => "\x1b[33m•\x1b[0m",
    };
    say!("  {mark} {what}{}{detail}", if detail.is_empty() { "" } else { ": " });
}

/// `tool` runs a tool here or in the mosaik-mcp that runs the engine.
/// `share`: a report to post, without names, paths or what to paste in an app.
pub fn run(dir: &Path, tools_profile: &str, share: bool, tool: &dyn Fn(&str, Value) -> Value) -> i32 {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| "mosaik-mcp".into());
    if share {
        let mut hide = vec![(dir.display().to_string(), "<data folder>")];
        if let Some(h) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| h.to_string_lossy().to_string()).filter(|h| h.len() > 1) {
            hide.push((h, "~"));
        }
        let _ = HIDE.set(hide);
    }
    say!("{}\n", i18n::tf("mosaik-mcp {} — data folder {}", &[env!("CARGO_PKG_VERSION"), &dir.display().to_string()]));

    say!("{}", i18n::t("Accounts"));
    let st = text_of(&tool("get_status", json!({})));
    let mut any = false;
    for net in st["connected"].as_array().into_iter().flatten() {
        for (i, a) in net["accounts"].as_array().into_iter().flatten().enumerate() {
            any = true;
            let state = a["state"].as_str().unwrap_or("?");
            line(Some(state.eq_ignore_ascii_case("connected")), &format!("{} — {}", net["name"].as_str().unwrap_or("?"), if share { format!("{}", i + 1) } else { a["name"].as_str().unwrap_or("").to_string() }), &state.to_lowercase());
        }
    }
    if !any {
        line(Some(false), i18n::t("no account connected"), "npx -y mosaik-mcp login");
    }

    say!("\n{}", i18n::t("Plan"));
    let p = text_of(&tool("plan", json!({ "action": "status" })));
    let plan = p["plan"]["plan"].as_str().unwrap_or(i18n::t("unknown"));
    line(None, i18n::t("plan"), plan);
    let pack = &p["plan"]["discovery_pack"];
    if pack.is_object() {
        line(None, i18n::t("discovery pack: trial sends left"), pack["trial_sends_left"].as_str().unwrap_or("?"));
        line(None, i18n::t("discovery pack: trial calls left"), pack["trial_calls_left"].as_str().unwrap_or("?"));
        line(None, i18n::t("discovery pack: trial runs left"), pack["trial_runs_left"].as_str().unwrap_or("?"));
        line(None, i18n::t("reading, search, media, local transcription"), i18n::t("no limit"));
        line(None, i18n::t("more"), i18n::t("MCP Pro or MCP Agent, 7 days free: mosaik-mcp upgrade"));
    } else if let Some(e) = p["plan"]["expires"].as_str().filter(|e| !e.trim().is_empty() && plan != "Free") {
        line(Some(true), i18n::t("renewed until"), e);
    }
    if p["purchase"]["state"] == "pending" {
        line(None, i18n::t("payment page waiting"), &i18n::tf("{} (mosaik-mcp upgrade opens it again)", &[p["purchase"]["plan"].as_str().unwrap_or("")]));
    }

    say!("\n{}", i18n::t("Voice (calls and voice notes)"));
    let calls = crate::calls::Calls::new(dir);
    match calls.installed_model() {
        Some((m, _)) => line(Some(true), i18n::t("local transcription (whisper)"), &i18n::tf("model {} installed", &[&m])),
        None if !omnicore::can_transcribe() => line(None, i18n::t("local transcription (whisper)"), i18n::t("transcription on this computer needs Linux or Windows with an AVX2 processor (not macOS yet): use a provider instead (mosaik-mcp voice set stt gemini)")),
        None => line(None, i18n::t("local transcription (whisper)"), i18n::t("no model yet: mosaik-mcp whisper install base (60 MB)")),
    }
    let v = text_of(&tool("voice", json!({ "action": "status" })));
    for (k, label) in [("speech_to_text", i18n::t("speech to text")), ("text_to_speech", i18n::t("text to speech")), ("ai", i18n::t("model for answers (call agent, AI replies)"))] {
        let p = &v[k];
        if p.is_object() {
            let key = p["api_key"].as_str().unwrap_or("");
            let prov = p["provider"].as_str().unwrap_or("?");
            if prov == "off" {
                line(None, label, i18n::t("off (mosaik-mcp voice set ai <provider>)"));
                continue;
            }
            // Chosen, but its model isn't here: not ready (said just above).
            if k == "speech_to_text" && prov == "local" && calls.installed_model().is_none() {
                line(None, label, i18n::t("local, once its model is installed"));
                continue;
            }
            let needs_key = !matches!(prov, "local" | "system" | "ollama" | "compatible");
            // The computer's own voice: whether one is really here (not only chosen).
            if k == "text_to_speech" && prov == "system" {
                match crate::calls::system_voice(dir) {
                    Some(v) => line(Some(true), label, &format!("system: {v}")),
                    None => line(Some(false), label, i18n::t("system: no voice on this computer yet: mosaik-mcp voice install (French and English, about 165 MB)")),
                }
                continue;
            }
            line(Some(!needs_key || key == "set"), label, &format!("{prov}{}", if needs_key { i18n::tf(", API key {}", &[key]) } else { String::new() }));
        }
    }
    // The key variables found here (the others aren't listed).
    for (var, _) in crate::providers::KNOWN_ENV {
        if std::env::var(var).is_ok_and(|x| !x.trim().is_empty()) {
            line(None, var, i18n::t("set in this environment"));
        }
    }
    line(None, i18n::t("check the keys"), "mosaik-mcp tool voice '{\"action\":\"test\"}'");

    say!("\n{}", i18n::t("Background service"));
    let svc = crate::service::status(dir);
    let me = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    match (svc.installed, svc.running) {
        (false, _) => line(None, i18n::t("starts with the computer"), i18n::t("no (mosaik-mcp daemon install)")),
        (true, Some(false)) => line(Some(false), i18n::t("starts with the computer"), &i18n::tf("installed, not running: {} (mosaik-mcp daemon status)", &[&svc.detail])),
        (true, _) => line(Some(true), i18n::t("starts with the computer"), &i18n::tf("yes, running ({})", &[&svc.file])),
    }
    if let (Some(exe), Some(me)) = (&svc.exe, &me) {
        if exe != me {
            line(Some(false), i18n::t("service program"), &i18n::tf("{} (not this one: mosaik-mcp daemon install points it here)", &[&exe.display().to_string()]));
        }
    }
    match crate::service::running_role(dir).filter(|_| crate::service::engine_up(dir)) {
        Some(r) => line(None, i18n::t("engine running in"), &r),
        None => line(None, i18n::t("engine running in"), i18n::t("this command only")),
    }

    say!("\n{}", i18n::t("Safety"));
    match crate::guard::paused(dir) {
        Some(why) => line(Some(false), i18n::t("stop switch"), &i18n::tf("ON — {} (mosaik-mcp resume)", &[&why])),
        None => line(Some(true), i18n::t("stop switch"), i18n::t("off (mosaik-mcp panic stops everything)")),
    }
    let l = crate::guard::limits(dir);
    if let Some(e) = &l.broken {
        line(Some(false), i18n::t("send limits"), &i18n::tf("UNREADABLE, nothing is sent: {} (mosaik-mcp limits reset keeps it as limits.json.bad)", &[&e.to_string()]));
    } else if l.off {
        line(Some(false), i18n::t("send limits"), i18n::t("OFF (mosaik-mcp limits on)"));
    } else {
        line(Some(true), i18n::t("send limits"), i18n::t("on, per network and account"));
        for n in ["whatsapp", "instagram", "telegram"] {
            let q = l.quota(n);
            let f = |x: Option<u32>| x.filter(|v| *v > 0).map_or("-".to_string(), |v| v.to_string());
            let counts = [q.messages_per_hour, q.messages_per_day, q.calls_per_hour, q.calls_per_day, q.broadcast_per_hour, q.new_chats_per_hour, q.reactions_per_hour].map(f);
            let counts: Vec<&str> = counts.iter().map(String::as_str).collect();
            say!("      {n:<10} {}", i18n::tf("messages {}/h {}/day · calls {}/h {}/day · broadcast {}/h · new chats {}/h · reactions {}/h", &counts));
        }
        say!("      {}", i18n::t("(the others: mosaik-mcp limits)"));
    }
    let confirm = l.confirm_mode();
    line(Some(confirm != "off"), i18n::t("asking you first (calls, broadcasts, deletions)"), match confirm {
        "strict" => i18n::t("strict: refused when the app can't ask"),
        "off" => i18n::t("off"),
        _ => i18n::t("auto: when the app can ask (mosaik-mcp limits set confirm strict to require it)"),
    });
    line(None, i18n::t("AI calls"), &i18n::tf("hung up after {} min, or {} s without a voice (0: never); Free's trial calls after 90 s", &[&l.call_max().to_string(), &l.call_silence().to_string()]));
    line(None, i18n::t("tool profile"), if tools_profile.is_empty() { i18n::t("full (all tools)") } else { tools_profile });
    let tokens = crate::access::load(dir);
    let main = if dir.join("http_token").exists() || std::env::var("MOSAIK_MCP_TOKEN").is_ok() { i18n::t("created") } else { i18n::t("created at the first `http`") };
    line(None, i18n::t("HTTP access tokens"), &i18n::tf("{} named (mosaik-mcp token list); main token {}", &[&tokens.len().to_string(), main]));

    if share {
        say!("\n{}", i18n::tf("Help: {} (this report names no account and no folder of yours)", &[crate::skill::SUPPORT]));
        return 0;
    }
    say!("\n{}", i18n::t("Add it to an AI app"));
    let (data, sh_exe, sh_data) = (dir.to_string_lossy(), shell(&exe), shell(&dir.to_string_lossy()));
    say!("  Claude Code:\n    claude mcp add mosaik -- {sh_exe} --data-dir {sh_data} --tools reply\n");
    let cursor = json!({ "mcpServers": { "mosaik": { "command": exe, "args": ["--data-dir", data, "--tools", "reply"] } } });
    say!("  Cursor (~/.cursor/mcp.json), Claude Desktop (claude_desktop_config.json):\n{}\n", indent(&serde_json::to_string_pretty(&cursor).unwrap()));
    say!("{}\n    {sh_exe} --data-dir {sh_data} http 127.0.0.1:8765", i18n::t("  Over HTTP (a server, ChatGPT, n8n):"));
    say!("{}", i18n::tf("    then: {}", &["claude mcp add --transport http mosaik http://127.0.0.1:8765/mcp --header \"Authorization: Bearer <token>\""]));
    say!("{}", i18n::t("    (the token is printed when `http` starts; give each tool its own: mosaik-mcp token create <name>)"));
    say!("\n{}", i18n::tf("Help: {} (post the output of mosaik-mcp doctor --share: without your account names and folders)", &[crate::skill::SUPPORT]));
    0
}

fn indent(s: &str) -> String {
    s.lines().map(|l| format!("    {l}")).collect::<Vec<_>>().join("\n")
}
