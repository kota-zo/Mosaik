//! `mosaik-mcp daemon install | uninstall | status`: the engine started with the computer, so the
//! accounts stay connected (and the remote MCP reachable) without a terminal open.
//!
//! - Linux: a systemd user service (~/.config/systemd/user), restarted on failure. It runs while
//!   the user is signed in; `loginctl enable-linger` keeps it running without a session (not done
//!   here: it is the user's choice, and the system keyring often stays locked until they sign in).
//! - macOS: a LaunchAgent (~/Library/LaunchAgents), started at login, restarted on failure.
//! - Windows: the user's Run key (started at sign-in, no administrator rights), and a small
//!   supervisor without a console window that restarts the daemon on failure.
//!
//! The service runs this very binary by its absolute path, on the same data folder, and logs to
//! `<data>/logs/daemon.log` (owner-only, rotated at 5 MB). One service per data folder: the
//! default folder's is `mosaik-mcp`, any other's `mosaik-mcp-<8 hex digits of its path>`.
//!
//! The npm package keeps each version's binary in its own cache folder and deletes the old ones
//! after an update: when a newer mosaik-mcp started by npx finds the service pointing at another
//! binary, it rewrites the service with its own path (`follow`), and restarts it if the old
//! binary is gone.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

/// What the service runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub exe: PathBuf,
    pub data: PathBuf,
    /// `mosaik-mcp`, or `mosaik-mcp-<hash>` for another data folder.
    pub name: String,
    /// With the networks still in beta (`mosaik-mcp --experimental daemon install`): the service
    /// runs the engine for the AI apps, so it is the one that offers them.
    pub experimental: bool,
}

impl Spec {
    pub fn new(exe: PathBuf, data: PathBuf) -> Spec {
        let name = name_for(&data);
        Spec { exe, data, name, experimental: false }
    }

    /// For this binary and this data folder (made absolute).
    pub fn here(data: &Path) -> Result<Spec, String> {
        let exe = std::env::current_exe().map_err(|e| format!("can't find this program's path: {e}"))?;
        let exe = exe.canonicalize().unwrap_or(exe);
        crate::fsx::private_dir(data).map_err(|e| e.to_string())?;
        let data = data.canonicalize().unwrap_or_else(|_| data.to_path_buf());
        Ok(Spec { experimental: crate::plans::experimental(), ..Spec::new(exe, data) })
    }

    /// The arguments after the program.
    pub fn args(&self) -> Vec<String> {
        let mut a = vec!["--data-dir".into(), self.data.to_string_lossy().into_owned()];
        if self.experimental {
            a.push(EXPERIMENTAL_FLAG.into());
        }
        a.extend(["daemon".into(), "--service".into()]);
        a
    }

    pub fn label(&self) -> String {
        format!("com.mosaik.{}", self.name.replace("mosaik-mcp", "mcp"))
    }
}

const EXPERIMENTAL_FLAG: &str = "--experimental";

/// The service's name for a data folder.
pub fn name_for(data: &Path) -> String {
    let default = crate::core::data_dir_default();
    let same = |a: &Path, b: &Path| a.canonicalize().ok().zip(b.canonicalize().ok()).map_or(a == b, |(x, y)| x == y);
    if same(data, &default) {
        return "mosaik-mcp".into();
    }
    let h = Sha256::digest(data.to_string_lossy().as_bytes());
    format!("mosaik-mcp-{}", h.iter().take(4).map(|b| format!("{b:02x}")).collect::<String>())
}

// ---- The files ----

/// One argument of a systemd command line, quoted (systemd.syntax: "…" with \\ and \", and %
/// doubled since it introduces specifiers).
fn systemd_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '%' => out.push_str("%%"),
            '$' => out.push_str("$$"),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The systemd user unit.
