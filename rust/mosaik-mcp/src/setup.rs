//! `mosaik-mcp setup`: from nothing to an AI that can use the user's messaging, in a few
//! questions. Simple: sensible defaults, the AI clients found on this computer, one network.
//! Advanced: every choice (tools, confirmations, limits, voices, a server).
//! `setup --yes`: the simple choices without asking (scripts, CI).

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::i18n;

fn ask(q: &str, default: &str) -> String {
    print!("{q} {}", if default.is_empty() { String::new() } else { format!("[{default}] ") });
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    if std::io::stdin().lock().read_line(&mut s).unwrap_or(0) == 0 {
        return default.to_string();
    }
    let s = s.trim();
    if s.is_empty() { default.to_string() } else { s.to_string() }
}

/// A line typed without being shown (passwords, keys, cookies). Shown as typed where the
/// terminal can't hide it (Windows console, no terminal).
pub fn read_secret() -> Option<String> {
    let _ = std::io::stdout().flush();
    // Echo off while it is typed, put back even on an error (the guard's drop).
    let _quiet = Quiet::new();
    let mut s = String::new();
    let n = std::io::stdin().lock().read_line(&mut s).unwrap_or(0);
    drop(_quiet);
    (n > 0).then(|| s.trim_end_matches(['\r', '\n']).to_string())
}

/// The terminal's echo turned off, and back on when dropped.
struct Quiet {
    #[cfg(unix)]
    old: Option<libc::termios>,
    #[cfg(windows)]
    old: Option<(windows_sys::Win32::Foundation::HANDLE, u32)>,
}

impl Quiet {
    fn new() -> Quiet {
        #[cfg(unix)]
        {
            let old = unsafe {
                let mut t: libc::termios = std::mem::zeroed();
                if libc::isatty(0) == 1 && libc::tcgetattr(0, &mut t) == 0 {
                    let old = t;
                    t.c_lflag &= !libc::ECHO;
                    t.c_lflag |= libc::ECHONL;
                    (libc::tcsetattr(0, libc::TCSANOW, &t) == 0).then_some(old)
                } else {
                    None
                }
            };
            Quiet { old }
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Console::{ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode};
            let old = unsafe {
                let h = GetStdHandle(STD_INPUT_HANDLE);
                let mut mode = 0u32;
                (GetConsoleMode(h, &mut mode) != 0 && SetConsoleMode(h, mode & !ENABLE_ECHO_INPUT) != 0).then_some((h, mode))
            };
            Quiet { old }
        }
        #[cfg(not(any(unix, windows)))]
        Quiet {}
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(old) = self.old.take() {
            unsafe { libc::tcsetattr(0, libc::TCSANOW, &old) };
        }
        #[cfg(windows)]
        if let Some((h, mode)) = self.old.take() {
            unsafe { windows_sys::Win32::System::Console::SetConsoleMode(h, mode) };
            println!();
        }
    }
}

/// Whether a sign-in field holds a secret (as the connection page decides it).
pub fn secret_field(f: &Value) -> bool {
    let t = f["type"].as_str().unwrap_or_default().to_ascii_lowercase();
    let id = f["id"].as_str().unwrap_or_default().to_ascii_lowercase();
    f["secret"] == true || ["password", "token", "secret", "cookie"].iter().any(|w| t.contains(w)) || id.contains("password")
}

fn yes(q: &str, default: bool) -> bool {
    let a = ask(&format!("{q} {}", i18n::yes_no(default)), "");
    if a.trim().is_empty() { default } else { i18n::is_yes(&a) }
}

fn choose(q: &str, options: &[(&str, &str)], default: usize) -> String {
    println!("{q}");
    for (i, (id, what)) in options.iter().enumerate() {
        println!("  {}. {id:<10} {what}", i + 1);
    }
    let a = ask(">", &(default + 1).to_string());
    a.parse::<usize>().ok().and_then(|n| options.get(n.wrapping_sub(1))).or_else(|| options.iter().find(|(id, _)| *id == a)).map_or(options[default].0, |o| o.0).to_string()
}

fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default()
}

/// How a client should start mosaik-mcp: through npx when that's how it was started (so it
/// stays up to date), else this binary.
pub fn launch(data: &Path, tools: &str) -> (String, Vec<String>) {
    let mut args = vec![];
    let cmd = if std::env::var("MOSAIK_MCP_VIA_NPX").is_ok() {
        args.extend(["-y".to_string(), "mosaik-mcp".to_string()]);
        "npx".to_string()
    } else {
        std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| "mosaik-mcp".into())
    };
    args.extend(["--data-dir".to_string(), data.to_string_lossy().to_string()]);
    if !tools.is_empty() && tools != "full" {
        args.extend(["--tools".to_string(), tools.to_string()]);
    }
    (cmd, args)
}

/// Marks the terminal command written by setup (a file without it is the user's own).
const MARK: &str = "# mosaik-mcp launcher, written by mosaik-mcp setup";

/// Where the terminal command goes: ~/.local/bin.
pub fn command_file() -> PathBuf {
    home().join(".local").join("bin").join("mosaik-mcp")
}

/// Whether a folder is on the PATH of this shell.
pub fn on_path_dir(dir: &Path) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d == dir))
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn launcher(exe: &Path, data: &Path) -> String {
    let dd = if crate::core::data_dir_default() == data { String::new() } else { format!(" --data-dir {}", quote(&data.to_string_lossy())) };
    // Its settings once more as JSON, read back by an update (never parsed out of shell quoting).
    let conf = json!({ "exe": exe.to_string_lossy(), "data": data.to_string_lossy() });
    format!(
        "#!/bin/sh\n{MARK}\n# {CONF}{conf}\nexe={}\nfor arg do\n  if [ \"$arg\" = --data-dir ]; then\n    [ -x \"$exe\" ] && exec \"$exe\" \"$@\"\n    exec npx -y mosaik-mcp \"$@\"\n  fi\ndone\n[ -x \"$exe\" ] && exec \"$exe\"{dd} \"$@\"\n# The program isn't there any more: npm's copy.\nexec npx -y mosaik-mcp{dd} \"$@\"\n",
        quote(&exe.to_string_lossy())
    )
}

const CONF: &str = "settings: ";

