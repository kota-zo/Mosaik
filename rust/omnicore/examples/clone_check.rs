//! Lab check: can one session run in two engines at once (a phone and a PC sharing a login)?
//!
//! Engine 1 signs in (cookies on stdin, a Cookie header, only if `<dir 1>` has no login yet),
//! stops, and its data dir is copied to `<dir 2>`: both now hold the same session (cookies,
//! device ids, Snapchat's Fidelius key). Both then run side by side:
//!
//!   both connected · the peer chat found on both · 1 sends · 2 sees it (as its own)
//!   · 2 sends · 1 sees it · [peer gets both · peer sends · both get it] · soak
//!
//! The soak checks every minute, for `<minutes>`, that both are still connected, and prints
//! the state each time it changes (a logout, a checkpoint). Only test accounts. Texts start
//! with "Test Mosaik". Prints JSON lines ({network, step, ok, ms, detail}); no message text of
//! anyone else, no names.
//!
//! usage: clone_check <network> <dir 1> <dir 2> <peer chat name> <minutes> [<peer dir> <our name as the peer sees it>]
//! `CLONE_PROXY_2=http://host:port` sends engine 2's traffic through a proxy (another IP),
//! where the network module honours `HTTPS_PROXY` (set for that process only).

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _: String) {}
}

