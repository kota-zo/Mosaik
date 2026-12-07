//! Lab check of Messenger's call signalling socket: MSGR_COOKIES = the Cookie header of a lab
//! session. Opens the socket and its stream, stays connected, and prints what comes (message
//! types only: no IDs, no names, no SDP).
//!
//! usage: msgr_rpsig_check messenger|facebook <seconds>
use std::time::Duration;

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

#[tokio::main]
async fn main() {
    log::set_logger(&Stderr).unwrap();
    log::set_max_level(log::LevelFilter::Info);
    let args: Vec<String> = std::env::args().collect();
    let ep = if args.get(1).map(String::as_str) == Some("facebook") { &omnicore::msgr::rpsig::FACEBOOK } else { &omnicore::msgr::rpsig::MESSENGER };
    let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(60);
    let cookies = std::env::var("MSGR_COOKIES").expect("MSGR_COOKIES");
    let fbid = cookies.split(';').find_map(|c| c.trim().strip_prefix("c_user=")).expect("c_user").to_string();
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).unwrap();
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    let device = format!("{}-{}-4{}-a{}-{}", &h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32]);
    let started = std::time::Instant::now();
    let (sig, mut rx) = match omnicore::msgr::rpsig::open(ep, &cookies, omnicore::msgr::session::UA, &fbid, &device, None).await {
        Ok(x) => x,
        Err(e) => {
            println!("open: failed: {e}");
            return;
        }
    };
    println!("open: stream accepted (code 200) after {} ms", started.elapsed().as_millis());
    let end = tokio::time::sleep(Duration::from_secs(secs));
    tokio::pin!(end);
    let mut n = 0;
    loop {
        tokio::select! {
            m = rx.recv() => match m {
                Some(m) => {
                    n += 1;
                    println!("message: {}", m.summary());
                }
                None => {
                    println!("socket ended after {} s", started.elapsed().as_secs());
                    break;
                }
            },
            _ = &mut end => {
                println!("still connected after {secs} s ({n} messages)");
                sig.close();
                break;
            }
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
}
