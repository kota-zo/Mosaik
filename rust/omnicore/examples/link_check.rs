//! Offline check of paired devices: two engines on this machine, a "phone" and a "PC",
//! no network account needed.
//!
//!   the PC shows a QR · the phone scans it · both show the same code · the phone confirms ·
//!   both list each other · the PC calls the phone's engine · both close and reopen · they
//!   find each other again (KK handshake) · the phone removes the PC · the PC forgets it
//!
//! The phone holds demo chats (seed_demo): WhatsApp and Snapchat ones, which the phone runs for
//! the PC. Checked too: the PC gets a copy of them, reads them, its writes go to the phone, and
//! a new message on the phone shows on the PC.
//!
//! usage: link_check <scratch dir>   (removed and made again)
//! `LINK_RELAY=ws://127.0.0.1:8787` runs it through that relay only (`wrangler dev` in
//! server/license), with the local network off.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[derive(Default)]
struct Log(Mutex<Vec<Value>>);
impl omnicore::ChangeListener for Log {
    fn on_change(&self, c: String) {
        if let Ok(v) = serde_json::from_str::<Value>(&c)
            && v["kind"] == "link"
        {
            self.0.lock().unwrap().push(v["data"].clone());
        }
    }
}
impl Log {
    fn wait(&self, state: &str, t: Duration) -> Option<Value> {
        let end = Instant::now() + t;
        while Instant::now() < end {
            if let Some(v) = self.0.lock().unwrap().iter().find(|v| v["state"] == state) {
                return Some(v.clone());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    }
}

fn step(name: &str, ok: bool, detail: impl std::fmt::Display) -> bool {
    println!("{}", json!({ "step": name, "ok": ok, "detail": detail.to_string() }));
    if !ok {
        std::process::exit(1);
    }
    ok
}

fn devices(e: &omnicore::Engine) -> Value {
    serde_json::from_str(&e.link_devices()).unwrap_or(Value::Null)
}

fn open(dir: &str, name: &str) -> (Arc<omnicore::Engine>, Arc<Log>) {
    let log = Arc::new(Log::default());
    let e = omnicore::Engine::open(dir.into(), log.clone()).expect("open");
    e.link_set_name(name.into());
    // Only the link: no network account here.
    e.link_wake();
    (e, log)
}

fn main() {
    let root = std::env::args().nth(1).expect("scratch dir");
    let _ = std::fs::remove_dir_all(&root);
    let (pc_dir, phone_dir) = (format!("{root}/pc"), format!("{root}/phone"));
    // No relay in this check: only the local network.
    let (pc, pc_log) = open(&pc_dir, "PC de test");
    let (phone, _phone_log) = open(&phone_dir, "Téléphone de test");
    let relay = std::env::var("LINK_RELAY").ok();
    for e in [&pc, &phone] {
        e.link_set_relay(relay.clone().unwrap_or_else(|| "ws://127.0.0.1:9".into()));
        e.link_set_lan(relay.is_none());
    }

    phone.seed_demo().expect("demo data");
    let qr = pc.link_pair_offer().expect("offer");
    step("PC shows a QR", qr.starts_with("mosaik://pair?"), qr.len());
    let scan: Value = serde_json::from_str(&phone.link_pair_scan(qr.clone()).expect("scan")).unwrap();
    let pc_side = pc_log.wait("confirm", Duration::from_secs(10));
    let same = pc_side.as_ref().is_some_and(|v| v["code"] == scan["code"]);
    step("both show the same code", same, format!("phone {} pc {}", scan["code"], pc_side.map(|v| v["code"].clone()).unwrap_or_default()));
    step("the phone sees the PC's name", scan["name"] == "PC de test", &scan["name"]);

    phone.link_pair_confirm(true).expect("confirm");
    step("the PC hears the confirmation", pc_log.wait("paired", Duration::from_secs(10)).is_some(), "");
    let (dp, dc) = (devices(&phone), devices(&pc));
    step("each lists the other", dp[0]["name"] == "PC de test" && dc[0]["name"] == "Téléphone de test" && dp[0]["online"] == true, format!("{dp} {dc}"));

    // The chats the phone runs come over.
    let done = pc_log.wait("transfer_done", Duration::from_secs(60));
    step("the transfer ends", done.is_some(), done.map(|v| v.to_string()).unwrap_or_default());
    let rooms = |e: &omnicore::Engine| serde_json::from_str::<Value>(&e.list_rooms("whatsapp".into(), 200, false).unwrap_or_default()).unwrap_or(Value::Null);
    let (rp, rc) = (rooms(&phone), rooms(&pc));
    let n = rp.as_array().map(|a| a.len()).unwrap_or(0);
    step("the PC has the phone's WhatsApp chats", n > 0 && rc.as_array().map(|a| a.len()) == Some(n), format!("phone {n} pc {}", rc.as_array().map(|a| a.len()).unwrap_or(0)));
    let room = rp[0]["id"].as_str().unwrap_or("").to_string();
    let timeline = |e: &omnicore::Engine| serde_json::from_str::<Value>(&omnicore::dispatch::dispatch(e, "timeline", &json!({ "room_id": room, "before_ts": 0, "limit": 30 })).map(|v| v.as_str().unwrap_or("").to_string()).unwrap_or_default()).unwrap_or(Value::Null);
    let tp = timeline(&phone);
    let tc = timeline(&pc);
    step("the PC reads a chat's messages", tc.as_array().is_some_and(|a| !a.is_empty() && a.len() == tp.as_array().map(|x| x.len()).unwrap_or(0)), format!("phone {} pc {}", tp.as_array().map(|a| a.len()).unwrap_or(0), tc.as_array().map(|a| a.len()).unwrap_or(0)));
    let ev = tp[0]["id"].as_str().unwrap_or("").to_string();
    let r = omnicore::dispatch::dispatch(&pc, "set_starred", &json!({ "room_id": room, "event_id": ev, "on": true }));
    let starred = phone.starred(room.clone()).unwrap_or_default();
    step("a write on the PC happens on the phone", r.is_ok() && starred.contains(&ev), format!("{r:?}"));
    // A message written on the phone (WhatsApp is not connected: it stays failed) reaches the PC.
    let sent = phone.send_text(room.clone(), "Test Mosaik relais".into(), String::new());
    let on_phone = timeline(&phone).as_array().is_some_and(|a| a.iter().any(|m| m.to_string().contains("Test Mosaik relais")));
    let t = Instant::now();
    let mut seen = false;
    while t.elapsed() < Duration::from_secs(15) && !seen {
        seen = timeline(&pc).as_array().is_some_and(|a| a.iter().any(|m| m.to_string().contains("Test Mosaik relais")));
        std::thread::sleep(Duration::from_millis(300));
    }
    step("a new message on the phone shows on the PC", seen, format!("on the phone: {on_phone}, send: {:?}", sent.err()));

    // A call the phone serves to its computer (`networks`, say, it doesn't).
    let r = pc.link_call("link_accounts".into(), "{}".into(), 10_000);
    step("the PC calls the phone's engine", r.is_ok(), r.as_ref().map(|s| s.len().to_string()).unwrap_or_else(|e| e.to_string()));
    step("calls outside what the phone serves are refused", pc.link_call("networks".into(), "{}".into(), 10_000).is_err(), "");
    let r = pc.link_call("link_unpair".into(), json!({ "device_id": "x" }).to_string(), 10_000);
    step("pairing calls stay on the phone", r.is_err(), "");

    // Both close, then reopen: the phone dials the PC by itself.
    pc.stop();
    phone.stop();
    drop((pc, phone));
    std::thread::sleep(Duration::from_secs(1));
    let (pc, pc_log) = open(&pc_dir, "PC de test");
    let (phone, _) = open(&phone_dir, "Téléphone de test");
    pc.start().ok();
    phone.start().ok();
    let back = pc_log.wait("online", Duration::from_secs(30));
    step("they find each other again", back.as_ref().is_some_and(|v| v["via"] == if relay.is_some() { "relay" } else { "lan" }), back.map(|v| v["via"].clone()).unwrap_or_default());
    let r = pc.link_call("link_accounts".into(), "{}".into(), 10_000);
    step("calls work after reconnecting", r.is_ok(), "");

    // Over the relay this replaces the phone's socket in that room; it reconnects by itself.
    step("a used QR is refused", phone.link_pair_scan(qr).is_err(), "");
    let id = devices(&phone)[0]["id"].as_str().unwrap_or("").to_string();
    phone.link_unpair(id).expect("unpair");
    step("the PC forgets the phone", pc_log.wait("unpaired", Duration::from_secs(10)).is_some() && devices(&pc).as_array().is_some_and(|a| a.is_empty()), "");
    step("calls fail once unpaired", pc.link_call("link_accounts".into(), "{}".into(), 2_000).is_err(), "");
    let t = Instant::now();
    let mut left = usize::MAX;
    while t.elapsed() < Duration::from_secs(10) && left != 0 {
        left = rooms(&pc).as_array().map(|a| a.len()).unwrap_or(0);
        std::thread::sleep(Duration::from_millis(200));
    }
    step("the PC's copy of the chats goes", left == 0, left);
    pc.stop();
    phone.stop();
    let _ = std::fs::remove_dir_all(&root);
    println!("{}", json!({ "summary": "all steps passed" }));
}
