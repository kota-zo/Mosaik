//! One engine per data folder. The first mosaik-mcp to start holds `engine.lock` and opens a
//! local control port (127.0.0.1, a random port and token in `control.json`, readable by this
//! user only); the others (a second AI client, the CLI's `call`/`script`, the user's own
//! scripts) send it their tool calls instead of opening the engine twice.
//!
//! Protocol: one JSON line per request, `{"token", "tool", "arguments", "via", "key_shown",
//! "confirmed", "incoming"}`, answered by one JSON line, the tool's result (`{"content": [...],
//! "isError": bool}`). The caller's context goes with each call: how it came (stdio, HTTP, REST,
//! remote), whether it may see the licence key, whether the user said yes to this very call (or
//! is the caller, the CLI), and whether an incoming message is behind it, with what its rule
//! allows. Nothing is granted that the caller didn't have.
//!
//! control.json also says which version and build runs the engine, so that a newer mosaik-mcp
//! relaying to an older one says so instead of answering what the older one understands.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use crate::server::Server;

fn control_file(dir: &Path) -> PathBuf {
    dir.join("control.json")
}

/// The engine's lock, held for as long as this process runs the engine. None: another
/// process runs it.
pub fn take_lock(dir: &Path) -> Option<File> {
    // The folder can't be made or written: that is no engine running elsewhere (waiting for one
    // would wait forever), so it ends here and says why.
    let opened = crate::fsx::private_dir(dir).and_then(|_| File::options().create(true).truncate(false).write(true).open(dir.join("engine.lock")));
    let f = match opened {
        Ok(f) => f,
        Err(e) => {
            eprintln!("mosaik-mcp: the data folder {} can't be used: {e}", dir.display());
            log::error!("the data folder {} can't be used: {e}", dir.display());
            std::process::exit(1);
        }
    };
    match f.try_lock() {
        Ok(()) => Some(f),
        Err(std::fs::TryLockError::WouldBlock) => None,
        Err(std::fs::TryLockError::Error(e)) => {
            eprintln!("mosaik-mcp: the data folder's lock can't be taken ({}): {e}", dir.display());
            std::process::exit(1);
        }
    }
}

static ROLE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// What this process is, written in control.json for `daemon status` and doctor: "service" (the
/// background service), "daemon", "http" or "stdio".
pub fn set_role(role: &'static str) {
    let _ = ROLE.set(role);
}

/// Whether a mosaik-mcp runs the engine on this folder and answers on its control port.
pub fn alive(dir: &Path) -> bool {
    let Some((port, _)) = endpoint(dir) else { return false };
    std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(500)).is_ok()
}

fn token() -> String {
    let mut b = [0u8; 24];
    let _ = getrandom::getrandom(&mut b);
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Opens the control port and serves it (runs until the process ends).
pub async fn serve(dir: PathBuf, server: Server) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let token = token();
    let file = control_file(&dir);
    let body = json!({ "port": port, "token": token, "pid": std::process::id(), "role": ROLE.get().copied().unwrap_or("stdio"), "version": env!("CARGO_PKG_VERSION"), "build": build_id() }).to_string();
    crate::fsx::write_private(&file, body.as_bytes())?;
    loop {
        let (stream, _) = listener.accept().await?;
        let (server, token) = (server.clone(), token.clone());
        tokio::spawn(async move {
            let (r, mut w) = stream.into_split();
            // A request is one line, at most 200 MB (a 140 MB REST body, a file in base64, fits).
            let mut lines = tokio::io::BufReader::new(tokio::io::AsyncReadExt::take(r, 200 << 20)).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let req: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
                let answer = if !crate::http::same(req["token"].as_str().unwrap_or_default(), &token) {
                    json!({ "content": [{ "type": "text", "text": "bad token" }], "isError": true })
                } else if req["tool"] == "__remote" {
                    // The CLI's `remote approve | clients | revoke` (never an MCP tool).
                    crate::remote::control(&req["arguments"], server.local_core())
                } else {
                    let args = req["arguments"].as_object().cloned().unwrap_or_default();
                    let r = server_for(&server, &req).run_tool(req["tool"].as_str().unwrap_or_default(), args).await;
                    serde_json::to_value(r).unwrap_or(Value::Null)
                };
                if w.write_all(format!("{answer}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        });
    }
}

fn endpoint(dir: &Path) -> Option<(u16, String)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(control_file(dir)).ok()?).ok()?;
    Some((v["port"].as_u64()? as u16, v["token"].as_str()?.to_string()))
}

/// Who is behind a call sent to the engine's process.
#[derive(Clone, Debug)]
pub struct Ctx {
    pub via: crate::plans::Via,
    /// May see the licence key and Stripe's page (server.rs shows_key).
    pub key_shown: bool,
    /// The user said yes to this call, or made it themselves (the CLI).
    pub confirmed: bool,
    /// An incoming message is behind it: what its rule allows (guard.rs incoming_allow).
    pub incoming: Option<Vec<String>>,
}

impl Ctx {
    /// The user at the terminal: the CLI's own commands.
    pub fn cli() -> Ctx {
        Ctx { via: crate::plans::Via::Local, key_shown: true, confirmed: true, incoming: None }
    }
}

/// The server a relayed call runs on: the caller's context, never more.
fn server_for(server: &Server, req: &Value) -> Server {
    let via = crate::plans::Via::parse(req["via"].as_str().unwrap_or(""));
    // The licence key: only to a caller that may see it where it is.
    let mut s = server.via(via).key_shown(req["key_shown"] == true);
    // A yes asked there (or the CLI): not asked again, and a script may do what it was allowed.
    if req["confirmed"] == true {
        s = s.confirmed();
    }
    // An incoming message is behind it: the same limits as there.
    if let Some(a) = req["incoming"].as_array() {
        s = s.triggered(a.iter().filter_map(Value::as_str).map(str::to_string).collect());
    }
    s
}

/// What identifies this build: its version, and the program file's size and time (two builds of
/// one version differ).
pub fn build_id() -> String {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let m = std::env::current_exe().and_then(std::fs::metadata);
        let (len, t) = m.map(|m| (m.len(), m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()))).unwrap_or((0, 0));
        format!("{}-{len:x}-{t:x}", env!("CARGO_PKG_VERSION"))
    })
    .clone()
}