pub fn systemd_unit(s: &Spec) -> String {
    let cmd = std::iter::once(s.exe.to_string_lossy().into_owned()).chain(s.args()).map(|a| systemd_quote(&a)).collect::<Vec<_>>().join(" ");
    format!(
        "# Made by `mosaik-mcp daemon install`; `mosaik-mcp daemon uninstall` removes it.
[Unit]
Description=Mosaik MCP: your messaging accounts kept connected for your AI apps
Documentation=https://github.com/kota-zo/Mosaik/tree/main/rust/mosaik-mcp
# The user manager may not know the network targets: ordering only, and the engine reconnects by
# itself when the network comes back.
After=network.target network-online.target

[Service]
Type=simple
ExecStart={cmd}
Restart=on-failure
RestartSec=10
# Its log: {log} (owner-only, rotated at 5 MB).
UMask=0077
NoNewPrivileges=true

[Install]
WantedBy=default.target
",
        log = log_path(&s.data).display()
    )
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// The macOS LaunchAgent.
pub fn launchd_plist(s: &Spec) -> String {
    let args = std::iter::once(s.exe.to_string_lossy().into_owned()).chain(s.args()).map(|a| format!("    <string>{}</string>", xml(&a))).collect::<Vec<_>>().join("\n");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- Made by `mosaik-mcp daemon install`; `mosaik-mcp daemon uninstall` removes it. -->
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{label}</string>
  <key>ProgramArguments</key>
  <array>
{args}
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ThrottleInterval</key>
  <integer>10</integer>
  <key>ProcessType</key>
  <string>Background</string>
  <key>Umask</key>
  <integer>63</integer>
  <key>StandardOutPath</key>
  <string>/dev/null</string>
  <key>StandardErrorPath</key>
  <string>/dev/null</string>
</dict>
</plist>
"#,
        label = xml(&s.label()),
    )
}

/// One Windows command-line argument, quoted as CommandLineToArgvW reads it.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_quote(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '"']) {
        return a.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in a.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            c => {
                out.push_str(&"\\".repeat(slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

/// The command in the Run key.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn windows_command(s: &Spec) -> String {
    std::iter::once(s.exe.to_string_lossy().into_owned()).chain(s.args()).map(|a| windows_quote(&a)).collect::<Vec<_>>().join(" ")
}

#[cfg_attr(not(windows), allow(dead_code))]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

fn systemd_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("systemd").join("user")
}

fn unit_file(s: &Spec) -> PathBuf {
    if cfg!(target_os = "macos") { home().join("Library/LaunchAgents").join(format!("{}.plist", s.label())) } else { systemd_dir().join(format!("{}.service", s.name)) }
}

/// The program a service file runs, as written in it.
pub fn exe_in(file_body: &str) -> Option<PathBuf> {
    if let Some(line) = file_body.lines().find_map(|l| l.strip_prefix("ExecStart=")) {
        // The first quoted argument, unescaped.
        let rest = line.strip_prefix('"')?;
        let mut out = String::new();
        let mut it = rest.chars();
        while let Some(c) = it.next() {
            match c {
                '\\' => out.push(it.next()?),
                '%' => {
                    it.next();
                    out.push('%');
                }
                '$' => {
                    it.next();
                    out.push('$');
                }
                '"' => return Some(PathBuf::from(out)),
                c => out.push(c),
            }
        }
        return None;
    }
    // The plist: the first <string> of ProgramArguments.
    let after = file_body.split("<key>ProgramArguments</key>").nth(1)?;
    let s = after.split("<string>").nth(1)?.split("</string>").next()?;
    Some(PathBuf::from(s.replace("&apos;", "'").replace("&quot;", "\"").replace("&gt;", ">").replace("&lt;", "<").replace("&amp;", "&")))
}

/// The program a Run-key command runs.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn exe_in_command(cmd: &str) -> Option<PathBuf> {
    let cmd = cmd.trim();
    if let Some(rest) = cmd.strip_prefix('"') {
        return rest.split('"').next().map(PathBuf::from);
    }
    cmd.split_whitespace().next().map(PathBuf::from)
}

// ---- Running commands ----

fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(cmd).args(args).output().map_err(|e| format!("{cmd}: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() { Ok(text) } else { Err(format!("{cmd} {}: {}", args.join(" "), text.trim())) }
}

#[cfg(target_os = "macos")]
fn gui_domain() -> String {
    // SAFETY: getuid has no preconditions.
    format!("gui/{}", unsafe { libc::getuid() })
}

/// What is installed for this data folder.
#[derive(Debug, Default)]
pub struct Status {
    pub installed: bool,
    /// Its file (or the registry value).
    pub file: String,
    /// The program it runs.
    pub exe: Option<PathBuf>,
    /// Running now (None: unknown).
    pub running: Option<bool>,
    /// What the system says, in a few words.
    pub detail: String,
}

/// The Run key's value, if set.
#[cfg(windows)]
fn windows_value(s: &Spec) -> Option<String> {
    let out = run("reg", &["query", RUN_KEY, "/v", &s.name]).ok()?;
    let line = out.lines().find(|l| l.trim_start().starts_with(&s.name))?;
    let (_, after) = line.split_once("REG_SZ")?;
    Some(after.trim().to_string())
}

pub fn status(data: &Path) -> Status {
    let Ok(s) = Spec::here(data) else { return Status::default() };
    let up = engine_up(data);
    #[cfg(windows)]
    {
        let v = windows_value(&s);
        return Status {
            installed: v.is_some(),
            file: format!(r"{RUN_KEY}\{}", s.name),
            exe: v.as_deref().and_then(exe_in_command),
            running: Some(up && running_role(data).as_deref() == Some("service")),
            detail: String::new(),
        };
    }
    #[cfg(not(windows))]
    {
        let file = unit_file(&s);
        let body = std::fs::read_to_string(&file).ok();
        let mut st = Status { installed: body.is_some(), file: file.display().to_string(), exe: body.as_deref().and_then(exe_in), ..Default::default() };
        if !st.installed {
            return st;
        }
        #[cfg(target_os = "macos")]
        {
            let r = run("launchctl", &["print", &format!("{}/{}", gui_domain(), s.label())]);
            st.running = Some(r.as_ref().is_ok_and(|t| t.contains("state = running")));
            st.detail = if r.is_ok() { "loaded".into() } else { "not loaded".into() };
        }
        #[cfg(not(target_os = "macos"))]
        {
            let unit = format!("{}.service", s.name);
            let active = run("systemctl", &["--user", "is-active", &unit]).unwrap_or_else(|e| e.rsplit(": ").next().unwrap_or("").to_string());
            let enabled = run("systemctl", &["--user", "is-enabled", &unit]).unwrap_or_else(|e| e.rsplit(": ").next().unwrap_or("").to_string());
            st.running = Some(active.trim() == "active");
            st.detail = format!("{}, {}", active.trim(), enabled.trim());
        }
        let _ = up;
        st
    }
}

/// Whether a mosaik-mcp runs the engine on this folder now (its control port answers).
pub fn engine_up(data: &Path) -> bool {
    crate::control::alive(data)
}

/// What the mosaik-mcp that runs the engine is: "service", "daemon", "stdio", "http".
pub fn running_role(data: &Path) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(data.join("control.json")).ok()?).ok()?;
    v["role"].as_str().map(str::to_string)
}

/// Installs and starts the service. The message to show.
pub fn install(data: &Path) -> Result<String, String> {
    let s = Spec::here(data)?;
    write_and_start(&s)?;
    Ok(s.name)
}

fn write_and_start(s: &Spec) -> Result<(), String> {
    #[cfg(windows)]
    {
        run("reg", &["add", RUN_KEY, "/v", &s.name, "/t", "REG_SZ", "/d", &windows_command(s), "/f"])?;
        // The supervisor, even when an AI app's engine holds the folder now: its daemon waits
        // for the folder and takes over when that app closes. Not twice.
        if !supervisor_up(&s.data) {
            spawn_detached(&s.exe, &s.args())?;
        }
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        let file = unit_file(s);
        let body = if cfg!(target_os = "macos") { launchd_plist(s) } else { systemd_unit(s) };
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::write(&file, body).map_err(|e| format!("{}: {e}", file.display()))?;
        #[cfg(target_os = "macos")]
        {
            let domain = gui_domain();
            let _ = run("launchctl", &["bootout", &format!("{domain}/{}", s.label())]);
            run("launchctl", &["bootstrap", &domain, &file.to_string_lossy()]).or_else(|_| run("launchctl", &["load", "-w", &file.to_string_lossy()]))?;
        }
        #[cfg(not(target_os = "macos"))]
        {
            let unit = format!("{}.service", s.name);
            run("systemctl", &["--user", "daemon-reload"])?;
            // By name; by its path when systemd doesn't look where it is (HOME not the session's).
            run("systemctl", &["--user", "enable", "--now", &unit]).or_else(|e| run("systemctl", &["--user", "enable", "--now", &file.to_string_lossy()]).map_err(|_| e))?;
        }
        Ok(())
    }
}

