//! Connects to Telegram with no account: checks the build's API ID and the network path.
use std::sync::Arc;

use omnicore::{Core, CoreListener, Event};

struct Print;
impl CoreListener for Print {
    fn on_event(&self, e: Event) {
        println!("{e:?}");
    }
}

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "/tmp/omnicore-tg".into());
    let core = Core::new(dir, Arc::new(Print)).expect("core");
    println!("logged in: {:?}", core.telegram_connect());
}