/// The program and data folder a launcher names.
fn launcher_conf(body: &str) -> Option<(PathBuf, PathBuf)> {
    if let Some(v) = body.lines().find_map(|l| l.strip_prefix("# ").and_then(|l| l.strip_prefix(CONF))).and_then(|j| serde_json::from_str::<Value>(j).ok()) {
        return Some((PathBuf::from(v["exe"].as_str()?), PathBuf::from(v["data"].as_str()?)));
    }
    // One written before the settings line: its plain lines (paths without quotes in them).
    let exe = body.lines().find_map(|l| l.strip_prefix("exe=")).map(|q| PathBuf::from(q.trim_matches('\'')))?;
    let data = body.split("--data-dir '").nth(1).and_then(|r| r.split('\'').next()).map(PathBuf::from).unwrap_or_else(crate::core::data_dir_default);
    Some((exe, data))
}

/// Writes the `mosaik-mcp` command for the terminal: a small launcher of this program in
/// ~/.local/bin (npx installs none). A program of the user's own there is left alone.
#[cfg(unix)]
pub fn install_command(data: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.canonicalize().unwrap_or(exe);
    let file = command_file();
    let existing_data = match std::fs::read_to_string(&file) {
        Ok(body) if body.contains(MARK) => launcher_conf(&body).map(|(_, data)| data),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        _ => return Err(format!("{} is another program: left as it is", file.display())),
    };
    // Existing desktop entries may rely on this default. A setup for another profile
    // must update the program without changing the data they already use.
    let data = existing_data.as_deref().unwrap_or(data);
    std::fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
    // A new file of its own (never one planted under that name), executable, then put in place.
    let tmp = file.with_extension(format!("{}.{}.tmp", std::process::id(), crate::text::now_ms()));
    let written = (|| -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o755).open(&tmp)?;
        f.write_all(launcher(&exe, data).as_bytes())?;
        f.sync_all()?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
        std::fs::rename(&tmp, &file)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(file)
}

#[cfg(not(unix))]
pub fn install_command(_data: &Path) -> Result<PathBuf, String> {
    Err("no terminal command on Windows: npx mosaik-mcp".into())
}

/// After an npm update: the terminal command runs the new version (never back to an older one).
pub fn follow_command() {
    if std::env::var("MOSAIK_MCP_VIA_NPX").as_deref() != Ok("1") {
        return;
    }
    let file = command_file();
    let Ok(body) = std::fs::read_to_string(&file) else { return };
    if !body.contains(MARK) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let exe = exe.canonicalize().unwrap_or(exe);
    let Some((old, data)) = launcher_conf(&body) else { return };
    if old == exe {
        return;
    }
    let version = |p: &Path| p.parent().and_then(Path::file_name).and_then(|n| n.to_str()).and_then(crate::service::folder_version);
    let later = matches!((version(&exe), version(&old)), (Some(n), Some(o)) if crate::service::newer(&n, &o));
    if later || !old.exists() {
        // The data folder it names stays the one it had.
        let _ = install_command(&data);
    }
}

/// How a desktop app (Claude Desktop, Cursor, Windsurf) starts mosaik-mcp. Started from the
/// dock, it often has no npx on its PATH (nvm, Homebrew): the terminal command's full path
/// instead, which needs no Node; on Windows, npx through cmd.
pub fn launch_for_app(data: &Path, tools: &str) -> (String, Vec<String>) {
    let (cmd, mut args) = launch(data, tools);
    if cmd != "npx" {
        return (cmd, args);
    }
    if cfg!(windows) {
        let mut a = vec!["/c".to_string(), "npx".to_string()];
        a.append(&mut args);
        return ("cmd".into(), a);
    }
    let file = command_file();
    if std::fs::read_to_string(&file).is_ok_and(|b| b.contains(MARK)) {
        // Keep each client's profile explicit; the launcher uses its default only for
        // calls that do not supply a data folder.
        return (file.to_string_lossy().into_owned(), args.into_iter().skip(2).collect());
    }
    (cmd, args)
}

/// The JSON config files of the desktop clients found here.
fn json_clients() -> Vec<(&'static str, PathBuf)> {
    let h = home();
    let claude_desktop = if cfg!(target_os = "macos") {
        h.join("Library/Application Support/Claude/claude_desktop_config.json")
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join("Claude/claude_desktop_config.json")
    } else {
        h.join(".config/Claude/claude_desktop_config.json")
    };
    let all = [("Claude Desktop", claude_desktop), ("Cursor", h.join(".cursor/mcp.json")), ("Windsurf", h.join(".codeium/windsurf/mcp_config.json"))];
    // A client counts as installed when its folder exists.
    all.into_iter().filter(|(_, p)| p.parent().is_some_and(Path::exists)).collect()
}

/// What a client's "mosaik" entry says now.
#[derive(Debug, PartialEq)]
enum Entry {
    Absent,
    /// Its tool profile ("full" when it names none).
    Tools(String),
    /// An entry setup can't write back whole (settings of the user's own, a web address): left alone.
    Own,
}

/// Whether an entry's arguments are only what setup itself writes (the package, --data-dir,
/// --tools). Any other argument is the user's own: such an entry isn't rewritten by default.
fn plain_args(e: &Value) -> bool {
    let Some(args) = e["args"].as_array() else { return e["args"].is_null() };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let Some(a) = a.as_str() else { return false };
        match a {
            "-y" | "--yes" | "/c" | "npx" => {}
            "--data-dir" | "--tools" => {
                if !it.next().is_some_and(Value::is_string) {
                    return false;
                }
            }
            a if a == "mosaik-mcp" || a.starts_with("mosaik-mcp@") => {}
            _ => return false,
        }
    }
    true
}