/// Stops and removes the service.
pub fn uninstall(data: &Path) -> Result<bool, String> {
    let s = Spec::here(data)?;
    #[cfg(windows)]
    {
        let had = windows_value(&s).is_some();
        if had {
            run("reg", &["delete", RUN_KEY, "/v", &s.name, "/f"])?;
        }
        // The supervisor first (it would start the daemon again), with its daemon.
        // Only a supervisor that is still running (it holds its lock) and is this program: a pid
        // Windows gave to another program since is left alone.
        if let Some(pid) = std::fs::read_to_string(s.data.join("daemon-supervisor.pid")).ok().and_then(|p| p.trim().parse::<u32>().ok())
            && supervisor_up(&s.data)
            && is_this_program(pid, &s.exe)
        {
            let _ = run("taskkill", &["/PID", &pid.to_string(), "/T", "/F"]);
        }
        let _ = std::fs::remove_file(s.data.join("daemon-supervisor.pid"));
        return Ok(had);
    }
    #[cfg(not(windows))]
    {
        let file = unit_file(&s);
        if !file.exists() {
            return Ok(false);
        }
        // Stopped for sure before its file goes: a service still loaded without its file can't
        // be stopped by name any more.
        #[cfg(target_os = "macos")]
        {
            let target = format!("{}/{}", gui_domain(), s.label());
            let stop = run("launchctl", &["bootout", &target]).or_else(|_| run("launchctl", &["unload", "-w", &file.to_string_lossy()]));
            if let Err(e) = stop
                && run("launchctl", &["print", &target]).is_ok()
            {
                return Err(format!("the service is still loaded ({e}); nothing was removed"));
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let unit = format!("{}.service", s.name);
            if let Err(e) = run("systemctl", &["--user", "disable", "--now", &unit])
                && run("systemctl", &["--user", "is-active", "--quiet", &unit]).is_ok()
            {
                return Err(format!("the service is still running ({e}); nothing was removed"));
            }
        }
        std::fs::remove_file(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        #[cfg(not(target_os = "macos"))]
        let _ = run("systemctl", &["--user", "daemon-reload"]);
        Ok(true)
    }
}

/// The version of an npm cache folder ("0.2.0-linux-x64" → 0.2.0), None for any other name.
pub(crate) fn folder_version(name: &str) -> Option<String> {
    let (rest, _arch) = name.rsplit_once('-')?;
    let (version, os) = rest.rsplit_once('-')?;
    let numbers: Vec<&str> = version.splitn(3, '.').collect();
    let ok = matches!(os, "linux" | "darwin" | "win32") && numbers.len() == 3 && numbers[..2].iter().all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) && numbers[2].starts_with(|c: char| c.is_ascii_digit());
    ok.then(|| version.to_string())
}

/// Whether version a comes after b (major.minor.patch, then a release after its pre-releases),
/// as the npm wrapper orders them.
pub(crate) fn newer(a: &str, b: &str) -> bool {
    let parse = |v: &str| {
        let mut it = v.splitn(3, '.');
        let major = it.next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        let minor = it.next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        let rest = it.next().unwrap_or("");
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        (major, minor, rest[..digits].parse::<u64>().unwrap_or(0), rest[digits..].to_string())
    };
    let (x, y) = (parse(a), parse(b));
    if (x.0, x.1, x.2) != (y.0, y.1, y.2) {
        return (x.0, x.1, x.2) > (y.0, y.1, y.2);
    }
    match (x.3.is_empty(), y.3.is_empty()) {
        _ if x.3 == y.3 => false,
        (true, _) => true,
        (_, true) => false,
        _ => x.3 > y.3,
    }
}

/// After an npm update: the service still points at the old version's binary. Rewritten to run
/// this one; restarted when the old binary is gone (npm's wrapper keeps the newest older version, deletes the rest). Only
/// for a binary started by the npm wrapper: a binary the user placed themselves stays theirs.
pub fn follow(data: &Path) {
    if std::env::var("MOSAIK_MCP_VIA_NPX").as_deref() != Ok("1") {
        return;
    }
    let st = status(data);
    let Ok(s) = Spec::here(data) else { return };
    let Some(old) = st.exe.filter(|_| st.installed) else { return };
    if old == s.exe {
        return;
    }
    // Both in the npm wrapper's cache (…/mosaik-mcp/<version>-<platform>/mosaik-mcp).
    let cache = |p: &Path| p.parent().and_then(Path::parent).map(Path::to_path_buf);
    if cache(&old) != cache(&s.exe) {
        return;
    }
    // Never back to an older version: an older one run on purpose (npx mosaik-mcp@0.1.0) leaves
    // the service on the newer one.
    let version = |p: &Path| p.parent().and_then(Path::file_name).and_then(|n| n.to_str()).and_then(folder_version);
    match (version(&old), version(&s.exe)) {
        (Some(o), Some(n)) if newer(&n, &o) => {}
        _ => return,
    }
    // What the user installed it with stays: this app may have been started without it.
    #[cfg(windows)]
    let kept = windows_value(&s);
    #[cfg(not(windows))]
    let kept = std::fs::read_to_string(unit_file(&s)).ok();
    let s = Spec { experimental: kept.is_some_and(|b| b.contains(EXPERIMENTAL_FLAG)), ..s };
    let gone = !old.exists();
    log::info!("the background service ran {}; it now runs {}", old.display(), s.exe.display());
    #[cfg(windows)]
    {
        let _ = run("reg", &["add", RUN_KEY, "/v", &s.name, "/t", "REG_SZ", "/d", &windows_command(&s), "/f"]);
        if gone && !engine_up(data) {
            let _ = spawn_detached(&s.exe, &s.args());
        }
    }
    #[cfg(not(windows))]
    {
        let file = unit_file(&s);
        let body = if cfg!(target_os = "macos") { launchd_plist(&s) } else { systemd_unit(&s) };
        if let Err(e) = std::fs::write(&file, body) {
            log::warn!("the background service couldn't follow the update ({}): {e}", file.display());
            return;
        }
        #[cfg(target_os = "macos")]
        if gone {
            let domain = gui_domain();
            let _ = run("launchctl", &["bootout", &format!("{domain}/{}", s.label())]);
            if let Err(e) = run("launchctl", &["bootstrap", &domain, &file.to_string_lossy()]) {
                log::warn!("the background service couldn't be started again after the update: {e} (mosaik-mcp daemon install)");
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            if let Err(e) = run("systemctl", &["--user", "daemon-reload"]) {
                log::warn!("systemd didn't read the service again after the update: {e}");
            }
            if gone && let Err(e) = run("systemctl", &["--user", "--no-block", "restart", &format!("{}.service", s.name)]) {
                log::warn!("the background service couldn't be started again after the update: {e} (mosaik-mcp daemon install)");
            }
        }
    }
}

// ---- Windows: no console window, restarted on failure ----

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The supervisor's lock (Windows): held by the running supervisor, None when another holds it.
pub fn supervisor_lock(data: &Path) -> Option<std::fs::File> {
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data.join("daemon-supervisor.lock")).ok()?;
    f.try_lock().ok()?;
    Some(f)
}

/// Whether a supervisor runs on this folder (it holds the lock).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn supervisor_up(data: &Path) -> bool {
    data.join("daemon-supervisor.lock").exists() && supervisor_lock(data).is_none()
}

