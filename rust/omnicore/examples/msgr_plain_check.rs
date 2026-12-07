//! Lab check of the actions in non-encrypted Messenger chats, between two lab accounts only.
//! MSGR_COOKIES: the Cookie header of lab account A; MSGR_PEER: the fbid of the lab account on
//! the other side. Prints shapes and results only (no names, no message text, no IDs).
//!
//! Finds A's non-encrypted chat with the peer; without one it stops. With `MSGR_ACT=1` it
//! sends "Test Mosaik …", reacts, takes the reaction back, edits the text, then unsends it,
//! so nothing stays.
use std::sync::{Arc, Mutex};
use std::time::Duration;

use omnicore::msgr::{Config, Event, Messenger};

#[tokio::main]
async fn main() {
    let cookies = std::env::var("MSGR_COOKIES").expect("MSGR_COOKIES");
    // Without a peer: only the kinds of chats are told.
    let peer: i64 = std::env::var("MSGR_PEER").ok().and_then(|p| p.parse().ok()).unwrap_or(0);
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let s2 = seen.clone();
    let on_event = Arc::new(move |e: Event| {
        let k = match &e {
            Event::Message(m) => format!("message (attachments {}, edits {}, unsent {})", m.attachments.len(), m.edit_count, m.is_unsent),
            Event::MessageDeleted { .. } => "message deleted".into(),
            Event::MessageEdited { .. } => "message edited".into(),
            Event::Reaction { reaction, .. } => format!("reaction ({})", if reaction.is_some() { "set" } else { "removed" }),
            Event::Poll(p) => format!("poll ({} answers)", p.options.len()),
            Event::Request { pending, .. } => format!("request {pending}"),
            _ => return,
        };
        s2.lock().unwrap().push(k);
    });
    let device = "6d2c1a30-1c5e-4c51-9a8e-3b1f0c7d2e10".to_string();
    let m = match Messenger::connect(&cookies, Config::new(device), on_event).await {
        Ok(m) => m,
        Err(e) => {
            println!("connect: {e}");
            return;
        }
    };
    let threads = m.threads();
    let plain: Vec<_> = threads.iter().filter(|t| !t.is_e2ee()).map(|t| (t.thread_type, m.participants(t.thread_key).len(), m.messages(t.thread_key).len())).collect();
    println!("non-encrypted chats (type, members, messages kept): {plain:?}");
    let with_peer: Vec<_> = threads.iter().filter(|t| m.participants(t.thread_key).iter().any(|p| p.contact_id == peer)).collect();
    println!("threads {}, with the peer {} (types {:?})", threads.len(), with_peer.len(), with_peer.iter().map(|t| t.thread_type).collect::<Vec<_>>());
    let Some(t) = with_peer.iter().find(|t| !t.is_e2ee()) else {
        println!("no non-encrypted chat with the peer: nothing to try");
        m.close();
        return;
    };
    let key = t.thread_key;
    println!("non-encrypted chat: type {}, group {}, messages kept {}", t.thread_type, t.is_group(), m.messages(key).len());
    if std::env::var("MSGR_ACT").as_deref() != Ok("1") {
        m.close();
        return;
    }
    let otid = match m.send_text(key, "Test Mosaik (action check, removed right after)").await {
        Ok(o) => o,
        Err(e) => {
            println!("send: {e}");
            m.close();
            return;
        }
    };
    // Our message comes back under its server ID.
    let mut mid = None;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        mid = m.messages(key).iter().find(|x| x.offline_threading_id.as_deref() == Some(otid.as_str())).map(|x| x.message_id.clone());
        if mid.as_deref().is_some_and(|i| i.starts_with("mid.")) {
            break;
        }
    }
    let Some(mid) = mid else {
        println!("sent, but no echo");
        m.close();
        return;
    };
    println!("sent: echoed");
    println!("react: {:?}", m.react(key, &mid, "👍").await.map_err(|e| e.0));
    tokio::time::sleep(Duration::from_secs(2)).await;
    println!("react removed: {:?}", m.react(key, &mid, "").await.map_err(|e| e.0));
    tokio::time::sleep(Duration::from_secs(2)).await;
    println!("edit: {:?}", m.edit(&mid, "Test Mosaik (edited, removed right after)").await.map_err(|e| e.0));
    tokio::time::sleep(Duration::from_secs(2)).await;
    println!("unsend: {:?}", m.unsend(&mid).await.map_err(|e| e.0));
    tokio::time::sleep(Duration::from_secs(3)).await;
    println!("events: {:?}", seen.lock().unwrap());
    m.close();
}
