//! Lab check of Messenger's encrypted chats: registers a device for a lab account from its
//! cookies, connects to web-chat-e2ee.facebook.com and shows what arrives (kinds and lengths
//! only, never the text), or sends one test message.
//!
//!   MSGR_COOKIES='<Cookie header of messenger.com>' [MSGR_UA='<browser UA>'] \
//!     cargo run --example msgr_e2ee_check -- <state dir> listen <seconds>
//!   ... -- <state dir> send <fbid> "Test Mosaik <n>"
//!   ... -- <state dir> devices [fbid]
//!   ... -- <state dir> logout
use std::time::Duration;

use omnicore::msgr::e2ee::{E2ee, Event, kind_name};

struct Stderr;
impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record) {
        if r.target().starts_with("omnicore") {
            eprintln!("[{}] {}", r.level(), r.args());
        }
    }
    fn flush(&self) {}
}

const DEFAULT_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";

#[tokio::main]
async fn main() {
    let _ = log::set_logger(&Stderr).map(|()| log::set_max_level(log::LevelFilter::Info));
    let args: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(args.get(1).expect("state dir"));
    let mode = args.get(2).map(String::as_str).unwrap_or("listen");
    let cookies = std::env::var("MSGR_COOKIES").expect("MSGR_COOKIES");
    let ua = std::env::var("MSGR_UA").unwrap_or_else(|_| DEFAULT_UA.to_string());
    let fbid = cookies
        .split(';')
        .map(str::trim)
        .find_map(|kv| kv.strip_prefix("c_user="))
        .expect("c_user cookie")
        .to_string();
    println!("account: fbid of {} digits", fbid.len());
    let e2ee = E2ee::open(&dir, &fbid).expect("open state");
    match e2ee.register(&cookies, &ua).await {
        Ok(dev) => println!("registered: device {dev}"),
        Err(err) => {
            println!("register failed: {err}");
            return;
        }
    }
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let runner = {
        let e = e2ee.clone();
        let (c, u) = (cookies.clone(), ua.clone());
        tokio::spawn(async move {
            let r = e.run(&c, &u, tx).await;
            println!("socket ended: {}", r.err().map(|e| e.to_string()).unwrap_or_else(|| "ok".into()));
        })
    };
    // Wait for the login.
    let connected = tokio::time::timeout(Duration::from_secs(30), async {
        while let Some(ev) = rx.recv().await {
            match ev {
                Event::Connected { wa_device_id } => {
                    println!("connected as device {wa_device_id}");
                    return true;
                }
                Event::LoggedOut { reason } => {
                    println!("logged out: {reason}");
                    return false;
                }
                other => show(&other),
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    if !connected {
        println!("not connected");
        runner.abort();
        return;
    }
    match mode {
        "send" => {
            let to = args.get(3).expect("recipient fbid");
            let text = args.get(4).expect("text");
            if !text.starts_with("Test Mosaik") {
                println!("refusing: lab messages must start with \"Test Mosaik\"");
                return;
            }
            // Let the post-login pre-key upload go first.
            tokio::time::sleep(Duration::from_secs(3)).await;
            match e2ee.send_text(to, text, None).await {
                Ok(id) => println!("sent: id of {} chars, {} bytes of text", id.len(), text.len()),
                Err(err) => println!("send failed: {err}"),
            }
            drain(&mut rx, 10).await;
        }
        "devices" => {
            let who = args.get(3).cloned().unwrap_or_else(|| fbid.clone());
            match e2ee.devices_of(&who).await {
                Ok(ids) => println!("devices: {ids:?}"),
                Err(err) => println!("device list failed: {err}"),
            }
        }
        "logout" => match e2ee.logout().await {
            Ok(()) => println!("device removed"),
            Err(err) => println!("logout failed: {err}"),
        },
        _ => {
            let secs: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(60);
            drain(&mut rx, secs).await;
        }
    }
    runner.abort();
}

async fn drain(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Event>, secs: u64) {
    let _ = tokio::time::timeout(Duration::from_secs(secs), async {
        while let Some(ev) = rx.recv().await {
            show(&ev);
        }
    })
    .await;
}

fn show(ev: &Event) {
    match ev {
        Event::Message(m) => {
            let len = match &m.content {
                omnicore::msgr::e2ee_proto::Consumer::Text(t) => t.text.len(),
                omnicore::msgr::e2ee_proto::Consumer::ExtendedText { text, .. } => text.text.len(),
                omnicore::msgr::e2ee_proto::Consumer::Edit { text, .. } => text.text.len(),
                _ => 0,
            };
            let is_test = matches!(&m.content, omnicore::msgr::e2ee_proto::Consumer::Text(t) if t.text.starts_with("Test Mosaik"));
            println!(
                "message: kind {}, {} bytes, group {}, from me {}, sender device {}, test message {}",
                kind_name(&m.content),
                len,
                m.chat.is_group,
                m.from_me,
                m.sender_device,
                is_test
            );
        }
        Event::Undecryptable { error, .. } => println!("undecryptable: {error}"),
        Event::Receipt { ids, kind, .. } => println!("receipt: {} id(s), type {:?}", ids.len(), kind),
        Event::Connected { wa_device_id } => println!("connected as device {wa_device_id}"),
        Event::LoggedOut { reason } => println!("logged out: {reason}"),
    }
}