/// How an entry starts mosaik-mcp now, to put it back as it was if replacing it fails. A
/// profile given through MOSAIK_MCP_TOOLS goes back as --tools (a client's command can't set
/// variables here).
fn launch_of(e: &Value) -> Option<(String, Vec<String>)> {
    let cmd = e["command"].as_str()?.to_string();
    let mut args: Vec<String> = e["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
    if !args.iter().any(|a| a == "--tools") {
        if let Some(t) = e["env"]["MOSAIK_MCP_TOOLS"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
            args.extend(["--tools".to_string(), t.to_string()]);
        }
    }
    Some((cmd, args))
}

/// The tool profile an entry gives the AI: `--tools` in its arguments, else MOSAIK_MCP_TOOLS.
fn entry_tools(e: &Value) -> String {
    let args: Vec<&str> = e["args"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let flag = args.iter().position(|a| *a == "--tools").and_then(|i| args.get(i + 1)).copied();
    let env = e["env"]["MOSAIK_MCP_TOOLS"].as_str();
    flag.or(env).map(str::trim).filter(|t| !t.is_empty()).unwrap_or("full").to_string()
}

/// The "mosaik" entry of a client's JSON config. What can't be read is the user's own.
fn json_entry(file: &Path) -> Entry {
    let s = match std::fs::read_to_string(file) {
        Ok(s) if !s.trim().is_empty() => s,
        Ok(_) => return Entry::Absent,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Entry::Absent,
        Err(_) => return Entry::Own,
    };
    let Ok(v) = serde_json::from_str::<Value>(&s) else { return Entry::Own };
    match &v["mcpServers"]["mosaik"] {
        Value::Null => Entry::Absent,
        e if e["command"].is_string() && plain_args(e) => Entry::Tools(entry_tools(e)),
        _ => Entry::Own,
    }
}

/// How an entry already there starts, to put it back if replacing it fails.
type Launch = Option<(String, Vec<String>)>;

/// Claude Code's entry (user scope). Replaced through its command, which can't put back the
/// entry's variables: one that has some stays as it is.
fn claude_entry() -> (Entry, Launch) {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(home);
    let file = dir.join(".claude.json");
    match json_entry(&file) {
        Entry::Tools(t) => {
            let v: Value = std::fs::read_to_string(&file).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
            let e = &v["mcpServers"]["mosaik"];
            if e["env"].as_object().is_some_and(|o| o.keys().any(|k| k != "MOSAIK_MCP_TOOLS")) { (Entry::Own, None) } else { (Entry::Tools(t), launch_of(e)) }
        }
        e => (e, None),
    }
}

/// Codex's entry, as `codex mcp get mosaik --json` gives it.
fn codex_entry(codex: &Path) -> (Entry, Launch) {
    let dir = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".codex"));
    match std::fs::read_to_string(dir.join("config.toml")) {
        Ok(s) if !s.contains("mosaik") => return (Entry::Absent, None),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Entry::Absent, None),
        _ => {}
    }
    let Ok(o) = std::process::Command::new(codex).args(["mcp", "get", "mosaik", "--json"]).stdin(std::process::Stdio::null()).output() else { return (Entry::Own, None) };
    if !o.status.success() {
        // Another line of the file names mosaik (a project's folder): no such server.
        return (if String::from_utf8_lossy(&o.stderr).contains("No MCP server named") { Entry::Absent } else { Entry::Own }, None);
    }
    codex_json(&String::from_utf8_lossy(&o.stdout))
}

fn codex_json(s: &str) -> (Entry, Launch) {
    let Some(v) = s.find('{').and_then(|i| serde_json::from_str::<Value>(&s[i..]).ok()) else { return (Entry::Own, None) };
    let t = &v["transport"];
    let empty = |x: &Value| x.is_null() || x.as_array().is_some_and(Vec::is_empty) || x.as_object().is_some_and(|o| o.keys().all(|k| k == "MOSAIK_MCP_TOOLS"));
    // Settings `codex mcp add` can't put back (its variables, its own lists of tools, switched off).
    if !t["command"].is_string() || !plain_args(t) || v["enabled"] == false || !["env", "env_vars", "cwd"].iter().all(|k| empty(&t[*k])) || !["enabled_tools", "disabled_tools"].iter().all(|k| v[*k].is_null()) {
        return (Entry::Own, None);
    }
    (Entry::Tools(entry_tools(t)), launch_of(t))
}

/// The tools an entry gets. `chosen`: what the user picked now (the advanced questions,
/// --tools). Without it, an entry already there keeps what it had: setup run again never gives
/// the AI more than before. None: the entry is left as it is.
fn tools_for(entry: &Entry, chosen: Option<&str>) -> Option<String> {
    match (entry, chosen) {
        (_, Some(t)) => Some(t.to_string()),
        (Entry::Absent, None) => Some("full".into()),
        (Entry::Tools(t), None) => Some(t.clone()),
        (Entry::Own, None) => None,
    }
}

/// Writes a client's config (and its backup): never readable by more people than before, a new
/// one by this user only (it may hold other servers' keys).
fn write_config(file: &Path, body: &[u8]) -> Result<(), String> {
    // A link to the real file (dotfiles) stays a link.
    let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    #[cfg(unix)]
    let mode = std::fs::metadata(&file).ok().map(|m| m.permissions());
    crate::fsx::write_private(&file, body).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    if let Some(m) = mode {
        let _ = std::fs::set_permissions(&file, m);
    }
    Ok(())
}

/// Adds (or replaces) the "mosaik" server in a client's JSON config, keeping everything else.
pub fn add_to_json(file: &Path, cmd: &str, args: &[String]) -> Result<(), String> {
    // Only a file that isn't there counts as empty: one that can't be read is left alone.
    let mut v: Value = match std::fs::read_to_string(file) {
        Ok(s) if !s.trim().is_empty() => serde_json::from_str(&s).map_err(|e| format!("{} isn't valid JSON ({e}): left as it is", file.display()))?,
        Ok(_) => json!({}),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(format!("{} can't be read ({e}): left as it is", file.display())),
    };
    if !v.is_object() {
        return Err(format!("{} isn't a JSON object: left as it is", file.display()));
    }
    match &v["mcpServers"] {
        Value::Null => v["mcpServers"] = json!({}),
        Value::Object(_) => {}
        _ => return Err(format!("{}: its mcpServers isn't an object: left as it is", file.display())),
    }
    let before = v.clone();
    // The entry's other settings stay (its variables); the tools are said by `args` alone.
    let mut entry = match v["mcpServers"]["mosaik"].take() {
        Value::Object(o) if o.get("command").is_some_and(Value::is_string) => o,
        _ => Default::default(),
    };
    if let Some(env) = entry.get_mut("env").and_then(Value::as_object_mut) {
        env.remove("MOSAIK_MCP_TOOLS");
    }
    entry.insert("command".into(), json!(cmd));
    entry.insert("args".into(), json!(args));
    v["mcpServers"]["mosaik"] = Value::Object(entry);
    if v == before {
        return Ok(());
    }
    if let Ok(old) = std::fs::read(file) {
        // The config as it was, for this user only.
        crate::fsx::write_private(&file.with_extension("json.bak"), &old).map_err(|e| format!("{}: no backup made ({e}): left as it is", file.display()))?;
    }
    // Written whole or not at all.
    write_config(file, serde_json::to_string_pretty(&v).unwrap().as_bytes())
}

