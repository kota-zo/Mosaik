//! Mosaik Home: one computer that stays on (the Home, `host.rs`) holds the accounts and is the
//! only one to talk to the networks; the phone and the other computers (the clients, `client.rs`)
//! follow it. The design is in docs/dev/mosaik-home.md.
//!
//! What is shared with paired devices (link/): the Noise handshakes and the check code
//! (link/noise.rs), what carries the bytes (link/pipe.rs) and the relay, one room per client, the
//! Home on its "pc" side and the client on its "phone" side. What differs, hence a module of its
//! own rather than another role in link/mod.rs:
//! - the Home shows the QR code **and** gives the yes: it is the one whose messages are at stake;
//! - several clients at once, each with its place in a numbered journal (journal.rs);
//! - what a client asks for carries an ID of its own, done once whatever the line does (ops.rs).
//!
//! Settings: `link.key.home` (this device's long-term key for Home; the prefix has it sealed),
//! `home.devices` (Home: its clients), `home.host` (client: its Home), `home.epoch` and
//! `home.cursor` (client: its place in the Home's journal).

pub mod client;
pub mod host;
mod journal;
mod ops;
#[cfg(test)]
mod tests;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::inbox::Inbox;
use crate::link::QrOffer;
use crate::link::noise::{Channel, Keypair};
use crate::link::pipe::{Frame, Pipe};

pub use client::Client;
pub use host::{Host, Options};

/// The version of what a Home and a client say to each other.
pub const PROTOCOL: u32 = 1;
/// The Home's port on the local network (the next free one up to +9). Not link/'s range: both
/// can run on one computer.
pub const PORT: u16 = 47841;
/// The networks a Home logs in to for now.
pub const NETWORKS: [&str; 2] = ["whatsapp", "telegram"];

/// How long a step of a handshake may take.
const STEP: Duration = Duration::from_secs(20);
/// How long one frame may take to leave: past it the line is dead.
const SEND: Duration = Duration::from_secs(20);
/// An end-to-end ping this often, and the line is dropped when nothing came for `SILENCE`.
const PING: Duration = Duration::from_secs(30);
const SILENCE: Duration = Duration::from_secs(100);
/// How often a Home waiting in a relay room asks the relay whether it is still there.
const RELAY_PING: Duration = Duration::from_secs(45);
/// How long the user has to compare the codes.
const CONFIRM_TTL: Duration = Duration::from_secs(120);

/// First byte of a connection: a pairing, or a paired client coming back.
const PAIR: u8 = b'H';
const BACK: u8 = b'h';

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Msg {
    // ---- Pairing ----
    /// Both ways: who this is, and its long-term key (hex).
    Hello { v: u32, name: String, platform: String, key: String },
    /// The Home's user said yes: the relay room both use from then on, and the Home's addresses.
    Accepted {
        room: String,
        #[serde(default)]
        addrs: Vec<String>,
        #[serde(default)]
        relay: String,
    },
    /// The client stored its Home: only then does the Home keep the client.
    Stored,
    /// A pairing ended: "refused", "expired", "used", "leaked", "outdated", "plan".
    Reject {
        #[serde(default)]
        why: String,
    },
    // ---- A session ----
    /// The client's first message: where it is in the journal (`epoch` "" when nowhere).
    Open { v: u32, epoch: String, cursor: i64 },
    Welcome {
        v: u32,
        epoch: String,
        /// Over the number of devices of the Home's plan: nothing more is sent.
        #[serde(default)]
        paused: bool,
        #[serde(default)]
        addrs: Vec<String>,
        #[serde(default)]
        relay: String,
    },
    /// A piece of the journal, or of a snapshot. One at a time: the next one waits for its `Ack`.
    Batch {
        n: u64,
        items: Vec<Value>,
        /// End of a snapshot: every chat there is.
        #[serde(default)]
        keep: Option<Vec<String>>,
        /// The client's place once this is applied (none in the middle of a snapshot).
        #[serde(default)]
        upto: Option<i64>,
    },
    Ack { n: u64 },
    /// Something to do, once, whatever the number of times it is asked (`op`: the client's ID).
    Op { op: String, method: String, args: Value },
    /// `state`: "done", "failed", "uncertain" (the Home stopped in the middle: it may have been
    /// sent) or "retry" (nothing was done).
    OpResult {
        op: String,
        state: String,
        #[serde(default)]
        result: Value,
        #[serde(default)]
        error: String,
    },
    /// Something to read: "history" or "media".
    Get { id: u64, what: String, args: Value },
    GetResult {
        id: u64,
        #[serde(default)]
        ok: Option<Value>,
        #[serde(default)]
        err: Option<String>,
    },
    /// The Home's accounts and their state: `[{network, id, name, state}]`.
    Accounts { list: Value },
    /// The Home closes: "revoked", "stopping", "replaced", "plan" (what is paused changed), "outdated".
    Bye {
        #[serde(default)]
        why: String,
    },
    Ping,
    Pong,
}

