//! Sign-in through a network's own web page, for the networks that sign in with a web session
//! (Messenger and Instagram; the others only with --experimental): a browser window opens on the real login page,
//! in a fresh profile of its own; the user signs in there as usual; once the inbox opens, the
//! session's cookies are read from the browser (Chrome's DevTools protocol, on this computer only)
//! and given to the engine. The window closes and its profile is deleted. Nothing to copy.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

/// A Chromium-family browser on this computer (MOSAIK_MCP_BROWSER first).
pub fn find() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MOSAIK_MCP_BROWSER").map(PathBuf::from).filter(|p| p.exists()) {
        return Some(p);
    }
    let names = ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "microsoft-edge", "microsoft-edge-stable", "brave-browser"];
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for n in names {
                let p = dir.join(n);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let fixed: Vec<PathBuf> = if cfg!(target_os = "macos") {
        ["Google Chrome", "Chromium", "Microsoft Edge", "Brave Browser"]
            .iter()
            .map(|a| PathBuf::from(format!("/Applications/{a}.app/Contents/MacOS/{a}")))
            .collect()
    } else if cfg!(windows) {
        let mut v = vec![];
        for base in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(b) = std::env::var_os(base).map(PathBuf::from) {
                v.push(b.join("Google/Chrome/Application/chrome.exe"));
                v.push(b.join("Microsoft/Edge/Application/msedge.exe"));
                v.push(b.join("BraveSoftware/Brave-Browser/Application/brave.exe"));
            }
        }
        v
    } else {
        vec![]
    };
    fixed.into_iter().find(|p| p.exists())
}

/// The networks whose web sign-in opens a window: Messenger and Instagram (the way the Mosaik app
/// signs in to them too); any other only with --experimental.
pub fn opens_for(network: &str) -> bool {
    ["messenger", "instagram"].iter().any(|n| network.eq_ignore_ascii_case(n)) || crate::plans::experimental()
}

/// Whether a window can open here: a browser, and on Linux a display (not over SSH alone).
pub fn can_open() -> bool {
    if find().is_none() {
        return false;
    }
    if cfg!(target_os = "linux") {
        return std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some();
    }
    true
}

/// What the engine's cookie step asks for.
pub struct Ask {
    pub url: String,
    pub user_agent: Option<String>,
    /// The page that means "signed in" (a regex on its address).
    pub done_url: Option<String>,
    /// (cookie name, its domain, required)
    pub cookies: Vec<(String, String, bool)>,
}

impl Ask {
    pub fn from_step(step: &Value) -> Option<Ask> {
        let c = &step["cookies"];
        let url = c["url"].as_str()?.to_string();
        c["fields"].as_array()?;
        let cookies = crate::login::cookie_fields(step)
            .into_iter()
            .map(|f| {
                let s = &f["sources"][0];
                let name = s["name"].as_str().or(f["id"].as_str()).unwrap_or_default().to_string();
                let domain = s["cookie_domain"].as_str().or(s["domain"].as_str()).unwrap_or_default().trim_start_matches('.').to_string();
                (name, domain, f["required"] != false)
            })
            .collect();
        Some(Ask { url, user_agent: c["user_agent"].as_str().map(str::to_string), done_url: c["wait_for_url_pattern"].as_str().map(str::to_string), cookies })
    }

    /// The field values ({field id: value}) once every required cookie is there.
    fn values(&self, jar: &[Value]) -> Option<Map<String, Value>> {
        let mut out = Map::new();
        for (name, domain, required) in &self.cookies {
            let found = jar.iter().find(|c| {
                c["name"] == name.as_str() && {
                    let d = c["domain"].as_str().unwrap_or_default().trim_start_matches('.');
                    domain.is_empty() || d == domain || d.ends_with(&format!(".{domain}")) || domain.ends_with(&format!(".{d}"))
                }
            });
            match found.and_then(|c| c["value"].as_str()).filter(|v| !v.is_empty()) {
                Some(v) => {
                    out.insert(name.clone(), Value::String(v.to_string()));
                }
                None if *required => return None,
                None => {}
            }
        }
        Some(out)
    }
}

struct Window {
    child: Child,
    profile: PathBuf,
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.profile);
        OPEN.lock().unwrap().retain(|(_, p)| p != &self.profile);
    }
}