/// Adds the "mosaik" server through a client's own command (`claude mcp add …`). An entry
/// already there (`old`, how it starts now) is replaced only once the new one is known to be
/// accepted: added under a temporary name first. If the last step fails, the old entry is put
/// back and that is checked; an entry that couldn't be read back is never removed.
fn add_with(client: &Path, remove: &[&str], add: &[&str], cmd: &str, args: &[String], old: Launch) -> Result<(), String> {
    let run = |name: &str, cmd: &str, args: &[String]| {
        let mut c = std::process::Command::new(client);
        c.args(add).arg(name).arg("--").arg(cmd).args(args).stdin(std::process::Stdio::null());
        c.output()
    };
    let ok = |o: &std::io::Result<std::process::Output>| o.as_ref().is_ok_and(|o| o.status.success());
    let rm = |name: &str| std::process::Command::new(client).args(remove).arg(name).stdin(std::process::Stdio::null()).output();
    let err = |o: &std::io::Result<std::process::Output>| match o {
        Ok(o) => {
            let e = String::from_utf8_lossy(&o.stderr).trim().to_string();
            if e.is_empty() { String::from_utf8_lossy(&o.stdout).trim().to_string() } else { e }
        }
        Err(e) => e.to_string(),
    };
    let first = run("mosaik", cmd, args);
    if ok(&first) {
        return Ok(());
    }
    // Probably there already. Without a way to put the old entry back, it stays.
    let Some((old_cmd, old_args)) = old else { return Err(err(&first)) };
    // The new entry aside first (a leftover of an earlier run is ours: gone first).
    let _ = rm("mosaik-new");
    let aside = run("mosaik-new", cmd, args);
    if !ok(&aside) {
        return Err(err(&first));
    }
    let gone = rm("mosaik");
    if !ok(&gone) {
        let _ = rm("mosaik-new");
        return Err(err(&gone));
    }
    let last = run("mosaik", cmd, args);
    if ok(&last) {
        let _ = rm("mosaik-new");
        return Ok(());
    }
    let why = err(&last);
    if ok(&run("mosaik", &old_cmd, &old_args)) {
        let _ = rm("mosaik-new");
        Err(i18n::tf("{} (the previous entry was put back)", &[&why]))
    } else {
        // The working new entry stays under its temporary name rather than nothing at all.
        Err(i18n::tf("{} (the previous entry couldn't be put back: Mosaik is there as \"mosaik-new\")", &[&why]))
    }
}

/// A program of the PATH. On Windows, npm's programs are .cmd files.
fn on_path(exe: &str) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) { [".exe", ".cmd", ".bat"].iter().map(|x| format!("{exe}{x}")).collect() } else { vec![exe.to_string()] };
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).find_map(|d| names.iter().map(|n| d.join(n)).find(|f| f.is_file()))
}