/// The process that runs the engine on this folder, when it isn't this build: (pid, its version
/// or "" for one too old to say, whether it is older than this one).
pub fn other_engine(dir: &Path) -> Option<(u64, String, bool)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(control_file(dir)).ok()?).ok()?;
    let pid = v["pid"].as_u64().unwrap_or(0);
    if pid == u64::from(std::process::id()) {
        return None;
    }
    let version = v["version"].as_str().unwrap_or("").to_string();
    if v["build"].as_str() == Some(build_id().as_str()) {
        return None;
    }
    let older = version.is_empty() || newer(env!("CARGO_PKG_VERSION"), &version);
    Some((pid, version, older))
}

/// Whether version `a` is after `b`, in SemVer's order: 1.2.10 after 1.2.9, a release after
/// its pre-releases (1.0.0 after 1.0.0-rc.2), rc.10 after rc.9; the build (+…) doesn't count.
pub fn newer(a: &str, b: &str) -> bool {
    semver_cmp(a, b) == std::cmp::Ordering::Greater
}

pub fn semver_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let split = |v: &str| {
        let v = v.trim().trim_start_matches('v').split('+').next().unwrap_or("").to_string();
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c.to_string(), p.to_string()),
            None => (v, String::new()),
        };
        let mut n = core.split('.').map(|x| x.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
        n.resize(3, 0);
        (n, pre)
    };
    let ((x, p), (y, q)) = (split(a), split(b));
    match x.cmp(&y) {
        Ordering::Equal => {}
        o => return o,
    }
    match (p.is_empty(), q.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    let (p, q): (Vec<&str>, Vec<&str>) = (p.split('.').collect(), q.split('.').collect());
    for (i, j) in p.iter().zip(&q) {
        let o = match (i.parse::<u64>(), j.parse::<u64>()) {
            (Ok(i), Ok(j)) => i.cmp(&j),
            // Numbers come before words.
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            _ => i.cmp(j),
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    p.len().cmp(&q.len())
}

/// For the AI: the engine runs in another build, what that means and what to do (None: this one).
pub fn other_engine_note(dir: &Path) -> Option<String> {
    let (pid, version, older) = other_engine(dir)?;
    let v = if version.is_empty() { "an old version".to_string() } else { format!("version {version}") };
    Some(if older {
        format!("The mosaik-mcp that runs the engine on this data folder (pid {pid}, {v}) is older than this one ({}): its answers may not match these tools. Tell the user: stop it (mosaik-mcp daemon stop if it is the background service, or close the AI app that started it), or restart this AI app, so that the new version runs the engine.", env!("CARGO_PKG_VERSION"))
    } else {
        format!("The mosaik-mcp that runs the engine on this data folder (pid {pid}, {v}) is another build than this one ({}). If answers look wrong, tell the user to restart the AI apps that use Mosaik, or mosaik-mcp daemon stop then start.", env!("CARGO_PKG_VERSION"))
    })
}

/// A tool call sent to the process that runs the engine (blocking), by the user at the terminal
/// (the CLI). The answer is the tool's result as JSON.
pub fn request(dir: &Path, tool: &str, arguments: Value, timeout: Duration) -> Result<Value, String> {
    request_full(dir, tool, arguments, &Ctx::cli(), timeout)
}

/// The same, for a lookup made on behalf of an agent's call (a chat's name or network): read only,
/// nothing confirmed.
pub fn lookup(dir: &Path, tool: &str, arguments: Value, timeout: Duration) -> Result<Value, String> {
    request_full(dir, tool, arguments, &Ctx { via: crate::plans::Via::Local, key_shown: false, confirmed: false, incoming: None }, timeout)
}

/// The same, with the caller's context.
pub fn request_full(dir: &Path, tool: &str, arguments: Value, ctx: &Ctx, timeout: Duration) -> Result<Value, String> {
    // The engine's process may still be writing control.json: a few tries.
    let mut tries = 0;
    let (port, token) = loop {
        match endpoint(dir) {
            Some(e) => break e,
            None if tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(250));
            }
            None => return Err("the mosaik-mcp that runs the engine has no control port yet".into()),
        }
    };
    // Nothing sent yet: an address that no longer answers (the engine's process started again
    // on another port) is looked up again, for a couple of seconds.
    let (mut port, mut token) = (port, token);
    let mut tries = 0;
    let stream = loop {
        match std::net::TcpStream::connect(("127.0.0.1", port)) {
            Ok(s) => break s,
            Err(e) if tries >= 8 => return Err(format!("can't reach the running mosaik-mcp: {e}")),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(250));
                if let Some(e) = endpoint(dir) {
                    (port, token) = e;
                }
            }
        }
    };
    stream.set_read_timeout(Some(timeout)).ok();
    let mut w = stream.try_clone().map_err(|e| e.to_string())?;
    let req = json!({ "token": token, "tool": tool, "arguments": arguments, "via": ctx.via.as_str(), "key_shown": ctx.key_shown, "confirmed": ctx.confirmed, "incoming": ctx.incoming });
    w.write_all(format!("{req}\n").as_bytes()).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| format!("bad answer from the running mosaik-mcp: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("1.2.10", "1.2.9") && newer("1.0.0", "0.9.9") && !newer("1.0.0", "1.0.0") && !newer("0.9.0", "1.0.0"));
        // Pre-releases: before their release, numbers as numbers.
        assert!(newer("1.0.0", "1.0.0-rc.1") && !newer("1.0.0-rc.1", "1.0.0"));
        assert!(newer("1.0.0-rc.10", "1.0.0-rc.9") && newer("1.0.0-beta.1", "1.0.0-alpha.3") && newer("1.0.0-rc.1", "1.0.0-rc"));
        assert!(!newer("1.0.0+abc", "1.0.0") && newer("1.0.1-rc.1", "1.0.0"));
    }

    #[test]
    fn an_older_engine_is_told() {
        let d = std::env::temp_dir().join(format!("mosaik-ctl-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // Ours: nothing to say.
        std::fs::write(d.join("control.json"), json!({ "pid": std::process::id(), "port": 1, "token": "x" }).to_string()).unwrap();
        assert!(other_engine(&d).is_none());
        // One that writes no version: older.
        std::fs::write(d.join("control.json"), json!({ "pid": 1, "port": 1, "token": "x" }).to_string()).unwrap();
        let (pid, v, older) = other_engine(&d).unwrap();
        assert!(pid == 1 && v.is_empty() && older);
        assert!(other_engine_note(&d).unwrap().contains("older"));
        // The same build in another process: nothing.
        std::fs::write(d.join("control.json"), json!({ "pid": 1, "port": 1, "token": "x", "version": env!("CARGO_PKG_VERSION"), "build": build_id() }).to_string()).unwrap();
        assert!(other_engine(&d).is_none());
        // A newer one.
        std::fs::write(d.join("control.json"), json!({ "pid": 1, "port": 1, "token": "x", "version": "999.0.0", "build": "b" }).to_string()).unwrap();
        assert!(!other_engine(&d).unwrap().2);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A relayed call keeps its caller's context: not confirmed unless it was, an incoming
    /// message's limits kept, the key only when it may be seen.
    #[test]
    fn relayed_calls_keep_their_context() {
        let base = Server::relay(std::env::temp_dir());
        let s = server_for(&base, &json!({ "via": "stdio" }));
        assert!(!s.is_confirmed() && !s.shows_key());
        let s = server_for(&base, &json!({ "via": "stdio", "confirmed": true, "key_shown": true }));
        assert!(s.is_confirmed() && s.shows_key());
        let s = server_for(&base, &json!({ "via": "http", "incoming": ["(incoming)"] }));
        assert!(s.incoming_block("call", &json!({ "action": "start" }).as_object().cloned().unwrap()).is_some());
        assert!(s.incoming_block("automations", &json!({ "action": "set" }).as_object().cloned().unwrap()).is_some());
    }
}