/// The sign-in windows open now (their browser's process id and profile), so Ctrl+C or a
/// SIGTERM closes them and deletes their cookies before this program ends.
static OPEN: std::sync::Mutex<Vec<(u32, PathBuf)>> = std::sync::Mutex::new(Vec::new());

/// Closes the open sign-in windows and deletes their profiles.
fn close_all() {
    for (pid, profile) in OPEN.lock().unwrap().drain(..) {
        kill(pid);
        let _ = std::fs::remove_dir_all(&profile);
    }
}

fn kill(pid: u32) {
    #[cfg(unix)]
    let _ = Command::new("kill").arg(pid.to_string()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    #[cfg(windows)]
    let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// Once: on Ctrl+C (and SIGTERM, SIGHUP on Unix), the windows are closed, then the program ends
/// as it would have.
fn on_interrupt() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = std::thread::Builder::new().name("browser-signals".into()).spawn(|| {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            rt.block_on(async {
                #[cfg(unix)]
                {
                    use tokio::signal::unix::{SignalKind, signal};
                    let (Ok(mut term), Ok(mut hup)) = (signal(SignalKind::terminate()), signal(SignalKind::hangup())) else { return };
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = term.recv() => {}
                        _ = hup.recv() => {}
                    }
                }
                #[cfg(not(unix))]
                let _ = tokio::signal::ctrl_c().await;
            });
            close_all();
            std::process::exit(130);
        });
    });
}

/// Profiles left behind by a sign-in that was cut short (killed outright): older than `age`, or
/// of a process that is gone (the folder's name starts with the process id).
pub fn sweep(data: &Path, age: Duration) {
    let Ok(old) = std::fs::read_dir(data.join("browser-login")) else { return };
    for d in old.flatten() {
        let pid = d.file_name().to_str().and_then(pid_of);
        let mine = pid == Some(std::process::id());
        let gone = pid.is_some_and(|pid| !alive(pid));
        let stale = d.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().unwrap_or_default() > age);
        if !mine && (gone || stale) {
            let _ = std::fs::remove_dir_all(d.path());
        }
    }
}

/// The process a profile's folder belongs to ("<pid>-<attempt>"; "<pid>" before).
fn pid_of(name: &str) -> Option<u32> {
    name.split('-').next()?.parse().ok()
}

/// Whether a process runs (on Linux, by /proc; elsewhere unknown: treated as running).
fn alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") { Path::new(&format!("/proc/{pid}")).exists() } else { true }
}