/// Runs the setup. `login` signs in to a network: in the terminal, the browser or on a phone.
/// `profile`: the tools given with --tools ("" without): a choice, like the advanced question's.
pub fn run(data: &Path, auto: bool, profile: &str, login: &dyn Fn(&str, &str) -> i32) -> i32 {
    use std::io::IsTerminal;
    // No one to answer: defaults would be taken as answers. Only with --yes.
    if !auto && !std::io::stdin().is_terminal() {
        eprintln!("{}", i18n::t("setup asks questions: run it in a terminal, or run setup --yes to take the simple choices."));
        return 2;
    }
    println!("\x1b[1m{}\x1b[0m\n", i18n::t("Mosaik MCP setup — your messaging apps for your AI agent, on this computer."));
    let advanced = !auto && choose(i18n::t("How do you want to set it up?"), &[("simple", i18n::t("good defaults, 1 minute")), ("advanced", i18n::t("choose everything"))], 0) == "advanced";

    // What the AI may do: chosen now, else what each app had (everything for a new one).
    let chosen = if advanced && profile.is_empty() {
        Some(choose_strict(
            &format!("\n{}", i18n::t("What can the AI do?")),
            &[
                ("read", i18n::t("read and search only")),
                ("reply", i18n::t("also reply, react, send files and voice notes")),
                ("chat", i18n::t("also start chats and manage them (forward, edit, delete, block)")),
                ("calls", i18n::t("also place and answer calls")),
                ("full", i18n::t("everything (automations, broadcasts, scripts: MCP Agent)")),
            ],
            4,
        ))
    } else {
        Some(profile.to_string()).filter(|p| !p.is_empty())
    };
    let tools = chosen.clone().unwrap_or_else(|| "full".into());
    // Steps that didn't work: said at the end, and setup then doesn't say "Ready".
    let mut failed: Vec<&str> = vec![];
    let mut limits = crate::guard::limits(data);
    if advanced {
        limits.confirm = Some(choose_strict(
            &format!("\n{}", i18n::t("Should it ask you before the AI calls someone, sends a broadcast or deletes something?")),
            &[("auto", i18n::t("yes, when your AI app can ask")), ("strict", i18n::t("always: refuse when it can't ask")), ("off", i18n::t("never ask"))],
            0,
        ));
        limits.off = !yes(&format!("\n{}", i18n::t("Keep the send limits (a human pace on each network, to avoid bans)?")), true);
        if let Err(e) = crate::guard::set_limits(data, &limits) {
            println!("{}", i18n::tf("  limits not saved: {}", &[&e.to_string()]));
            failed.push("settings");
        }

        let voice = choose(
            &format!("\n{}", i18n::t("Voices for calls and voice notes")),
            &[
                ("local", i18n::t("on this computer (free; a 60 MB model downloads when first needed)")),
                ("gemini", i18n::t("Gemini: listening, voice and answers with one Google AI Studio key (free tier)")),
                ("openai", i18n::t("OpenAI or a compatible API (your key)")),
                ("elevenlabs", i18n::t("ElevenLabs natural voice, with listening on this computer (your key)")),
                ("later", i18n::t("decide later")),
            ],
            4,
        );
        let mut s = crate::voice::Settings::load(data);
        match voice.as_str() {
            "openai" => {
                print!("{} ", i18n::t("OpenAI API key (stored in the data folder, readable only by you; leave empty to use OPENAI_API_KEY):"));
                let key = read_secret().unwrap_or_default().trim().to_string();
                let base = ask(i18n::t("API URL:"), "https://api.openai.com/v1");
                for p in [&mut s.speech_to_text, &mut s.text_to_speech] {
                    p.provider = "openai".into();
                    p.base_url = base.clone();
                    if !key.is_empty() {
                        p.api_key = key.clone();
                    }
                }
            }
            "gemini" => {
                print!("{} ", i18n::t("Gemini API key, from aistudio.google.com/apikey (leave empty to use GEMINI_API_KEY or GOOGLE_API_KEY):"));
                let key = read_secret().unwrap_or_default().trim().to_string();
                for p in [&mut s.speech_to_text, &mut s.text_to_speech, &mut s.ai] {
                    *p = crate::voice::Provider { provider: "gemini".into(), ..Default::default() };
                    if !key.is_empty() {
                        p.api_key = key.clone();
                    }
                }
            }
            "elevenlabs" => {
                print!("{} ", i18n::t("ElevenLabs API key (leave empty to use ELEVENLABS_API_KEY):"));
                let key = read_secret().unwrap_or_default().trim().to_string();
                s.text_to_speech.provider = "elevenlabs".into();
                if !key.is_empty() {
                    s.text_to_speech.api_key = key;
                }
                s.speech_to_text.provider = "local".into();
            }
            "local" => {
                s.speech_to_text.provider = "local".into();
                s.text_to_speech.provider = "system".into();
            }
            _ => {}
        }
        // Listening on this computer: its model, now rather than in the middle of a call.
        if matches!(voice.as_str(), "local" | "elevenlabs") && omnicore::can_transcribe() && crate::calls::Calls::new(data).installed_model().is_none() {
            let size = choose(
                &format!("\n{}", i18n::t("Download the speech-to-text model now (transcription on this computer, included in every plan)?")),
                &[("base", i18n::t("base, 60 MB (good for most)")), ("tiny", i18n::t("tiny, 32 MB (fastest)")), ("small", i18n::t("small, 190 MB (best)")), ("later", i18n::t("later: mosaik-mcp whisper install"))],
                0,
            );
            if size != "later" {
                println!("{}", i18n::tf("  downloading {}…", &[&size]));
                match crate::calls::Calls::new(data).install_model(&size) {
                    Ok(_) => println!("{}", i18n::t("  installed and checked (SHA-256)")),
                    Err(e) => {
                        println!("{}", i18n::tf("  not installed: {} (mosaik-mcp whisper install {})", &[&e.to_string(), &size]));
                        failed.push("settings");
                    }
                }
            }
        }
        // Reading text aloud on this computer: Linux has no voice of its own.
        if voice == "local" && crate::calls::system_voice(data).is_none() && cfg!(target_os = "linux") && yes(&format!("\n{}", i18n::t("No voice reads text aloud on this computer. Download one now (French and English, about 165 MB)?")), true) {
            match crate::piper::install(data, &crate::piper::LANGS) {
                Ok(()) => println!("{}", i18n::t("  installed and checked (SHA-256)")),
                Err(e) => {
                    println!("{}", i18n::tf("  not installed: {} (mosaik-mcp voice install)", &[&e]));
                    failed.push("settings");
                }
            }
        }
        if voice != "later" {
            // Gemini was chosen for the answers too; another choice leaves the model set as it is.
            let ai = (voice == "gemini").then(|| s.ai.clone());
            if let Err(e) = crate::voice::Settings::update_all(data, Some(s.speech_to_text.clone()), Some(s.text_to_speech.clone()), ai, true) {
                eprintln!("{}", i18n::tf("  voices not saved: {}", &[&e.to_string()]));
                failed.push("settings");
            }
        }
    }

    // The `mosaik-mcp` command in the terminal (npx installs none): for login, doctor, account…
    let command = install_command(data);
    // The AI apps. Run again, setup puts its entry back as it is now (no "already exists").
    println!();
    let (cmd, args) = launch(data, &tools);
    let mut added = vec![];
    // Entries of the user's own, left as they are: neither added nor failed.
    let mut kept: Vec<&str> = vec![];
    // Found here, but not chosen: said apart from "none found" and "failed".
    let mut declined = vec![];
    // Claude Code and Codex on Windows start npx through cmd too (it is a .cmd file).
    let for_cli = |t: &str| if cfg!(windows) { launch_for_app(data, t) } else { launch(data, t) };
    // The tools for an app, from its entry; said when they are fewer than everything.
    let decide = |name: &str, entry: &Entry| -> Option<String> {
        let t = tools_for(entry, chosen.as_deref());
        match &t {
            None => println!("{}", i18n::tf("  {}: its entry has settings of its own: left as it is", &[name])),
            Some(t) if chosen.is_none() && t != "full" => println!("{}", i18n::tf("  {}: keeps its tools ({})", &[name, t])),
            _ => {}
        }
        t
    };
    if let Some(claude) = on_path("claude") {
        if auto || yes(&i18n::tf("Add it to {}?", &["Claude Code"]), true) {
            let (entry, old) = claude_entry();
            match decide("Claude Code", &entry).map(|t| for_cli(&t)).map(|(c, a)| add_with(&claude, &["mcp", "remove", "-s", "user"], &["mcp", "add", "-s", "user"], &c, &a, old)) {
                None => kept.push("Claude Code"),
                Some(Ok(())) => added.push("Claude Code"),
                Some(Err(e)) => {
                    println!("{}", i18n::tf("  Claude Code: not added ({})", &[&e]));
                    failed.push("Claude Code");
                }
            }
        } else {
            declined.push("Claude Code");
        }
    }
    if let Some(codex) = on_path("codex") {
        if auto || yes(&i18n::tf("Add it to {}?", &["Codex"]), true) {
            let (entry, old) = codex_entry(&codex);
            match decide("Codex", &entry).map(|t| for_cli(&t)).map(|(c, a)| add_with(&codex, &["mcp", "remove"], &["mcp", "add"], &c, &a, old)) {
                None => kept.push("Codex"),
                Some(Ok(())) => added.push("Codex"),
                Some(Err(e)) => {
                    println!("{}", i18n::tf("  Codex: not added ({})", &[&e]));
                    failed.push("Codex");
                }
            }
        } else {
            declined.push("Codex");
        }
    }
    for (name, file) in json_clients() {
        if auto || yes(&i18n::tf("Add it to {}?", &[name]), true) {
            // A file that can't be read or isn't JSON: add_to_json says what is wrong with it.
            let broken = std::fs::read_to_string(&file).is_ok_and(|s| !s.trim().is_empty() && serde_json::from_str::<Value>(&s).is_err());
            let t = if broken { Some(tools.clone()) } else { decide(name, &json_entry(&file)) };
            let Some(t) = t else {
                kept.push(name);
                continue;
            };
            let (app_cmd, app_args) = launch_for_app(data, &t);
            match add_to_json(&file, &app_cmd, &app_args) {
                Ok(()) => added.push(name),
                Err(e) => {
                    println!("  {name}: {e}");
                    failed.push(name);
                }
            }
        } else {
            declined.push(name);
        }
    }
    if !kept.is_empty() {
        println!("{}", i18n::tf("Kept as they were (settings of your own): {}", &[&kept.join(", ")]));
    }
    if added.is_empty() && kept.is_empty() && declined.is_empty() && failed.is_empty() {
        println!("{}", i18n::tf("No AI app found to add it to. Add it by hand:\n  command: {}\n  args: {}", &[&cmd, &args.join(" ")]));
    } else if !added.is_empty() {
        println!("\x1b[32m✓\x1b[0m {}", i18n::tf("Added to {} (restart them to see Mosaik).", &[&added.join(", ")]));
    } else if kept.is_empty() {
        // None added (declined or failed): how to add it by hand all the same.
        println!("{}", i18n::tf("No AI app found to add it to. Add it by hand:\n  command: {}\n  args: {}", &[&cmd, &args.join(" ")]));
    }
    if on_path("claude").is_some() || home().join(".claude").exists() {
        let _ = crate::skill::install(&home().join(".claude").join("skills"));
    }

    // In the background: keeps the accounts connected between AI sessions (asked, on by default).
    let st = crate::service::status(data);
    // Installed but not running (a failed start, a folder moved): set up again.
    let mut service = st.installed && st.running != Some(false);
    if !service && (auto || yes(&format!("\n{}", i18n::t("Keep mosaik-mcp running in the background, started with your computer? Your accounts stay connected even when no AI app is open (recommended; the remote MCP needs it).")), true)) {
        match crate::service::install(data) {
            Ok(name) => {
                service = true;
                println!("\x1b[32m✓\x1b[0m {}", i18n::tf("Background service installed ({}): mosaik-mcp starts with your computer and keeps your accounts connected.", &[&name]));
            }
            Err(e) => {
                println!("{}", i18n::tf("Couldn't install the background service: {}", &[&e]));
                failed.push("service");
            }
        }
    }

    // The accounts: on Mosaik's page (every network, the accounts already there), or here.
    let mut connected: Vec<String> = vec![];
    if !auto {
        let place = choose_strict(
            &format!("\n{}", i18n::t("Connect your accounts. Where?")),
            &[
                ("browser", i18n::t("on Mosaik's page in your browser: every network and the accounts already connected (easiest)")),
                ("terminal", i18n::t("here, in this terminal")),
                ("phone", i18n::t("on your phone on the same Wi-Fi (a QR code to scan)")),
                ("later", i18n::t("later (mosaik-mcp login, or ask your AI \"connect my WhatsApp\")")),
            ],
            0,
        );
        match place.as_str() {
            "browser" | "phone" => {
                if login("", &place) != 0 && accounts(data).is_empty() {
                    failed.push("account");
                }
            }
            "terminal" => loop {
                let have = accounts(data);
                let nets = crate::plans::networks();
                // Each network with its accounts already here (their names).
                let notes: Vec<String> = nets
                    .iter()
                    .map(|n| match have.iter().find(|(x, _)| x == n) {
                        Some((_, names)) => format!("\x1b[32m✓\x1b[0m {}", names.join(", ")),
                        None => String::new(),
                    })
                    .collect();
                let mut options: Vec<(&str, &str)> = nets.iter().zip(&notes).map(|(n, w)| (*n, w.as_str())).collect();
                options.push(("done", i18n::t("done")));
                let net = choose_strict(&format!("\n{}", i18n::t("Pick a network to connect (✓: accounts already connected):")), &options, nets.len());
                if net == "done" {
                    break;
                }
                if login(&net, "terminal") == 0 {
                    connected.push(net);
                } else {
                    failed.push("account");
                }
            },
            _ => {}
        }
    }

    // What is done, what isn't.
    println!("\n\x1b[1m{}\x1b[0m", i18n::t("Summary"));
    let line = |ok: bool, what: String| println!("  {} {what}", if ok { "\x1b[32m✓\x1b[0m" } else { "\x1b[33m•\x1b[0m" });
    let in_apps: Vec<&str> = added.iter().chain(&kept).copied().collect();
    line(!in_apps.is_empty(), if in_apps.is_empty() { i18n::t("no AI app set up (see above how to add it by hand)").to_string() } else { i18n::tf("in {} (restart them)", &[&in_apps.join(", ")]) });
    line(service, if service { i18n::t("runs in the background, with your computer").to_string() } else { i18n::t("not in the background: runs while an AI app uses it (mosaik-mcp daemon install to change)").to_string() });
    // Every account here, with its name (from the running engine); else those connected now.
    let have = accounts(data);
    let list: Vec<String> = if have.is_empty() { connected.clone() } else { have.iter().map(|(n, names)| format!("{n} ({})", names.join(", "))).collect() };
    line(!list.is_empty(), if list.is_empty() { i18n::t("no account yet: mosaik-mcp login, or ask your AI \"connect my WhatsApp\"").to_string() } else { i18n::tf("connected: {}", &[&list.join(", ")]) });
    match &command {
        Ok(file) if file.parent().is_some_and(on_path_dir) => line(true, i18n::t("the mosaik-mcp command works in the terminal").to_string()),
        Ok(_) => line(true, i18n::t("the mosaik-mcp command works in a new terminal (in ~/.local/bin)").to_string()),
        Err(_) => line(false, i18n::t("no mosaik-mcp command in the terminal: use npx mosaik-mcp").to_string()),
    }
    if !failed.is_empty() {
        println!("\n\x1b[1m{}\x1b[0m", i18n::tf("Not quite ready: {} didn't work (see above). mosaik-mcp doctor shows what's left.", &[&failed.join(", ")]));
        return 1;
    }
    if in_apps.is_empty() {
        println!("\n\x1b[1m{}\x1b[0m", i18n::t("Almost ready: add Mosaik to your AI app (see above), then ask it \"What did I miss today?\"."));
        return 0;
    }
    println!("\n\x1b[1m{}\x1b[0m {}", i18n::t("Ready."), i18n::t("Restart your AI app, then ask it: \"What did I miss today?\" or \"Who haven't I answered this week?\""));
    println!("{}", i18n::tf("More networks: mosaik-mcp login · check everything: mosaik-mcp doctor · help: {}", &[crate::skill::SUPPORT]));
    0
}