/// An encrypted connection.
struct Secure {
    p: Pipe,
    ch: Channel,
}

impl Secure {
    async fn send(&mut self, m: &Msg) -> Result<(), String> {
        for f in self.ch.seal(&serde_json::to_vec(m).map_err(|e| e.to_string())?)? {
            tokio::time::timeout(SEND, self.p.send(&f)).await.map_err(|_| "the line is stuck".to_string())??;
        }
        Ok(())
    }

    /// The next message; an error once the line closed. Cancel-safe, as `Pipe::recv` is.
    async fn recv(&mut self) -> Result<Msg, String> {
        loop {
            match self.p.recv().await? {
                Some(Frame::Data(d)) => {
                    let Some(m) = self.ch.open(&d)? else { continue };
                    match serde_json::from_slice(&m) {
                        Ok(m) => return Ok(m),
                        // A newer version's message: not a reason to stop. Never its content here.
                        Err(_) => log::info!("home: a message this version doesn't know, ignored"),
                    }
                }
                Some(Frame::Gone) => return Err("the other device left".into()),
                None => return Err("the connection closed".into()),
                Some(_) => {}
            }
        }
    }

    async fn recv_in(&mut self, t: Duration) -> Result<Msg, String> {
        tokio::time::timeout(t, self.recv()).await.map_err(|_| "the other device did not answer".to_string())?
    }
}

/// Waits in a relay room for the first message of whoever joins it. The relay answers a "ping" by
/// itself: two without an answer mean a dead line (a sleep, another network), an error here.
async fn relay_first(p: &mut Pipe) -> Result<Vec<u8>, String> {
    let Pipe::Ws(ws) = p else { return p.recv_data(STEP).await };
    let mut ping = tokio::time::interval(RELAY_PING);
    ping.tick().await;
    let mut unanswered = 0;
    loop {
        tokio::select! {
            m = ws.next() => {
                let m = m.ok_or("the relay closed")?.map_err(|e| e.to_string())?;
                unanswered = 0;
                if m.is_binary() {
                    return Ok(m.as_payload().to_vec());
                }
                if m.is_close() {
                    return Err("the relay closed".into());
                }
            }
            _ = ping.tick() => {
                if unanswered >= 2 {
                    return Err("the relay no longer answers".into());
                }
                unanswered += 1;
                ws.send(tokio_websockets::Message::text("ping")).await.map_err(|e| e.to_string())?;
            }
        }
    }
}

// ---- The QR code ----

/// The Home's QR code: link/'s fields under another name, so that a device that only knows how to
/// pair a phone with a computer refuses it instead of taking the Home for a computer.
fn qr_text(o: &QrOffer) -> String {
    o.to_text().replacen("mosaik://pair?", "mosaik://home?", 1)
}

fn qr_parse(text: &str) -> Option<QrOffer> {
    QrOffer::parse(&format!("mosaik://pair?{}", text.trim().strip_prefix("mosaik://home?")?))
}

// ---- Small things ----

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn key32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let v: Option<Vec<u8>> = (0..64).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect();
    v?.try_into().ok()
}

/// Random bytes. Panics without a source of randomness: these are secrets and IDs.
fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("the system's randomness");
    b
}

fn random_id() -> String {
    hex(&random::<16>())
}

fn unix_s() -> u64 {
    (crate::inbox::now_ms() / 1000).max(0) as u64
}

/// This device's long-term key for Home, made the first time.
fn my_key(inbox: &Inbox) -> Keypair {
    if let Some(k) = inbox.setting("link.key.home").and_then(|s| key32(&s)) {
        return Keypair::from_private(k);
    }
    let k = Keypair::generate();
    inbox.set_setting("link.key.home", &hex(&k.private));
    k
}

/// A name another device gave, safe on a terminal and in a list.
fn clean_name(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')).take(40).collect();
    if s.trim().is_empty() { "?".into() } else { s.trim().to_string() }
}

fn valid_addrs(addrs: Vec<String>) -> Vec<String> {
    addrs.into_iter().filter(|a| a.len() <= 64 && a.parse::<std::net::SocketAddr>().is_ok()).take(4).collect()
}

fn relay_of(set: &str) -> String {
    if !set.is_empty() { set.to_string() } else { crate::server::relay().unwrap_or_else(|| crate::link::DEFAULT_RELAY.into()) }
}

fn platform() -> &'static str {
    if cfg!(target_os = "android") { "android" } else if cfg!(windows) { "windows" } else { "linux" }
}
