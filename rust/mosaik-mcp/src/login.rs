//! Logins, step by step, for the MCP tools and the terminal alike. The engine gives a step at a
//! time (a field to fill, a QR code or a code to show, cookies to paste, done); the steps that
//! only show something are followed on a thread of their own, so a QR code that changes or a
//! login the phone confirms is seen whenever the agent or the terminal looks again.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use omnicore::Engine;
use serde_json::{Value, json};

/// Where a login is: its newest step, or why it stopped.
#[derive(Clone, Debug)]
pub struct State {
    /// Bumped at each new step.
    pub version: u64,
    pub network: String,
    /// The engine's step (`type`: user_input, display_and_wait, cookies, complete).
    pub step: Value,
    pub error: Option<String>,
    /// A browser window is open on this computer for the user to sign in (web logins).
    pub browser: bool,
}

impl State {
    pub fn done(&self) -> bool {
        self.error.is_some() || self.step["type"] == "complete"
    }
}

struct Session {
    state: Mutex<State>,
    changed: Condvar,
}

impl Session {
    fn set(&self, step: Result<Value, String>) {
        let mut s = self.state.lock().unwrap();
        s.version += 1;
        match step {
            Ok(v) => s.step = v,
            Err(e) => s.error = Some(e),
        }
        self.changed.notify_all();
    }
}

#[derive(Default)]
pub struct Logins {
    sessions: Mutex<HashMap<String, Arc<Session>>>,
}

/// The network's recommended sign-in method (else its first), from the engine's list.
fn recommended(engine: &Arc<Engine>, network: &str) -> Option<String> {
    let all: Value = serde_json::from_str(&engine.networks().ok()?).ok()?;
    let n = all.as_array()?.iter().find(|n| n["id"].as_str().is_some_and(|i| i.eq_ignore_ascii_case(network)))?;
    let flows = n["flows"].as_array()?;
    let f = flows.iter().find(|f| f["recommended"] == true).or(flows.first())?;
    f["id"].as_str().map(str::to_string)
}

/// The step inside the engine's answer (`{session_id, network, step}`).
fn parse(answer: &str) -> Result<(String, String, Value), String> {
    let v: Value = serde_json::from_str(answer).map_err(|e| e.to_string())?;
    let id = v["session_id"].as_str().unwrap_or_default().to_string();
    let network = v["network"].as_str().unwrap_or_default().to_string();
    Ok((id, network, v["step"].clone()))
}

impl Logins {
    /// Starts a login (`flow`: "" for the network's recommended one). Blocking.
    pub fn start(&self, engine: &Arc<Engine>, network: &str, flow: &str) -> Result<(String, State), String> {
        // No method given: the network's recommended one, as the engine lists it (an empty one
        // would reach a way in the engine keeps but no longer offers, Instagram's direct login).
        let flow = if flow.is_empty() { recommended(engine, network).unwrap_or_default() } else { flow.to_string() };
        // One login at a time on a network: one left unfinished (Ctrl+C, a closed chat) would
        // share this one's place in the engine and take its code.
        for old in self.unfinished(network) {
            self.cancel(engine, &old);
        }
        let answer = engine.start_login(network.to_string(), flow).map_err(|e| e.to_string())?;
        let (id, net, step) = parse(&answer)?;
        let session = Arc::new(Session {
            state: Mutex::new(State { version: 1, network: if net.is_empty() { network.to_string() } else { net }, step, error: None, browser: false }),
            changed: Condvar::new(),
        });
        self.sessions.lock().unwrap().insert(id.clone(), session.clone());
        follow(engine, &id, &session);
        let state = session.state.lock().unwrap().clone();
        Ok((id, state))
    }

    /// Gives the values the current step asks for (`{field id: value}`). Blocking.
    pub fn submit(&self, engine: &Arc<Engine>, id: &str, values: &serde_json::Map<String, Value>) -> Result<State, String> {
        let session = self.session(id)?;
        Ok(submit(engine, id, &session, values))
    }