/// Opens the login page and waits (up to `timeout`) until the user has signed in. Returns the
/// values for the engine's cookie step. Blocking; `cancelled` closes the window.
pub fn sign_in(data: &Path, ask: &Ask, timeout: Duration, cancelled: &AtomicBool) -> Result<Map<String, Value>, String> {
    let exe = find().ok_or("no Chrome, Chromium, Edge or Brave on this computer (or set MOSAIK_MCP_BROWSER)")?;
    // Each attempt has its own profile: two at once (two networks) never share or delete one.
    static ATTEMPT: AtomicU32 = AtomicU32::new(0);
    let profile = data.join("browser-login").join(format!("{}-{}", std::process::id(), ATTEMPT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&profile);
    // Profiles left by a sign-in that was cut short (the program killed): their cookies go.
    sweep(data, Duration::from_secs(3600));
    on_interrupt();
    std::fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
    // The profile holds the session's cookies: this user's only.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(data.join("browser-login"), std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o700));
    }
    let mut cmd = Command::new(&exe);
    cmd.arg(format!("--user-data-dir={}", profile.display()))
        .arg("--remote-debugging-port=0")
        .arg("--remote-debugging-address=127.0.0.1")
        .args(["--no-first-run", "--no-default-browser-check", "--disable-sync", "--window-size=520,860", "--password-store=basic"])
        .arg(format!("--app={}", ask.url))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(ua) = &ask.user_agent {
        cmd.arg(format!("--user-agent={ua}"));
    }
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&profile);
            return Err(format!("the browser didn't start: {e}"));
        }
    };
    let mut win = Window { child, profile: profile.clone() };
    OPEN.lock().unwrap().push((win.child.id(), profile.clone()));

    // Chrome writes its DevTools port in the profile.
    let port_file = profile.join("DevToolsActivePort");
    let started = Instant::now();
    let port: u16 = loop {
        if let Some(p) = std::fs::read_to_string(&port_file).ok().and_then(|s| s.lines().next().and_then(|l| l.trim().parse().ok())) {
            break p;
        }
        if cancelled.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        if started.elapsed() > Duration::from_secs(30) {
            return Err("the browser opened no debugging port".into());
        }
        if let Ok(Some(_)) = win.child.try_wait() {
            return Err("the browser closed at once (is another copy using that profile?)".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let done = ask.done_url.as_deref().and_then(|p| regex_lite(p));
    let deadline = Instant::now() + timeout;
    let mut last_try = Instant::now() - Duration::from_secs(10);
    // When the cookies are all there but the "signed in" page is never seen (a page the pattern
    // doesn't know), they're taken after a while anyway.
    let mut cookies_since: Option<Instant> = None;
    loop {
        if cancelled.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        if let Ok(Some(_)) = win.child.try_wait() {
            return Err("the window was closed before signing in".into());
        }
        if Instant::now() > deadline {
            return Err("not signed in in time".into());
        }
        let pages = http_json(port, "/json/list").unwrap_or(Value::Null);
        let signed_in_page = pages.as_array().into_iter().flatten().any(|p| {
            p["type"] == "page" && p["url"].as_str().is_some_and(|u| done.as_ref().map_or(false, |d| d(u)))
        });
        // Try the cookies when the inbox page opened, and every few seconds anyway (some pages
        // don't change address).
        if signed_in_page || last_try.elapsed() > Duration::from_secs(4) {
            last_try = Instant::now();
            if let Some(ws) = http_json(port, "/json/version").ok().and_then(|v| v["webSocketDebuggerUrl"].as_str().map(str::to_string)) {
                if let Ok(jar) = cdp(&ws, "Storage.getCookies", json!({})) {
                    if let Some(values) = ask.values(jar["cookies"].as_array().map(Vec::as_slice).unwrap_or(&[])) {
                        // Let the page finish setting its session before the window goes.
                        let since = *cookies_since.get_or_insert_with(Instant::now);
                        if signed_in_page || done.is_none() || since.elapsed() > Duration::from_secs(20) {
                            drop(win);
                            return Ok(values);
                        }
                    } else {
                        cookies_since = None;
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(700));
    }
}

/// The address patterns the engine gives are simple (`^https://(www|web)\.x\.com/(t/|\?|$)`):
/// literal text, `\` escapes, groups of alternatives, `$` for the end. Matched here without a
/// regex engine; a pattern using anything else gives None (then the cookies alone decide).
fn regex_lite(p: &str) -> Option<Box<dyn Fn(&str) -> bool + Send>> {
    enum Tok {
        Lit(char),
        End,
        Group(Vec<Vec<Tok>>),
        /// One of these ranges of characters; once, or (`+`) once or more.
        Set(Vec<(char, char)>, bool),
    }
    fn seq(c: &mut std::str::Chars, inner: bool) -> Option<Vec<Vec<Tok>>> {
        let mut alts = vec![vec![]];
        while let Some(ch) = c.next() {
            match ch {
                '\\' => alts.last_mut()?.push(Tok::Lit(c.next()?)),
                '$' => alts.last_mut()?.push(Tok::End),
                '|' => alts.push(vec![]),
                '(' => {
                    let g = seq(c, true)?;
                    alts.last_mut()?.push(Tok::Group(g));
                }
                ')' if inner => return Some(alts),
                '[' => {
                    let mut set: Vec<char> = vec![];
                    loop {
                        match c.next()? {
                            ']' => break,
                            '\\' | '^' => return None,
                            ch => set.push(ch),
                        }
                    }
                    let (mut ranges, mut i) = (vec![], 0);
                    while i < set.len() {
                        if i + 2 < set.len() && set[i + 1] == '-' {
                            ranges.push((set[i], set[i + 2]));
                            i += 3;
                        } else {
                            ranges.push((set[i], set[i]));
                            i += 1;
                        }
                    }
                    let more = c.as_str().starts_with('+');
                    if more {
                        c.next();
                    }
                    alts.last_mut()?.push(Tok::Set(ranges, more));
                }
                '.' | '*' | '+' | '?' | ']' | '{' | '}' | '^' | ')' => return None,
                ch => alts.last_mut()?.push(Tok::Lit(ch)),
            }
        }
        if inner { None } else { Some(alts) }
    }
    // Whether `toks` then `rest` match at the start of `s` (a prefix match).
    fn m(toks: &[Tok], rest: &[&[Tok]], s: &str) -> bool {
        let Some((t, more)) = toks.split_first() else {
            return match rest.split_first() {
                Some((r, rr)) => m(r, rr, s),
                None => true,
            };
        };
        match t {
            Tok::Lit(c) => s.strip_prefix(*c).is_some_and(|s| m(more, rest, s)),
            Tok::Set(ranges, plus) => {
                let ok = |c: char| ranges.iter().any(|(a, b)| (*a..=*b).contains(&c));
                let most = if *plus { usize::MAX } else { 1 };
                s.char_indices().take_while(|(_, c)| ok(*c)).take(most).any(|(i, c)| m(more, rest, &s[i + c.len_utf8()..]))
            }
            Tok::End => s.is_empty() && m(more, rest, s),
            Tok::Group(alts) => alts.iter().any(|a| {
                let mut r: Vec<&[Tok]> = vec![more];
                r.extend_from_slice(rest);
                m(a, &r, s)
            }),
        }
    }
    let p = p.strip_prefix('^')?;
    let top = seq(&mut p.chars(), false)?;
    Some(Box::new(move |u: &str| top.iter().any(|a| m(a, &[], u))))
}

fn http_json(port: u16, path: &str) -> Result<Value, String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").map_err(|e| e.to_string())?;
    let mut body = String::new();
    s.read_to_string(&mut body).map_err(|e| e.to_string())?;
    let json = body.split("\r\n\r\n").nth(1).ok_or("no body")?;
    serde_json::from_str(json).map_err(|e| e.to_string())
}

/// One DevTools command over a WebSocket to this computer's browser (no TLS, no extensions).
fn cdp(ws_url: &str, method: &str, params: Value) -> Result<Value, String> {
    let rest = ws_url.strip_prefix("ws://").ok_or("not a ws:// address")?;
    let (hostport, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).ok_or("bad address")?;
    // Only this computer's browser, never an address a page could have put there.
    if !(hostport.starts_with("127.0.0.1:") || hostport.starts_with("localhost:")) {
        return Err("not a local browser".into());
    }
    let mut s = TcpStream::connect(hostport).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(10))).ok();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: {hostport}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: bW9zYWlrLW1jcC1sb2dpbg==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
    let mut line = String::new();
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    if !line.contains(" 101 ") {
        return Err(format!("no WebSocket: {}", line.trim()));
    }
    loop {
        line.clear();
        r.read_line(&mut line).map_err(|e| e.to_string())?;
        if line == "\r\n" || line.is_empty() {
            break;
        }
    }
    let msg = json!({ "id": 1, "method": method, "params": params }).to_string();
    s.write_all(&frame(msg.as_bytes())).map_err(|e| e.to_string())?;
    // Frames until the answer to id 1 (events may come first).
    let mut buf = Vec::new();
    loop {
        let mut h = [0u8; 2];
        r.read_exact(&mut h).map_err(|e| e.to_string())?;
        let fin = h[0] & 0x80 != 0;
        let op = h[0] & 0x0f;
        let mut len = (h[1] & 0x7f) as u64;
        if len == 126 {
            let mut b = [0u8; 2];
            r.read_exact(&mut b).map_err(|e| e.to_string())?;
            len = u16::from_be_bytes(b) as u64;
        } else if len == 127 {
            let mut b = [0u8; 8];
            r.read_exact(&mut b).map_err(|e| e.to_string())?;
            len = u64::from_be_bytes(b);
        }
        if len > 64 << 20 {
            return Err("answer too big".into());
        }
        let mut payload = vec![0u8; len as usize];
        r.read_exact(&mut payload).map_err(|e| e.to_string())?;
        if op == 8 {
            return Err("the browser closed the connection".into());
        }
        if op == 9 || op == 10 {
            continue;
        }
        buf.extend_from_slice(&payload);
        if !fin {
            continue;
        }
        let v: Value = serde_json::from_slice(&buf).unwrap_or(Value::Null);
        buf.clear();
        if v["id"] == 1 {
            let _ = s.write_all(&[0x88, 0x80, 0, 0, 0, 0]);
            return match v.get("error") {
                Some(e) => Err(e.to_string()),
                None => Ok(v["result"].clone()),
            };
        }
    }
}

/// A masked text frame (a client's frames are masked).
fn frame(data: &[u8]) -> Vec<u8> {
    let mut f = vec![0x81];
    let n = data.len();
    if n < 126 {
        f.push(0x80 | n as u8);
    } else if n < 65536 {
        f.push(0x80 | 126);
        f.extend_from_slice(&(n as u16).to_be_bytes());
    } else {
        f.push(0x80 | 127);
        f.extend_from_slice(&(n as u64).to_be_bytes());
    }
    let mask: [u8; 4] = rand_mask();
    f.extend_from_slice(&mask);
    f.extend(data.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    f
}

fn rand_mask() -> [u8; 4] {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(7);
    (t ^ std::process::id().rotate_left(13)).to_le_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messenger_and_instagram_unless_experimental() {
        crate::plans::set_experimental(false);
        assert!(super::opens_for("messenger") && super::opens_for("instagram"));
        for n in ["linkedin", "tiktok", "snapchat"] {
            assert!(!super::opens_for(n), "{n}");
        }
    }

    #[test]
    fn signed_in_address() {
        let m = regex_lite(r"^https://www\.messenger\.com/(t/|e2ee/|\?|$)").unwrap();
        assert!(m("https://www.messenger.com/t/123"));
        assert!(m("https://www.messenger.com/"));
        assert!(m("https://www.messenger.com/?x=1"));
        assert!(!m("https://www.messenger.com/login/"));
        assert!(!m("https://www.facebook.com/t/1"));
        let m = regex_lite(r"^https://(www|web)\.snapchat\.com/").unwrap();
        assert!(m("https://web.snapchat.com/x"));
        let s = regex_lite(r"^https://(app\.slack\.com/client/[TE]|[a-z0-9.-]+\.slack\.com/ssb/redirect)").unwrap();
        assert!(s("https://app.slack.com/client/T012/C3") && s("https://my-team.enterprise.slack.com/ssb/redirect?x=1"));
        assert!(!s("https://app.slack.com/client/") && !s("https://slack.com/ssb/redirect") && !s("https://evil.example/a.slack.com/ssb/redirect"));
        assert!(m("https://www.snapchat.com/"));
        assert!(!m("https://accounts.snapchat.com/"));
        let m = regex_lite(r"^https://www\.tiktok\.com/(foryou|messages|@|\?|$)").unwrap();
        assert!(m("https://www.tiktok.com/@me"));
        assert!(m("https://www.tiktok.com/"));
        assert!(!m("https://www.tiktok.com/login"));
        // What it doesn't read is refused whole, never matched halfway.
        assert!(regex_lite(r"^https://x\.com/.*").is_none() && regex_lite(r"^https://x\.com/[^a]").is_none());
    }

    #[test]
    fn cookies_picked() {
        let ask = Ask {
            url: "https://www.messenger.com/login/".into(),
            user_agent: None,
            done_url: None,
            cookies: vec![("c_user".into(), "messenger.com".into(), true), ("xs".into(), "messenger.com".into(), true), ("sb".into(), "messenger.com".into(), false)],
        };
        let jar = vec![json!({"name":"c_user","domain":".messenger.com","value":"1"}), json!({"name":"xs","domain":".facebook.com","value":"2"})];
        assert!(ask.values(&jar).is_none(), "xs from another site isn't taken");
        let jar = vec![json!({"name":"c_user","domain":".messenger.com","value":"1"}), json!({"name":"xs","domain":".messenger.com","value":"2"})];
        let v = ask.values(&jar).unwrap();
        assert_eq!(v["xs"], "2");
        assert!(!v.contains_key("sb"));
    }
}