/// Whether process `pid` runs this program (Windows: its image name, from tasklist).
#[cfg(windows)]
fn is_this_program(pid: u32, exe: &Path) -> bool {
    let Some(name) = exe.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return false };
    Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .ok()
        .is_some_and(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains(&format!("\"{name}\"")))
}

/// Starts `exe args` in the background, without a console window.
#[cfg(windows)]
pub fn spawn_detached(exe: &Path, args: &[String]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    Command::new(exe)
        .args(args)
        .env("MOSAIK_MCP_SERVICE_STAGE", "supervisor")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// `daemon --service` on Windows. Started from the Run key it has a console: it starts itself
/// again without one and ends. That copy supervises: it runs the daemon (a third copy, also
/// windowless), and starts it again after a failure (10 s, up to 5 min apart). Some(code): this
/// process is done; None: this process is the daemon itself.
#[cfg(windows)]
pub fn windows_stage(data: &Path) -> Option<i32> {
    use std::os::windows::process::CommandExt;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = std::env::current_exe().ok()?;
    match std::env::var("MOSAIK_MCP_SERVICE_STAGE").as_deref() {
        Ok("daemon") => None,
        Ok("supervisor") => {
            // One supervisor per folder: its lock says it runs (held until it exits).
            let Some(_lock) = supervisor_lock(data) else { return Some(0) };
            let _ = std::fs::write(data.join("daemon-supervisor.pid"), std::process::id().to_string());
            let mut wait = 10u64;
            loop {
                let started = std::time::Instant::now();
                let status = Command::new(&exe).args(&args).env("MOSAIK_MCP_SERVICE_STAGE", "daemon").creation_flags(CREATE_NO_WINDOW).status();
                match status {
                    Ok(s) if s.success() => return Some(0),
                    _ => {}
                }
                if started.elapsed().as_secs() > 600 {
                    wait = 10;
                }
                std::thread::sleep(std::time::Duration::from_secs(wait));
                wait = (wait * 2).min(300);
            }
        }
        _ => Some(if spawn_detached(&exe, &args).is_ok() { 0 } else { 1 }),
    }
}

// ---- The daemon's log ----

pub fn log_path(data: &Path) -> PathBuf {
    data.join("logs").join("daemon.log")
}

/// The service's log: a file of the data folder, owner-only, rotated at 5 MB (one old copy,
/// daemon.log.1). On Unix stderr points at it too, so nothing written there is lost.
pub struct LogFile {
    path: PathBuf,
    /// None only while rotating (Windows can't rename a file that is open).
    file: Option<std::fs::File>,
    written: u64,
    /// stderr points at it (the service; not in tests).
    stderr: bool,
}

pub const LOG_MAX: u64 = 5 << 20;

impl LogFile {
    pub fn open(path: PathBuf) -> std::io::Result<LogFile> {
        if let Some(d) = path.parent() {
            crate::fsx::private_dir(d)?;
        }
        let file = Self::open_file(&path)?;
        let written = file.metadata().map(|m| m.len()).unwrap_or(0);
        let mut l = LogFile { path, file: Some(file), written, stderr: true };
        l.point_stderr();
        Ok(l)
    }

    fn open_file(path: &Path) -> std::io::Result<std::fs::File> {
        let mut o = std::fs::OpenOptions::new();
        o.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let f = o.open(path)?;
        // A file left by an older version with wider rights.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        Ok(f)
    }

    #[cfg(unix)]
    fn point_stderr(&mut self) {
        use std::os::fd::AsRawFd;
        if let Some(f) = self.file.as_ref().filter(|_| self.stderr) {
            // SAFETY: dup2 onto descriptor 2, which this process owns.
            unsafe { libc::dup2(f.as_raw_fd(), 2) };
        }
    }

    #[cfg(not(unix))]
    fn point_stderr(&mut self) {}

    fn rotate(&mut self) -> std::io::Result<()> {
        let old = self.path.with_extension("log.1");
        let _ = std::fs::remove_file(&old);
        self.file = None;
        let moved = std::fs::rename(&self.path, &old);
        self.file = Some(Self::open_file(&self.path)?);
        moved?;
        self.written = 0;
        self.point_stderr();
        Ok(())
    }
}

impl Write for LogFile {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.written + buf.len() as u64 > LOG_MAX {
            let _ = self.rotate();
        }
        let Some(f) = self.file.as_mut() else { return Ok(buf.len()) };
        let n = f.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.as_mut().map_or(Ok(()), |f| f.flush())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_supervisor_per_folder() {
        let d = std::env::temp_dir().join(format!("mosaik-sup-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(!super::supervisor_up(&d), "none yet");
        let held = super::supervisor_lock(&d).expect("first");
        assert!(super::supervisor_up(&d));
        assert!(super::supervisor_lock(&d).is_none(), "a second one stops");
        drop(held);
        assert!(!super::supervisor_up(&d), "gone with its process: its pid isn't trusted any more");
        std::fs::remove_dir_all(&d).unwrap();
    }

    use super::*;

    fn spec() -> Spec {
        Spec { exe: PathBuf::from("/home/a b/.cache/mosaik-mcp/0.1.0-linux-x64/mosaik-mcp"), data: PathBuf::from("/home/a b/.local/share/mosaik-mcp 100%"), name: "mosaik-mcp".into(), experimental: false }
    }

    #[test]
    fn systemd_unit_runs_this_binary() {
        let u = systemd_unit(&spec());
        assert!(u.contains("ExecStart=\"/home/a b/.cache/mosaik-mcp/0.1.0-linux-x64/mosaik-mcp\" \"--data-dir\" \"/home/a b/.local/share/mosaik-mcp 100%%\" \"daemon\" \"--service\"\n"), "{u}");
        assert!(u.contains("Restart=on-failure\n"));
        assert!(u.contains("WantedBy=default.target\n"));
        assert!(u.contains("After=network.target network-online.target\n"));
        assert!(u.contains("UMask=0077"));
        assert_eq!(exe_in(&u), Some(spec().exe));
        // Installed with the networks in beta: started with them.
        let beta = systemd_unit(&Spec { experimental: true, ..spec() });
        assert!(!u.contains(EXPERIMENTAL_FLAG) && beta.contains("100%%\" \"--experimental\" \"daemon\" \"--service\"\n"), "{beta}");
        assert_eq!(exe_in(&beta), Some(spec().exe));
        // Quotes and backslashes survive the round trip.
        let odd = Spec { exe: PathBuf::from("/x/\"q\"\\b$/mosaik-mcp"), ..spec() };
        assert_eq!(exe_in(&systemd_unit(&odd)), Some(odd.exe));
    }

    #[test]
    fn launchd_plist_runs_this_binary() {
        let s = Spec { exe: PathBuf::from("/Users/a&b/mosaik-mcp"), ..spec() };
        let p = launchd_plist(&s);
        assert!(p.contains("<string>com.mosaik.mcp</string>"));
        assert!(p.contains("<string>/Users/a&amp;b/mosaik-mcp</string>"));
        assert!(p.contains("<key>RunAtLoad</key>\n  <true/>"));
        assert!(p.contains("<key>SuccessfulExit</key>\n    <false/>"));
        assert!(p.contains("<string>--service</string>"));
        assert_eq!(exe_in(&p), Some(s.exe));
        let other = Spec { name: "mosaik-mcp-1a2b3c4d".into(), ..spec() };
        assert_eq!(other.label(), "com.mosaik.mcp-1a2b3c4d");
    }

    #[test]
    fn windows_command_line() {
        let s = Spec { exe: PathBuf::from(r"C:\Users\A B\AppData\Local\mosaik-mcp\bin\0.1.0-win32-x64\mosaik-mcp.exe"), data: PathBuf::from(r"C:\Users\A B\AppData\Roaming\mosaik-mcp\"), name: "mosaik-mcp".into(), experimental: false };
        let c = windows_command(&s);
        assert_eq!(c, r#""C:\Users\A B\AppData\Local\mosaik-mcp\bin\0.1.0-win32-x64\mosaik-mcp.exe" --data-dir "C:\Users\A B\AppData\Roaming\mosaik-mcp\\" daemon --service"#);
        assert_eq!(exe_in_command(&c), Some(s.exe));
        assert_eq!(windows_quote("a\"b"), r#""a\"b""#);
    }

    #[test]
    fn one_service_per_data_folder() {
        let a = name_for(Path::new("/tmp/mosaik-a"));
        let b = name_for(Path::new("/tmp/mosaik-b"));
        assert!(a.starts_with("mosaik-mcp-") && a.len() == "mosaik-mcp-".len() + 8);
        assert_ne!(a, b);
        assert_eq!(name_for(&crate::core::data_dir_default()), "mosaik-mcp");
    }

    #[test]
    fn the_log_rotates_and_stays_private() {
        let d = std::env::temp_dir().join(format!("mosaik-log-{}", std::process::id()));
        let path = d.join("logs").join("daemon.log");
        // Not LogFile::open: in a test, stderr must stay the terminal's.
        crate::fsx::private_dir(path.parent().unwrap()).unwrap();
        let file = LogFile::open_file(&path).unwrap();
        let mut l = LogFile { path: path.clone(), file: Some(file), written: LOG_MAX - 10, stderr: false };
        l.file.as_mut().unwrap().write_all(b"old\n").unwrap();
        l.rotate().unwrap();
        l.write_all(b"new line\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new line\n");
        assert_eq!(std::fs::read_to_string(path.with_extension("log.1")).unwrap(), "old\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod version_tests {
    use super::{folder_version, newer};

    #[test]
    fn npm_cache_versions() {
        assert_eq!(folder_version("0.2.0-linux-x64").as_deref(), Some("0.2.0"));
        assert_eq!(folder_version("0.2.0-beta.1-darwin-arm64").as_deref(), Some("0.2.0-beta.1"));
        assert_eq!(folder_version("mosaik-mcp"), None);
        assert!(newer("0.2.0", "0.1.9") && newer("0.10.0", "0.9.0") && newer("0.2.0", "0.2.0-beta.1"));
        assert!(!newer("0.1.9", "0.2.0") && !newer("0.2.0-beta.1", "0.2.0") && !newer("0.2.0", "0.2.0"));
    }
}