fn j(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

fn step(network: &str, name: &str, ok: bool, t: Instant, detail: &str) -> bool {
    println!("{}", json!({ "network": network, "step": name, "ok": ok, "ms": t.elapsed().as_millis() as u64, "detail": detail }));
    ok
}

fn state(e: &omnicore::Engine, network: &str) -> String {
    let n = j(&e.networks().unwrap_or_default());
    n.as_array()
        .and_then(|a| a.iter().find(|x| x["id"] == network))
        .and_then(|x| x["logins"].as_array()?.first().cloned())
        .map(|l| l["state"].as_str().unwrap_or("").to_string())
        .unwrap_or_else(|| "NO_LOGIN".into())
}

fn wait_connected(e: &omnicore::Engine, network: &str, wait: Duration) -> String {
    let t = Instant::now();
    loop {
        let s = state(e, network);
        if s == "CONNECTED" || t.elapsed() > wait {
            return s;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn login(e: &omnicore::Engine, network: &str) -> Result<(), String> {
    let mut cookies = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut cookies).map_err(|e| e.to_string())?;
    let cookies = cookies.trim();
    if cookies.is_empty() {
        return Err("no cookies on stdin".into());
    }
    let flow = if network == "snapchat" { "session" } else { "cookies" };
    let start = j(&e.start_login(network.into(), flow.into()).map_err(|e| e.to_string())?);
    let mut input = serde_json::Map::new();
    if network == "snapchat" {
        input.insert("cookies".into(), Value::String(cookies.into()));
    } else {
        for part in cookies.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                input.insert(k.to_string(), Value::String(v.to_string()));
            }
        }
    }
    e.submit_login(start["session_id"].as_str().unwrap_or("").into(), Value::Object(input).to_string()).map_err(|e| e.to_string())?;
    Ok(())
}

fn find_room(e: &omnicore::Engine, network: &str, name: &str, wait: Duration) -> Option<String> {
    let t = Instant::now();
    let want = name.to_lowercase();
    loop {
        if let Ok(r) = e.list_rooms(network.into(), 200, false) {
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

/// Whether the chat's last messages hold this text (and from us, when `mine` says so).
fn sees(e: &omnicore::Engine, room: &str, text: &str, mine: Option<bool>, wait: Duration) -> bool {
    let t = Instant::now();
    loop {
        if let Ok(tl) = e.timeline(room.into(), 0, 30) {
            let hit = j(&tl).as_array().into_iter().flatten().any(|m| {
                m.pointer("/content/body").and_then(Value::as_str) == Some(text) && mine.is_none_or(|w| m["mine"] == w)
            });
            if hit {
                return true;
            }
        }
        if t.elapsed() > wait {
            return false;
        }
        std::thread::sleep(Duration::from_millis(700));
    }
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

fn stamp() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    format!("{:02}:{:02}", (s / 3600 + 1) % 24, (s / 60) % 60)
}

fn open(dir: &str) -> Arc<omnicore::Engine> {
    std::fs::create_dir_all(dir).ok();
    let e = omnicore::Engine::open(dir.into(), Arc::new(Quiet)).expect("open");
    let _ = e.start();
    e
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 6 {
        eprintln!("usage: clone_check <network> <dir 1> <dir 2> <peer chat name> <minutes> [<peer dir> <our name as the peer sees it>]");
        std::process::exit(2);
    }
    let (net, d1, d2, peer_name) = (a[1].as_str(), a[2].as_str(), a[3].as_str(), a[4].as_str());
    let minutes: u64 = a[5].parse().unwrap_or(60);
    let wait = Duration::from_secs(90);

    // Engine 1 signs in once, then its dir becomes engine 2's.
    if !std::path::Path::new(d2).exists() {
        let t = Instant::now();
        let e1 = open(d1);
        if state(&e1, net) == "NO_LOGIN"
            && let Err(e) = login(&e1, net)
        {
            step(net, "login", false, t, &e);
            std::process::exit(1);
        }
        let st = wait_connected(&e1, net, wait);
        let _ = e1.stop();
        drop(e1);
        std::thread::sleep(Duration::from_secs(3));
        let copied = copy_dir(std::path::Path::new(d1), std::path::Path::new(d2));
        if !step(net, "login and copy", st == "CONNECTED" && copied.is_ok(), t, &format!("{st} {:?}", copied.err())) {
            std::process::exit(1);
        }
    }

    let t = Instant::now();
    let e1 = open(d1);
    if let Ok(p) = std::env::var("CLONE_PROXY_2") {
        // SAFETY: set before engine 2 opens its clients; engine 1's are already built.
        unsafe { std::env::set_var("HTTPS_PROXY", p) };
    }
    let e2 = open(d2);
    let (s1, s2) = (wait_connected(&e1, net, wait), wait_connected(&e2, net, wait));
    let both = s1 == "CONNECTED" && s2 == "CONNECTED";
    step(net, "both connected", both, t, &format!("1 {s1} 2 {s2}"));

    let t = Instant::now();
    let (r1, r2) = (find_room(&e1, net, peer_name, wait), find_room(&e2, net, peer_name, wait));
    if step(net, "chat found on both", r1.is_some() && r2.is_some(), t, "") {
        let (r1, r2) = (r1.unwrap(), r2.unwrap());
        let text1 = format!("Test Mosaik clone 1 {}", stamp());
        let text2 = format!("Test Mosaik clone 2 {}", stamp());
        let t = Instant::now();
        let ok = e1.send_text(r1.clone(), text1.clone(), String::new()).is_ok();
        step(net, "1 sends", ok, t, "");
        let t = Instant::now();
        step(net, "2 sees it as its own", sees(&e2, &r2, &text1, Some(true), wait), t, "");
        let t = Instant::now();
        let ok = e2.send_text(r2.clone(), text2.clone(), String::new()).is_ok();
        step(net, "2 sends", ok, t, "");
        let t = Instant::now();
        step(net, "1 sees it as its own", sees(&e1, &r1, &text2, Some(true), wait), t, "");

        if a.len() >= 8 {
            let ep = open(&a[6]);
            let t = Instant::now();
            let rp = find_room(&ep, net, &a[7], wait);
            if step(net, "peer connected", rp.is_some(), t, &state(&ep, net)) {
                let rp = rp.unwrap();
                let t = Instant::now();
                let got = sees(&ep, &rp, &text1, Some(false), wait) && sees(&ep, &rp, &text2, Some(false), wait);
                step(net, "peer gets both", got, t, "");
                let text3 = format!("Test Mosaik clone peer {}", stamp());
                let t = Instant::now();
                let ok = ep.send_text(rp, text3.clone(), String::new()).is_ok();
                step(net, "peer sends", ok, t, "");
                let t = Instant::now();
                let got = sees(&e1, &r1, &text3, Some(false), wait) && sees(&e2, &r2, &text3, Some(false), wait);
                step(net, "both get it", got, t, "");
            }
            let _ = ep.stop();
        }
    }

    // Soak: both kept running; a line each time a state changes, one at the end.
    let t = Instant::now();
    let mut last = (s1, s2);
    let mut changes = 0;
    while t.elapsed() < Duration::from_secs(minutes * 60) {
        std::thread::sleep(Duration::from_secs(60));
        let now = (state(&e1, net), state(&e2, net));
        if now != last {
            changes += 1;
            step(net, "state changed", now.0 == "CONNECTED" && now.1 == "CONNECTED", t, &format!("{} min: 1 {} 2 {}", t.elapsed().as_secs() / 60, now.0, now.1));
            last = now;
        }
    }
    let ok = last.0 == "CONNECTED" && last.1 == "CONNECTED";
    step(net, "soak", ok, t, &format!("{minutes} min, {changes} changes, end: 1 {} 2 {}", last.0, last.1));
    let _ = e1.stop();
    let _ = e2.stop();
    std::process::exit(if ok { 0 } else { 1 });
}
