//! The lab's test stack for what needs two accounts: account A and account B of one network
//! (both lab accounts, which the user lent for this) talk to each other through two engines,
//! as two phones would, and each step is checked from the other side:
//!
//!   connect · find the chat · A sends a text · B gets it · B reacts · A sees the reaction ·
//!   A edits · B sees the edit · A sends a photo · B gets it · A unsends · B sees it gone
//!
//! Prints one JSON line per step ({network, step, ok, ms, detail}) and a summary line; exits 1
//! if a step failed. Texts start with "Test Mosaik". Nothing is printed of anyone else.
//!
//! usage: lab_stack <network> <dir A> <cookies A> <name of B as A sees it> <dir B> <cookies B> <name of A as B sees it> [photo.jpg]
//! Data dirs are kept between runs (the engines keep their sessions, as a phone does); the
//! cookies (a Cookie header) are used only when a dir has no login yet.
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _change_json: String) {}
}

struct Side {
    e: Arc<omnicore::Engine>,
    label: &'static str,
}

fn j(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

struct Report {
    network: String,
    failed: usize,
    done: usize,
}

impl Report {
    fn step(&mut self, step: &str, ok: bool, started: Instant, detail: &str) -> bool {
        self.done += 1;
        if !ok {
            self.failed += 1;
        }
        println!("{}", json!({ "network": self.network, "step": step, "ok": ok, "ms": started.elapsed().as_millis() as u64, "detail": detail }));
        ok
    }
}

/// The ID of the dir's first login of this network.
fn login_id(e: &omnicore::Engine, network: &str) -> Option<String> {
    let n = j(&e.networks().ok()?);
    let net = n.as_array()?.iter().find(|x| x["id"] == network)?.clone();
    net["logins"].as_array()?.first()?["id"].as_str().map(String::from)
}

/// Logs in with the cookies if the dir has no login of this network, then waits until connected.
fn connect(s: &Side, network: &str, cookie_file: &str, wait: Duration) -> Result<(), String> {
    let logged = |e: &omnicore::Engine| -> Option<String> {
        let n = j(&e.networks().ok()?);
        let net = n.as_array()?.iter().find(|x| x["id"] == network)?.clone();
        let l = net["logins"].as_array()?.first()?.clone();
        Some(l["state"].as_str().unwrap_or("").to_string())
    };
    // A login the network ended (asked to log in again, or to check the account): forgotten,
    // then made again from the cookie file, in the same dir (the same browser device).
    let st = logged(&s.e);
    if st.as_deref().is_some_and(|st| st == "BAD_CREDENTIALS" || st == "LOGGED_OUT") {
        if let Some(id) = login_id(&s.e, network) {
            let _ = s.e.logout(network.into(), id);
        }
    }
    if logged(&s.e).is_none() {
        let cookies = std::fs::read_to_string(cookie_file).map_err(|e| format!("cookies of {}: {e}", s.label))?;
        let start = j(&s.e.start_login(network.into(), "cookies".into()).map_err(|e| e.to_string())?);
        let mut input = serde_json::Map::new();
        for part in cookies.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                input.insert(k.to_string(), Value::String(v.to_string()));
            }
        }
        s.e.submit_login(start["session_id"].as_str().unwrap_or("").into(), Value::Object(input).to_string()).map_err(|e| format!("{}: {e}", s.label))?;
    }
    let t = Instant::now();
    loop {
        match logged(&s.e).as_deref() {
            Some("CONNECTED") => return Ok(()),
            Some(st) if t.elapsed() > wait => return Err(format!("{} is {st}", s.label)),
            None if t.elapsed() > wait => return Err(format!("{} has no login", s.label)),
            _ => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

/// [connect], and once more from the cookie file when the saved session no longer connects.
fn connect_or_again(s: &Side, network: &str, cookie_file: &str, wait: Duration) -> Result<(), String> {
    match connect(s, network, cookie_file, wait) {
        Ok(()) => Ok(()),
        Err(first) => {
            let Some(id) = login_id(&s.e, network) else { return Err(first) };
            let _ = s.e.logout(network.into(), id);
            connect(s, network, cookie_file, wait).map_err(|again| format!("{first}; logged in again: {again}"))
        }
    }
}

/// The chat whose name contains [name] (case ignored), waiting for the chat list to come.
fn find_room(s: &Side, network: &str, name: &str, wait: Duration) -> Option<String> {
    let t = Instant::now();
    let want = name.to_lowercase();
    loop {
        if let Ok(r) = s.e.list_rooms(network.into(), 200, false) {
            for room in j(&r).as_array().into_iter().flatten() {
                let n = room["name"].as_str().unwrap_or("").to_lowercase();
                if !n.is_empty() && n.contains(&want) {
                    return room["id"].as_str().map(String::from);
                }
            }
        }
        if t.elapsed() > wait {
            return None;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Waits until [f] finds what it looks for in the chat's last messages.
fn wait_for<T>(s: &Side, room: &str, wait: Duration, f: impl Fn(&Value) -> Option<T>) -> Option<T> {
    let t = Instant::now();
    loop {
        if let Ok(tl) = s.e.timeline(room.into(), 0, 30) {
            for m in j(&tl).as_array().into_iter().flatten() {
                if let Some(x) = f(m) {
                    return Some(x);
                }
            }
        }
        if t.elapsed() > wait {
            return None;
        }
        std::thread::sleep(Duration::from_millis(700));
    }
}

fn body(m: &Value) -> &str {
    m.pointer("/content/body").and_then(Value::as_str).unwrap_or("")
}

/// The engine's log on stderr when LAB_LOG is set (info and above, or LAB_LOG=debug).
struct StderrLog;
impl log::Log for StderrLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.target().starts_with("omnicore")
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("{} {} {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

fn main() {
    if let Ok(level) = std::env::var("LAB_LOG") {
        let _ = log::set_logger(&StderrLog);
        log::set_max_level(if level == "debug" { log::LevelFilter::Debug } else { log::LevelFilter::Info });
    }
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 8 {
        eprintln!("usage: lab_stack <network> <dir A> <cookies A> <name of B> <dir B> <cookies B> <name of A> [photo.jpg]");
        std::process::exit(2);
    }
    let network = a[1].clone();
    let wait = Duration::from_secs(std::env::var("LAB_WAIT").ok().and_then(|s| s.parse().ok()).unwrap_or(90));
    let mut rep = Report { network: network.clone(), failed: 0, done: 0 };
    let open = |dir: &str, label| {
        std::fs::create_dir_all(dir).ok();
        let e = omnicore::Engine::open(dir.into(), Arc::new(Quiet)).expect("open");
        let _ = e.start();
        Side { e, label }
    };
    let (sa, sb) = (open(&a[2], "A"), open(&a[5], "B"));

    let t = Instant::now();
    let ca = connect_or_again(&sa, &network, &a[3], wait);
    let cb = connect_or_again(&sb, &network, &a[6], wait);
    let detail = [ca.as_ref().err(), cb.as_ref().err()].into_iter().flatten().cloned().collect::<Vec<_>>().join("; ");
    if !rep.step("connect", ca.is_ok() && cb.is_ok(), t, &detail) {
        finish(rep);
    }
    let t = Instant::now();
    // The first run starts the chat (A writes to B by B's username), and B accepts A's
    // message request if the network makes one (Instagram), as a person would once.
    let mut ra = find_room(&sa, &network, &a[4], Duration::from_secs(20));
    if ra.is_none() {
        if let Ok(id) = sa.e.start_chat(network.clone(), a[4].clone()) {
            ra = Some(id);
            let _ = sa.e.send_text(ra.clone().unwrap(), "Test Mosaik: début des tests entre comptes de labo".into(), String::new());
        }
    }
    let mut rb = find_room(&sb, &network, &a[7], Duration::from_secs(20));
    if rb.is_none() && network == "instagram" {
        let t2 = Instant::now();
        while rb.is_none() && t2.elapsed() < wait {
            if let Ok(reqs) = sb.e.instagram_requests(String::new()) {
                for r in j(&reqs).as_array().into_iter().flatten() {
                    if r.to_string().to_lowercase().contains(&a[7].to_lowercase()) {
                        let tid = r["thread_id"].as_str().or(r["id"].as_str()).unwrap_or("").to_string();
                        let _ = sb.e.instagram_answer_request(String::new(), tid, true);
                    }
                }
            }
            rb = find_room(&sb, &network, &a[7], Duration::from_secs(5));
        }
    }
    if rb.is_none() {
        rb = find_room(&sb, &network, &a[7], wait);
    }
    if !rep.step("find chat", ra.is_some() && rb.is_some(), t, &format!("A {} B {}", ra.is_some(), rb.is_some())) {
        finish(rep);
    }
    let (ra, rb) = (ra.unwrap(), rb.unwrap());

    // A text, from A to B.
    let text = format!("Test Mosaik {} {}", network, chrono_like());
    let t = Instant::now();
    let sent = sa.e.send_text(ra.clone(), text.clone(), String::new());
    let sent_id = sent.as_ref().ok().cloned();
    rep.step("A sends", sent.is_ok(), t, &sent.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
    let t = Instant::now();
    let got = wait_for(&sb, &rb, wait, |m| (body(m) == text).then(|| m["id"].as_str().unwrap_or("").to_string()));
    rep.step("B gets it", got.is_some(), t, "");
    // A's own copy of it, by its text (its ID may change once the network confirms it).
    let mine = || wait_for(&sa, &ra, Duration::from_secs(20), |m| (body(m) == text && m["mine"] == true).then(|| m["id"].as_str().unwrap_or("").to_string())).or(sent_id.clone());

    if let Some(bid) = got.clone() {
        let t = Instant::now();
        let r = sb.e.react(rb.clone(), bid.clone(), "👍".into());
        rep.step("B reacts", r.is_ok(), t, &r.err().map(|e| e.to_string()).unwrap_or_default());
        let t = Instant::now();
        let seen = wait_for(&sa, &ra, wait, |m| {
            (body(m) == text && m["reactions"].to_string().contains("👍")).then_some(())
        });
        rep.step("A sees the reaction", seen.is_some(), t, "");
    }
    if let Some(aid) = mine() {
        let edited = format!("{text} (edited)");
        let t = Instant::now();
        match sa.e.edit(ra.clone(), aid.clone(), edited.clone()) {
            Ok(()) => {
                rep.step("A edits", true, t, "");
                let t = Instant::now();
                let seen = wait_for(&sb, &rb, wait, |m| (body(m) == edited || m.pointer("/content/m.new_content/body").and_then(Value::as_str) == Some(edited.as_str())).then_some(()));
                rep.step("B sees the edit", seen.is_some(), t, "");
            }
            // Some networks can't edit: said, not counted as broken.
            Err(e) if e.to_string().to_lowercase().contains("not supported") || e.to_string().contains("can't edit") => println!("{}", json!({ "network": network, "step": "A edits", "ok": true, "skipped": e.to_string() })),
            Err(e) => {
                rep.step("A edits", false, t, &e.to_string());
            }
        }
    }
    // A photo.
    if let Some(photo) = a.get(8) {
        let t = Instant::now();
        let r = sa.e.send_file(ra.clone(), photo.clone(), String::new());
        rep.step("A sends a photo", r.is_ok(), t, &r.as_ref().err().map(|e| e.to_string()).unwrap_or_default());
        if r.is_ok() {
            let since = now_ms() - 5_000;
            let t = Instant::now();
            let seen = wait_for(&sb, &rb, wait, |m| {
                (m["mine"] == false && m["ts"].as_i64().unwrap_or(0) >= since && m.pointer("/content/msgtype").and_then(Value::as_str) == Some("m.image")).then_some(())
            });
            rep.step("B gets the photo", seen.is_some(), t, "");
        }
    }
    // Unsend the text.
    if let Some(aid) = mine() {
        let t = Instant::now();
        let r = sa.e.redact(ra.clone(), aid);
        rep.step("A unsends", r.is_ok(), t, &r.err().map(|e| e.to_string()).unwrap_or_default());
        let t = Instant::now();
        let gone = wait_for(&sb, &rb, wait, |m| (m["redacted"] == true && got.is_some() && m["id"].as_str() == got.as_deref()).then_some(()));
        rep.step("B sees it gone", gone.is_some(), t, "");
    }
    finish(rep);
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// "29/11 22:41:07", in UTC: the run's mark in the test texts.
fn chrono_like() -> String {
    let s = now_ms() / 1000;
    let (h, m, sec) = ((s / 3600) % 24, (s / 60) % 60, s % 60);
    format!("{h:02}:{m:02}:{sec:02}Z #{}", s % 100_000)
}

fn finish(rep: Report) -> ! {
    println!("{}", json!({ "network": rep.network, "summary": true, "steps": rep.done, "failed": rep.failed }));
    std::process::exit(if rep.failed > 0 { 1 } else { 0 });
}
