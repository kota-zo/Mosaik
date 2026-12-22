//! Lab check of Discord's QR login: prints whether Discord handed out a code (no account used).
use std::sync::Arc;

struct Quiet;
impl omnicore::ChangeListener for Quiet {
    fn on_change(&self, _change_json: String) {}
}

fn main() {
    let dir = std::env::args().nth(1).expect("dir");
    let e = omnicore::Engine::open(dir, Arc::new(Quiet)).expect("open");
    match e.start_login("discord".into(), "qr".into()) {
        Ok(s) => {
            let v: serde_json::Value = serde_json::from_str(&s).unwrap();
            let data = v["step"]["display_and_wait"]["data"].as_str().unwrap_or_default();
            println!("qr: {}", data.starts_with("https://discord.com/ra/") && data.len() > 30);
            e.cancel_login(v["session_id"].as_str().unwrap_or_default().into());
        }
        Err(err) => {
            println!("qr error: {err}");
            std::process::exit(1);
        }
    }
    if std::env::var("DC_FAKE_LOGIN").is_ok() {
        let s = e.start_login("discord".into(), "password".into()).unwrap();
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        let sid = v["session_id"].as_str().unwrap().to_string();
        match e.submit_login(sid, r#"{"login":"nobody-mosaik-test@example.invalid","password":"not-a-real-password-1"}"#.into()) {
            Ok(s) => {
                let v: serde_json::Value = serde_json::from_str(&s).unwrap();
                println!("password step: {}", v["step"]["step_id"]);
            }
            Err(err) => println!("password answer: {err}"),
        }
    }
    let n: serde_json::Value = serde_json::from_str(&e.networks().unwrap()).unwrap();
    let d = n.as_array().unwrap().iter().find(|x| x["id"] == "discord").cloned().unwrap_or_default();
    println!("discord flows: {}", d["flows"].as_array().map(|a| a.len()).unwrap_or(0));
}
