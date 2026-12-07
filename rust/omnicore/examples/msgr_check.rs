//! Lab check of the Messenger client (non-encrypted half): the Cookie header of a lab profile in
//! MSGR_COOKIES. Prints counts and shapes only (no names, no message text, no IDs).
//!
//! `MSGR_MARK_READ_WITH=<fbid>` also marks read the chat with that person (lab accounts only),
//! `MSGR_FETCH=1` asks for older messages of each non-encrypted chat.
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use omnicore::msgr::{Config, Event, Messenger};

struct Log;
impl log::Log for Log {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.target().contains("msgr")
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("{} {}", r.level(), r.args());
        }
    }
    fn flush(&self) {}
}

#[tokio::main]
async fn main() {
    if std::env::var("MSGR_LOG").is_ok() {
        let _ = log::set_logger(&Log);
        log::set_max_level(log::LevelFilter::Debug);
    }
    let started = std::time::Instant::now();
    let cookies = std::env::var("MSGR_COOKIES").expect("MSGR_COOKIES");
    let counts: Arc<Mutex<BTreeMap<&'static str, usize>>> = Arc::default();
    let c = counts.clone();
    let on_event = Arc::new(move |e: Event| {
        let k = match e {
            Event::Thread(_) => "thread",
            Event::ThreadDeleted { .. } => "thread_deleted",
            Event::Contact(_) => "contact",
            Event::Participant(_) => "participant",
            Event::ParticipantRemoved { .. } => "participant_removed",
            Event::Message(_) => "message",
            Event::MessageDeleted { .. } => "message_deleted",
            Event::MessageEdited { .. } => "message_edited",
            Event::Reaction { .. } => "reaction",
            Event::Poll(_) => "poll",
            Event::Request { .. } => "request",
            Event::Read { .. } => "read",
            Event::Typing { .. } => "typing",
            Event::Synced => "synced",
            Event::Disconnected(ref r) => {
                println!("disconnected: {r}");
                "disconnected"
            }
        };
        *c.lock().unwrap().entry(k).or_default() += 1;
    });
    let device = "6d2c1a30-1c5e-4c51-9a8e-3b1f0c7d2e10".to_string();
    let m = match Messenger::connect(&cookies, Config::new(device), on_event).await {
        Ok(m) => m,
        Err(e) => {
            println!("connect: {e}");
            return;
        }
    };
    let s = m.session();
    println!(
        "session: fb_dtsg {} chars, lsd {} chars, cat {:?} chars, revision {}, version {}, preloaded {}",
        s.fb_dtsg.len(),
        s.lsd.len(),
        s.cat.as_ref().map(String::len),
        s.revision.is_some(),
        s.version,
        s.preloaded.len()
    );
    println!("events after sync ({} ms): {:?}", started.elapsed().as_millis(), counts.lock().unwrap());
    let threads = m.threads();
    let mut types: BTreeMap<i64, usize> = BTreeMap::new();
    for t in &threads {
        *types.entry(t.thread_type).or_default() += 1;
    }
    let named = threads.iter().filter(|t| m.display_name(t.thread_key).is_some()).count();
    let pictured = threads.iter().filter(|t| t.picture_url.is_some()).count();
    let unread = threads.iter().filter(|t| t.unread()).count();
    println!("threads: {} (by type {types:?}), named {named}, with picture {pictured}, unread {unread}", threads.len());
    let contacts = m.contacts();
    println!(
        "contacts: {}, named {}, with picture {}, complete rows {}",
        contacts.len(),
        contacts.iter().filter(|c| c.name.is_some()).count(),
        contacts.iter().filter(|c| c.picture_url.is_some()).count(),
        contacts.iter().filter(|c| c.complete).count()
    );
    let parts: usize = threads.iter().map(|t| m.participants(t.thread_key).len()).sum();
    let msgs: usize = threads.iter().map(|t| m.messages(t.thread_key).len()).sum();
    println!("participants: {parts}, messages (non-encrypted chats): {msgs}");
    if let Ok(who) = std::env::var("MSGR_MARK_READ_WITH")
        && let Ok(who) = who.parse::<i64>()
        && let Some(t) = threads.iter().find(|t| m.participants(t.thread_key).iter().any(|p| p.contact_id == who))
    {
        println!("mark read (type {}, unread {}): {:?}", t.thread_type, t.unread(), m.mark_read(t.thread_key, t.last_activity_ms).await.map_err(|e| e.to_string()));
    }
    if std::env::var("MSGR_FETCH").is_ok() {
        for t in threads.iter().filter(|t| !t.is_e2ee()) {
            let r = m.fetch_messages(t.thread_key).await;
            println!("fetch messages: {:?}, kept now {}", r.map_err(|e| e.to_string()), m.messages(t.thread_key).len());
        }
    }
    let more = m.fetch_more_threads().await;
    println!("more threads: {:?}, threads now {}", more.map_err(|e| e.to_string()), m.threads().len());
    // Listen a little for live changes.
    let secs: u64 = std::env::var("MSGR_LISTEN").ok().and_then(|s| s.parse().ok()).unwrap_or(5);
    tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
    println!("connected: {}, events: {:?}", m.is_connected(), counts.lock().unwrap());
    m.close();
}