/// The accounts connected, by network, with their names (asked from the running engine; none
/// when it isn't running).
pub fn accounts(data: &Path) -> Vec<(String, Vec<String>)> {
    if !crate::control::alive(data) {
        return vec![];
    }
    let Ok(v) = crate::control::request(data, "get_status", json!({}), std::time::Duration::from_secs(10)) else { return vec![] };
    let Some(st) = v["content"][0]["text"].as_str().and_then(|t| serde_json::from_str::<Value>(t).ok()) else { return vec![] };
    st["connected"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| {
            let names: Vec<String> = n["accounts"].as_array().into_iter().flatten().map(|a| a["name"].as_str().filter(|x| !x.is_empty()).or(a["id"].as_str()).unwrap_or("?").to_string()).collect();
            Some((n["network"].as_str()?.to_string(), names))
        })
        .collect()
}

/// Like `choose`, but asks again until the answer is one of the options (a number or a name).
fn choose_strict(q: &str, options: &[(&str, &str)], default: usize) -> String {
    loop {
        println!("{q}");
        for (i, (id, what)) in options.iter().enumerate() {
            println!("  {}. {id:<10} {what}", i + 1);
        }
        let a = ask(">", &(default + 1).to_string()).to_ascii_lowercase();
        if let Some(o) = a.parse::<usize>().ok().and_then(|n| options.get(n.wrapping_sub(1))).or_else(|| options.iter().find(|(id, _)| *id == a)) {
            return o.0.to_string();
        }
        println!("{}", i18n::t("  Type the number or the name of one of these."));
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn a_launcher_reads_back_any_path() {
        let exe = std::path::Path::new("/home/x/Jean d'Arc/.cache/mosaik-mcp/0.1.0-linux-x64/mosaik-mcp");
        let data = std::path::Path::new("/home/x/Jean d'Arc/Mes données");
        let body = super::launcher(exe, data);
        assert_eq!(super::launcher_conf(&body), Some((exe.to_path_buf(), data.to_path_buf())));
        // The shell reads the same: run it with sh, the program replaced by echo.
        let script = body.replace(&super::quote(&exe.to_string_lossy()), "/bin/echo");
        let out = std::process::Command::new("sh").arg("-c").arg(&script).arg("sh").arg("a b").output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("--data-dir {} a b", data.display()));
        let other = "/home/x/Other profile";
        let out = std::process::Command::new("sh").arg("-c").arg(&script).args(["sh", "--data-dir", other, "--tools", "read"]).output().unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("--data-dir {other} --tools read"));
    }

    use super::*;

    /// A client's `mcp add/remove` (a shell stub): an entry is a file; adding a name already
    /// there fails; a `fail-<name>-<cmd>` file refuses that add.
    #[cfg(unix)]
    #[test]
    fn cli_entry_never_lost() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("mosaik-setup-cli-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let state = dir.join("state");
        std::fs::create_dir_all(&state).unwrap();
        let client = dir.join("client");
        std::fs::write(&client, format!(
            "#!/bin/sh\nd='{}'\ncase \"$2\" in\nadd) n=$3; [ -e \"$d/$n\" ] && {{ echo exists >&2; exit 1; }}; shift 4; [ -e \"$d/fail-$n-$1\" ] && {{ echo refused >&2; exit 1; }}; echo \"$@\" > \"$d/$n\";;\nremove) rm \"$d/$3\" 2>/dev/null || exit 1;;\nesac\n",
            state.display()
        )).unwrap();
        std::fs::set_permissions(&client, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A program another test starts at this moment inherits the file still open for writing,
        // and the stub can't run until that one has started ("text file busy").
        for _ in 0..200 {
            match std::process::Command::new(&client).output() {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => std::thread::sleep(std::time::Duration::from_millis(10)),
                r => {
                    assert!(r.unwrap().status.success());
                    break;
                }
            }
        }
        let entry = |n: &str| std::fs::read_to_string(state.join(n)).ok().map(|s| s.trim().to_string());
        let add = |old: Launch| add_with(&client, &["mcp", "remove"], &["mcp", "add"], "new", &["--tools".into(), "read".into()], old);
        let old = || Some(("old".to_string(), vec!["-y".to_string(), "mosaik-mcp".to_string()]));

        // Nothing there: added.
        assert_eq!(add(None), Ok(()));
        assert_eq!(entry("mosaik").as_deref(), Some("new --tools read"));
        // There, and the new one accepted: replaced, nothing left aside.
        std::fs::write(state.join("mosaik"), "old -y mosaik-mcp").unwrap();
        assert_eq!(add(old()), Ok(()));
        assert_eq!(entry("mosaik").as_deref(), Some("new --tools read"));
        assert_eq!(entry("mosaik-new"), None);
        // The last add refused: the old entry is put back.
        std::fs::write(state.join("mosaik"), "old -y mosaik-mcp").unwrap();
        std::fs::write(state.join("fail-mosaik-new"), "").unwrap();
        assert!(add(old()).is_err());
        assert_eq!(entry("mosaik").as_deref(), Some("old -y mosaik-mcp"));
        assert_eq!(entry("mosaik-new"), None);
        // And when even that fails, the new one stays aside: never no entry at all.
        std::fs::write(state.join("fail-mosaik-old"), "").unwrap();
        assert!(add(old()).is_err());
        assert_eq!(entry("mosaik"), None);
        assert_eq!(entry("mosaik-new").as_deref(), Some("new --tools read"));
        // An entry that can't be read back is never removed.
        let _ = std::fs::remove_file(state.join("mosaik-new"));
        std::fs::write(state.join("mosaik"), "mine").unwrap();
        assert!(add(None).is_err());
        assert_eq!(entry("mosaik").as_deref(), Some("mine"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn own_arguments_are_kept() {
        let e = |args: &str| json_like(&format!(r#"{{"command":"npx","args":{args}}}"#));
        fn json_like(s: &str) -> bool {
            plain_args(&serde_json::from_str::<Value>(s).unwrap())
        }
        assert!(e(r#"["-y","mosaik-mcp","--data-dir","/d","--tools","read"]"#));
        assert!(e(r#"["/c","npx","-y","mosaik-mcp@1.2.0"]"#));
        assert!(!e(r#"["-y","mosaik-mcp","--no-limits"]"#), "an argument of the user's own");
        assert!(!e(r#"["-y","mosaik-mcp","--tools"]"#));
        // The env profile goes back as --tools.
        let v: Value = serde_json::from_str(r#"{"command":"npx","args":["-y","mosaik-mcp"],"env":{"MOSAIK_MCP_TOOLS":"read"}}"#).unwrap();
        assert_eq!(launch_of(&v), Some(("npx".into(), vec!["-y".into(), "mosaik-mcp".into(), "--tools".into(), "read".into()])));
    }

    #[test]
    fn json_config_kept() {
        let dir = std::env::temp_dir().join(format!("mosaik-setup-{}", std::process::id()));
        let f = dir.join("mcp.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&f, r#"{"mcpServers":{"other":{"command":"x"}},"theme":"dark"}"#).unwrap();
        add_to_json(&f, "mosaik-mcp", &["--tools".into(), "chat".into()]).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["other"]["command"], "x");
        assert_eq!(v["theme"], "dark");
        assert_eq!(v["mcpServers"]["mosaik"]["args"][1], "chat");
        assert!(f.with_extension("json.bak").exists());
        // Other servers' keys: the file and its backup stay closed to the others.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            for m in [0o600, 0o640] {
                std::fs::set_permissions(&f, std::fs::Permissions::from_mode(m)).unwrap();
                add_to_json(&f, &format!("mosaik-mcp-{m}"), &[]).unwrap();
                assert_eq!((mode(&f), mode(&f.with_extension("json.bak"))), (m, 0o600));
            }
            let new = dir.join("new.json");
            add_to_json(&new, "m", &[]).unwrap();
            assert_eq!(mode(&new), 0o600);
            let link = dir.join("link.json");
            std::os::unix::fs::symlink(&new, &link).unwrap();
            add_to_json(&link, "m2", &[]).unwrap();
            assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
            assert!(std::fs::read_to_string(&new).unwrap().contains("m2"));
        }
        std::fs::write(&f, "not json").unwrap();
        assert!(add_to_json(&f, "m", &[]).is_err(), "a broken config is left alone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn setup_again_never_gives_more() {
        let dir = std::env::temp_dir().join(format!("mosaik-setup-again-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("mcp.json");
        let again = |chosen: Option<&str>| {
            let t = tools_for(&json_entry(&f), chosen)?;
            add_to_json(&f, "mosaik-mcp", &launch(Path::new("/d"), &t).1).unwrap();
            Some(match json_entry(&f) {
                Entry::Tools(t) => t,
                e => panic!("{e:?}"),
            })
        };
        assert_eq!(again(None).as_deref(), Some("full"), "a new entry");
        for (entry, tools) in [
            (r#"{"command":"npx","args":["-y","mosaik-mcp","--tools","read"]}"#, "read"),
            (r#"{"command":"npx","args":["-y","mosaik-mcp"],"env":{"MOSAIK_MCP_TOOLS":"get_status,list_chats","KEY":"k"}}"#, "get_status,list_chats"),
            (r#"{"command":"npx","args":["-y","mosaik-mcp"]}"#, "full"),
        ] {
            std::fs::write(&f, format!(r#"{{"mcpServers":{{"mosaik":{entry}}}}}"#)).unwrap();
            assert_eq!(again(None).as_deref(), Some(tools));
            assert_eq!(again(None).as_deref(), Some(tools), "twice");
            assert_eq!(std::fs::read_to_string(&f).unwrap().contains("KEY"), entry.contains("KEY"), "its variables stay");
            assert_eq!(again(Some("reply")).as_deref(), Some("reply"), "the user's own choice");
        }
        // A web address (a token of its own): not turned into the full local server.
        std::fs::write(&f, r#"{"mcpServers":{"mosaik":{"url":"http://127.0.0.1:8765/mcp"}}}"#).unwrap();
        assert_eq!(again(None), None);
        std::fs::remove_dir_all(&dir).unwrap();

        let codex = |t: &str, x: &str| codex_json(&format!(r#"WARNING x
{{"enabled":true,"transport":{{"type":"stdio","command":"npx","args":["-y","mosaik-mcp"{t}],"env":null,"env_vars":[],"cwd":null}},"enabled_tools":{x},"disabled_tools":null}}"#));
        assert_eq!(codex(r#","--tools","read""#, "null").0, Entry::Tools("read".into()));
        assert_eq!(codex("", "null").0, Entry::Tools("full".into()));
        assert_eq!(codex("", r#"["list_chats"]"#).0, Entry::Own);
        assert_eq!(codex(r#","--no-limits""#, "null").0, Entry::Own, "an argument of the user's own");
    }
}
