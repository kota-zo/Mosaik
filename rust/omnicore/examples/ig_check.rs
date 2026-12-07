//! Lab check of the Instagram client: cookies in IG_COOKIES, prints counts only.
use std::sync::Arc;

use omnicore::{Core, CoreListener, Event};

struct Print;
impl CoreListener for Print {
    fn on_event(&self, e: Event) {
        if let Event::AccountChanged { .. } = e {
            println!("{e:?}");
        }
    }
}

fn main() {
    let dir = std::env::args().nth(1).expect("dir");
    let core = Core::new(dir, Arc::new(Print)).expect("core");
    let cookies = std::env::var("IG_COOKIES").unwrap_or_default();
    println!("connect: {:?}", core.instagram_connect(cookies, String::new()));
    let chats: Vec<_> = core.chats().into_iter().filter(|c| c.network == omnicore::Network::Instagram).collect();
    let msgs: usize = chats.iter().map(|c| core.messages(c.id.clone(), None, 100).len()).sum();
    let mine: usize = chats.iter().map(|c| core.messages(c.id.clone(), None, 100).iter().filter(|m| m.mine).count()).sum();
    println!("chats: {}, messages: {msgs} (mine {mine})", chats.len());
    if let Some(c) = chats.first() {
        let m = core.messages(c.id.clone(), None, 3);
        println!("newest chat: kind {:?}, {} chars of name, last {} messages, preview {} chars", c.kind, c.name.chars().count(), m.len(), c.last_text.chars().count());
    }
}