    /// A web login (a `cookies` step) done in a browser window on this computer, on a thread:
    /// the step moves on by itself once the user has signed in there (login_status sees it).
    /// False when there's no browser here (or MOSAIK_MCP_NO_BROWSER is set).
    pub fn browser(&self, engine: &Arc<Engine>, id: &str, dir: &std::path::Path) -> bool {
        let Ok(session) = self.session(id) else { return false };
        let ask = {
            let s = session.state.lock().unwrap();
            if s.step["type"] != "cookies" || s.browser {
                return false;
            }
            // This version opens the window for Messenger; the other web sign-ins (LinkedIn, and
            // the networks' web logins in beta) only with --experimental: their cookies are asked.
            if !crate::browser::opens_for(&s.network) {
                return false;
            }
            crate::browser::Ask::from_step(&s.step)
        };
        let Some(ask) = ask else { return false };
        if std::env::var_os("MOSAIK_MCP_NO_BROWSER").is_some() || !crate::browser::can_open() {
            return false;
        }
        session.state.lock().unwrap().browser = true;
        let (engine, id, dir) = (engine.clone(), id.to_string(), dir.to_path_buf());
        std::thread::spawn(move || {
            let r = crate::browser::sign_in(&dir, &ask, Duration::from_secs(600));
            match r {
                Ok(values) => {
                    session.state.lock().unwrap().browser = false;
                    submit(&engine, &id, &session, &values);
                }
                Err(e) => {
                    let mut s = session.state.lock().unwrap();
                    s.browser = false;
                    s.version += 1;
                    s.error = Some(format!("browser sign-in: {e}"));
                    session.changed.notify_all();
                }
            }
        });
        true
    }

    /// The login's state once it changes past `seen` (or now, when `seen` is older), waiting
    /// up to `wait`. Blocking.
    pub fn status(&self, id: &str, seen: u64, wait: Duration) -> Result<State, String> {
        let session = self.session(id)?;
        let deadline = Instant::now() + wait;
        let mut s = session.state.lock().unwrap();
        while s.version <= seen && !s.done() {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            s = session.changed.wait_timeout(s, deadline - now).unwrap().0;
        }
        Ok(s.clone())
    }

