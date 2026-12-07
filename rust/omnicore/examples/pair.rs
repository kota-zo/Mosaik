//! Starts WhatsApp pairing on the host and prints the events (QR codes, states, messages).
//! cargo run --example pair -- <data dir> [phone for a pairing code] [seconds]
use std::sync::Arc;

use omnicore::{Core, CoreListener, Event};

struct Print;
impl CoreListener for Print {
    fn on_event(&self, e: Event) {
        match e {
            Event::PairQr { code, .. } => println!("QR {}…", &code[..code.len().min(24)]),
            other => println!("{other:?}"),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = args.get(1).cloned().unwrap_or_else(|| "/tmp/omnicore-pair".into());
    let phone = args.get(2).cloned().filter(|p| p != "-");
    let secs: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(20);
    let core = Core::new(dir, Arc::new(Print)).expect("core");
    core.whatsapp_connect(phone);
    std::thread::sleep(std::time::Duration::from_secs(secs));
    println!("state {:?}; {} chats", core.whatsapp_state(), core.chats().len());
}