    fn unfinished(&self, network: &str) -> Vec<String> {
        let all = self.sessions.lock().unwrap();
        all.iter()
            .filter(|(_, s)| {
                let s = s.state.lock().unwrap();
                s.network.eq_ignore_ascii_case(network) && s.step["type"] != "complete"
            })
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub fn cancel(&self, engine: &Arc<Engine>, id: &str) {
        self.sessions.lock().unwrap().remove(id);
        engine.cancel_login(id.to_string());
    }

    fn session(&self, id: &str) -> Result<Arc<Session>, String> {
        self.sessions.lock().unwrap().get(id).cloned().ok_or_else(|| format!("no login {id:?} in progress: start one with login_start"))
    }
}

fn submit(engine: &Arc<Engine>, id: &str, session: &Arc<Session>, values: &serde_json::Map<String, Value>) -> State {
    let input: serde_json::Map<String, Value> =
        values.iter().map(|(k, v)| (k.clone(), Value::String(v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))).collect();
    let step = engine.submit_login(id.to_string(), Value::Object(input).to_string()).map_err(|e| e.to_string()).and_then(|a| parse(&a).map(|p| p.2));
    // A refused value (a wrong code): the same step stays, with why.
    match step {
        Ok(step) => {
            session.state.lock().unwrap().error = None;
            session.set(Ok(step));
            follow(engine, id, session);
            session.state.lock().unwrap().clone()
        }
        Err(e) => {
            let mut s = session.state.lock().unwrap();
            s.version += 1;
            s.error = Some(e);
            session.changed.notify_all();
            s.clone()
        }
    }
}

/// Steps that only show something (a QR code, a code to type on the phone) end on the network's
/// side: followed here until the next step comes.
fn follow(engine: &Arc<Engine>, id: &str, session: &Arc<Session>) {
    if session.state.lock().unwrap().step["type"] != "display_and_wait" {
        return;
    }
    let (engine, id, session) = (engine.clone(), id.to_string(), session.clone());
    std::thread::spawn(move || {
        loop {
            let next = engine.wait_login(id.clone()).map_err(|e| e.to_string()).and_then(|a| parse(&a).map(|p| p.2));
            let more = matches!(&next, Ok(s) if s["type"] == "display_and_wait");
            session.set(next);
            if !more {
                break;
            }
        }
    });
}

/// A QR code in text: two modules per character (half blocks), dark modules drawn, with its
/// quiet zone. For a light background (a chat); `invert` for a terminal's dark one.
pub fn qr_text(data: &str, invert: bool) -> Option<String> {
    let q = omnicore::qr_matrix(data.to_string())?;
    let n = q.size as i64;
    let quiet = 3;
    // Drawn cells: dark modules, or (inverted, for a dark terminal) light ones, the quiet zone
    // included, so a phone sees a light border around the code either way.
    let dark = |x: i64, y: i64| if x >= 0 && y >= 0 && x < n && y < n { q.dark[(y * n + x) as usize] != invert } else { invert };
    let mut out = String::new();
    let mut y = -quiet;
    while y < n + quiet {
        for x in -quiet..n + quiet {
            out.push(match (dark(x, y), dark(x, y + 1)) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push('\n');
        y += 2;
    }
    Some(out)
}

/// A step, said for the agent (or the person at the terminal): what to do next.
pub fn describe(id: &str, s: &State, for_agent: bool) -> String {
    let step = &s.step;
    let mut out = String::new();
    if let Some(e) = &s.error {
        out.push_str(&format!("⚠ {e}\n"));
        if s.step["type"] != "user_input" && s.step["type"] != "cookies" {
            return out;
        }
    }
    let instructions = step["instructions"].as_str().unwrap_or_default();
    match step["type"].as_str().unwrap_or_default() {
        "complete" => {
            let who = step["complete"]["user_login_id"].as_str().unwrap_or_default();
            out.push_str(&format!("✓ Connected to {} ({who}). Chats appear as they sync.", s.network));
        }
        "user_input" => {
            if !instructions.is_empty() {
                out.push_str(&format!("{instructions}\n"));
            }
            out.push_str("Fields to fill:\n");
            for f in step["user_input"]["fields"].as_array().into_iter().flatten() {
                let kind = f["type"].as_str().unwrap_or("text");
                out.push_str(&format!("- `{}` ({kind}): {}\n", f["id"].as_str().unwrap_or_default(), f["name"].as_str().unwrap_or_default()));
                if let Some(d) = f["description"].as_str() {
                    out.push_str(&format!("  {d}\n"));
                }
            }
            if for_agent {
                out.push_str(&format!(
                    "\nAsk the user for these values (never guess them), then call login_continue with session_id \"{id}\" and values {{field id: value}}."
                ));
            }
        }
        "display_and_wait" => {
            let d = &step["display_and_wait"];
            let data = d["data"].as_str().unwrap_or_default();
            if !instructions.is_empty() {
                out.push_str(&format!("{instructions}\n"));
            }
            match d["type"].as_str().unwrap_or_default() {
                "qr" => {
                    if let Some(qr) = qr_text(data, !for_agent) {
                        if for_agent {
                            out.push_str(&format!("\n```\n{qr}```\n"));
                        } else {
                            out.push_str(&format!("\n{qr}"));
                        }
                    }
                    if for_agent {
                        out.push_str("\nShow this QR code to the user exactly as it is (in a code block). It is also attached as an image. QR codes expire after about a minute: call login_status to get the current one.");
                    }
                }
                "code" => out.push_str(&format!("\nCode: {data}\n")),
                "emoji" => out.push_str(&format!("\nEmoji: {data}\n")),
                _ => {
                    if !data.is_empty() {
                        out.push_str(&format!("\n{data}\n"));
                    }
                }
            }
            if for_agent {
                out.push_str(&format!("\nThen call login_status with session_id \"{id}\" (it waits for the next step)."));
            }
        }
        "cookies" if s.browser => {
            out.push_str(&format!("A browser window opened on this computer at {}: the user signs in there as usual (nothing to copy). It closes by itself once they're in.\n",
                step["cookies"]["url"].as_str().unwrap_or_default()));
            if for_agent {
                out.push_str(&format!("\nTell the user, then call login_status with session_id \"{id}\" (it waits for the sign-in; up to 10 minutes)."));
            }
        }
        "cookies" => {
            let c = &step["cookies"];
            out.push_str(&format!("{instructions}\nThis network signs in through its web page. Sign in at {} in a browser, then copy these cookies (DevTools → Application → Cookies):\n",
                c["url"].as_str().unwrap_or_default()));
            for f in c["fields"].as_array().into_iter().flatten() {
                let name = f["sources"][0]["name"].as_str().or(f["id"].as_str()).unwrap_or_default();
                out.push_str(&format!("- `{}`{}\n", f["id"].as_str().unwrap_or(name), if f["required"] == false { " (optional)" } else { "" }));
            }
            if for_agent {
                out.push_str(&format!("\nAsk the user for these values, then call login_continue with session_id \"{id}\" and values {{cookie name: value}}. The Mosaik app signs in to this network more simply."));
            }
        }
        other => out.push_str(&format!("Step {other}: {step}")),
    }
    out
}

/// The QR code of a step, if it shows one, as PNG bytes (for the agent's client to show).
pub fn qr_png(s: &State) -> Option<Vec<u8>> {
    let d = &s.step["display_and_wait"];
    if d["type"] != "qr" {
        return None;
    }
    qr_png_of(d["data"].as_str()?)
}

/// Any text as a QR code, PNG bytes.
pub fn qr_png_of(data: &str) -> Option<Vec<u8>> {
    let q = omnicore::qr_matrix(data.to_string())?;
    let (n, scale, quiet) = (q.size as usize, 6usize, 4usize);
    let side = (n + 2 * quiet) * scale;
    let mut px = vec![255u8; side * side];
    for y in 0..n {
        for x in 0..n {
            if q.dark[y * n + x] {
                for dy in 0..scale {
                    let row = ((y + quiet) * scale + dy) * side;
                    px[row + (x + quiet) * scale..row + (x + quiet + 1) * scale].fill(0);
                }
            }
        }
    }
    Some(crate::png::gray(side as u32, side as u32, &px))
}

/// The JSON the agent gets with the text.
pub fn summary(id: &str, s: &State) -> Value {
    let step = &s.step;
    // The values the step asks for: form fields, or a web session's cookies.
    let fields: Vec<Value> = step["user_input"]["fields"]
        .as_array()
        .or(step["cookies"]["fields"].as_array())
        .into_iter()
        .flatten()
        .map(|f| {
            let mut o = json!({ "id": f["id"], "name": f["name"].as_str().or(f["sources"][0]["name"].as_str()).or(f["id"].as_str()), "type": f["type"].as_str().or(f["sources"][0]["type"].as_str()) });
            // A web session's values are secrets, whatever their type says.
            if step["type"] == "cookies" {
                o["secret"] = json!(true);
            }
            // Optional when the network says so (Messenger's recovery PIN); and its hint.
            if f["required"] == false {
                o["required"] = json!(false);
            }
            if let Some(d) = f["description"].as_str().filter(|d| !d.is_empty()) {
                o["description"] = json!(d);
            }
            o
        })
        .collect();
    let mut out = json!({
        "session_id": id, "network": s.network, "step": step["type"], "step_id": step["step_id"], "version": s.version,
        "done": s.done(), "error": s.error, "instructions": step["instructions"], "browser_open": s.browser,
    });
    if !fields.is_empty() {
        out["fields"] = json!(fields);
    }
    if step["type"] == "cookies" {
        let c = &step["cookies"];
        let f0 = &c["fields"][0]["sources"][0];
        out["web"] = json!({
            "url": c["url"], "user_agent": c["user_agent"],
            "domain": f0["cookie_domain"].as_str().or(f0["domain"].as_str()).map(str::to_string).or_else(|| c["url"].as_str().and_then(host)),
            "fields": c["fields"].as_array().into_iter().flatten().map(|f| json!([f["sources"][0]["name"].as_str().or(f["id"].as_str()), f["required"] != false])).collect::<Vec<_>>(),
        });
    }
    if step["type"] == "display_and_wait" {
        out["display"] = step["display_and_wait"].clone();
    }
    if step["type"] == "complete" {
        out["account"] = step["complete"]["user_login_id"].clone();
    }
    out
}

/// A URL's host without "www.": the domain its cookies are set on.
fn host(url: &str) -> Option<String> {
    let h = url.split("://").nth(1)?.split(['/', '?', '#']).next()?;
    Some(h.trim_start_matches("www.").to_string())
}
