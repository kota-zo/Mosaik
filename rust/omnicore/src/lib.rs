//! omnicore: Omnichat's core. One store and one typed API for every network; the apps
//! (Kotlin through UniFFI) send commands to [`Core`] and get [`Event`]s back.

use std::path::PathBuf;
use std::sync::Arc;

mod accounts;
/// Every engine method by name, with JSON arguments (the desktop shell, a paired PC).
pub mod dispatch;
mod dispatch_args;
mod cdn;
mod client_id;
mod chrome_net;
mod crash;
mod engine;
mod engine_local;
mod engine_paid;
mod engine_private;
mod private_space;
mod shield;
mod engine_chat;
mod engine_link;
mod engine_link_move;
mod engine_link_own;
#[cfg(test)]
mod engine_link_tests;
mod link;
/// Mosaik Home: a computer that stays on holds the accounts, the other devices follow it.
pub mod home;
mod engine_send;
mod engine_stickers;
mod engine_ig;
mod engine_ig_social;
mod engine_ig_follow;
mod engine_ig_unfollow;
mod engine_ig_check;
mod engine_tt_social;
mod engine_dc;
mod engine_snap;
mod engine_snap_story;
mod engine_story_post;
mod engine_call;
mod engine_msgr;
mod engine_sg;
mod engine_gm;
mod engine_poll;
mod polls;
mod ig;
mod ig_login;
pub mod fb_login;
mod pwenc;
mod tg;
mod dc;
mod dc_guild;
mod dc_rich;
mod dc_voice;
mod richtext;
mod rtc_audio;
mod video_rate;
mod snap;
mod tt;
mod linkedin;
mod slack;
mod engine_li;
mod engine_slack;
pub(crate) mod signal;
mod messenger;
mod names;
mod said;
/// Messenger (Lightspeed + encrypted chats); public for the lab checks.
#[doc(hidden)]
pub mod msgr;
mod sms;
/// RCS through a pairing with Google Messages.
mod gm;
mod engine_wa;
mod engine_wa_more;
mod engine_tg;
mod engine_signal;
mod fts;
/// Encryption at rest of the databases and session files (the device's data key).
pub mod at_rest;
#[cfg(test)]
mod fuzz_tests;
mod inbox;
mod instagram;
mod older;
mod premium;
pub use premium::bind_install;
mod server;
mod store;
mod wa;
mod tg_session;
mod tg_format;
mod transcribe;
pub use transcribe::supported as can_transcribe;
mod whatsapp;

pub use engine::{Engine, EngineError};
pub use engine_paid::{MCP_CALL_TRIAL_SECONDS, MCP_TOOLS, McpCredit, McpCredits, TRIAL_UNREACHABLE, mcp_tools_table};
pub use premium::{AppTier, McpTier};
pub use inbox::ChangeListener;

uniffi::setup_scaffolding!();

// ---- The app ⇄ core protocol ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Network {
    Whatsapp,
    Telegram,
    Instagram,
}

impl Network {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Network::Whatsapp => "whatsapp",
            Network::Telegram => "telegram",
            Network::Instagram => "instagram",
        }
    }
    pub(crate) fn from_key(s: &str) -> Option<Self> {
        match s {
            "whatsapp" => Some(Network::Whatsapp),
            "telegram" => Some(Network::Telegram),
            "instagram" => Some(Network::Instagram),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ChatKind {
    Direct,
    Group,
    Channel,
}

impl ChatKind {
    pub(crate) fn key(self) -> &'static str {
        match self {
            ChatKind::Direct => "direct",
            ChatKind::Group => "group",
            ChatKind::Channel => "channel",
        }
    }
    pub(crate) fn from_key(s: &str) -> Self {
        match s {
            "group" => ChatKind::Group,
            "channel" => ChatKind::Channel,
            _ => ChatKind::Direct,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Status {
    Pending,
    Sent,
    Delivered,
    Read,
    Played,
    Failed,
}

impl Status {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Sent => "sent",
            Status::Delivered => "delivered",
            Status::Read => "read",
            Status::Played => "played",
            Status::Failed => "failed",
        }
    }
    pub(crate) fn from_key(s: &str) -> Self {
        match s {
            "pending" => Status::Pending,
            "delivered" => Status::Delivered,
            "read" => Status::Read,
            "played" => Status::Played,
            "failed" => Status::Failed,
            _ => Status::Sent,
        }
    }
}

/// What a message holds. Grows as networks move over (stickers, polls, stories, posts…).
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum Content {
    Text { text: String },
    /// A photo, video, voice note, document or sticker (kind says which); not downloaded yet.
    Media { kind: String, caption: String, mime: String },
    /// Something this version doesn't show yet (label says what).
    Unsupported { label: String },
}

impl Content {
    pub(crate) fn preview(&self) -> String {
        match self {
            Content::Text { text } => text.clone(),
            Content::Media { kind, caption, .. } => {
                let icon = match kind.as_str() {
                    "image" => "📷",
                    "video" => "🎥",
                    "audio" => "🎤",
                    "sticker" => "💟",
                    _ => "📎",
                };
                if caption.is_empty() { format!("{icon} {kind}") } else { format!("{icon} {caption}") }
            }
            Content::Unsupported { label } => label.clone(),
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct Chat {
    pub id: String,
    pub network: Network,
    pub account: String,
    pub kind: ChatKind,
    pub name: String,
    pub avatar: String,
    pub last_ts: i64,
    pub last_text: String,
    pub unread: u32,
    pub muted: bool,
    pub archived: bool,
    pub pinned: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct Message {
    pub chat: String,
    pub id: String,
    pub sender: String,
    pub sender_name: String,
    pub mine: bool,
    /// Unix milliseconds.
    pub ts: i64,
    pub content: Content,
    pub reply_to: Option<String>,
    pub status: Status,
    pub edited: bool,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum AccountState {
    /// No session: pairing is needed.
    LoggedOut,
    Connecting,
    /// Waiting for the phone to scan a QR code or enter a pairing code.
    Pairing,
    Connected,
    Disconnected { reason: String },
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum Event {
    AccountChanged { network: Network, state: AccountState },
    /// A QR code to show (the network app scans it to link this device).
    PairQr { network: Network, code: String },
    /// A code to type in the network's app ("link with phone number").
    PairCode { network: Network, code: String },
    ChatChanged { chat: String },
    MessageAdded { message: Message },
    MessageStatus { chat: String, id: String, status: Status },
    Typing { chat: String, who: String, on: bool },
}

#[uniffi::export(with_foreign)]
pub trait CoreListener: Send + Sync {
    fn on_event(&self, event: Event);
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum CoreError {
    #[error("{0}")]
    Failed(String),
    #[error("not connected")]
    NotConnected,
    #[error("unknown chat")]
    UnknownChat,
}

impl From<anyhow::Error> for CoreError {
    fn from(e: anyhow::Error) -> Self {
        CoreError::Failed(e.to_string())
    }
}

// ---- The core ----

pub(crate) struct Shared {
    pub dir: PathBuf,
    pub store: store::Store,
    pub listener: Arc<dyn CoreListener>,
}

impl Shared {
    pub fn emit(&self, e: Event) {
        self.listener.on_event(e);
    }
}

#[derive(uniffi::Object)]
pub struct Core {
    shared: Arc<Shared>,
    rt: tokio::runtime::Runtime,
    wa: whatsapp::WhatsApp,
    ig: instagram::Instagram,
}

#[uniffi::export]
impl Core {
    /// Opens the core on data_dir (created if needed). Events go to listener, from the core's
    /// own threads.
    #[uniffi::constructor]
    pub fn new(data_dir: String, listener: Arc<dyn CoreListener>) -> Result<Arc<Self>, CoreError> {
        init_logging();
        let dir = PathBuf::from(data_dir);
        std::fs::create_dir_all(&dir).map_err(|e| CoreError::Failed(e.to_string()))?;
        let store = store::Store::open(&dir).map_err(|e| CoreError::Failed(e.to_string()))?;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("omnicore")
            .build()
            .map_err(|e| CoreError::Failed(e.to_string()))?;
        let shared = Arc::new(Shared { dir, store, listener });
        let wa = whatsapp::WhatsApp::new(shared.clone());
        let ig = instagram::Instagram::new(shared.clone());
        Ok(Arc::new(Self { shared, rt, wa, ig }))
    }

    /// Connects WhatsApp: resumes the saved session, or starts pairing (a QR code, and a code
    /// for phone when given) when there is none.
    pub fn whatsapp_connect(&self, pair_phone: Option<String>) {
        let wa = self.wa.clone();
        self.rt.spawn(async move { wa.connect(pair_phone).await });
    }

    pub fn whatsapp_state(&self) -> AccountState {
        self.wa.state()
    }

    /// Unlinks this device from WhatsApp and forgets the session.
    pub fn whatsapp_logout(&self) -> Result<(), CoreError> {
        let wa = self.wa.clone();
        self.rt.block_on(async move { wa.logout().await })
    }

    // ---- Instagram ----

    pub fn instagram_state(&self) -> AccountState {
        self.ig.state()
    }

    /// Connects with the cookies of an instagram.com login ("a=1; b=2") and that web
    /// view's user agent; empty cookies reuse the saved ones.
    pub fn instagram_connect(&self, cookies: String, user_agent: String) -> Result<(), CoreError> {
        let ig = self.ig.clone();
        self.rt.block_on(async move { ig.connect(cookies, user_agent).await })
    }

    pub fn instagram_logout(&self) {
        self.ig.logout()
    }

    /// Adds (on) or removes a reaction. Instagram only for now.
    pub fn react(&self, chat: String, message: String, emoji: String, on: bool) -> Result<(), CoreError> {
        match self.shared.store.remote_of(&chat) {
            Some((Network::Instagram, _, remote)) => {
                let ig = self.ig.clone();
                self.rt.block_on(async move { ig.react(&remote, &message, &emoji, on).await })
            }
            Some(_) => Err(CoreError::Failed("not supported yet".into())),
            None => Err(CoreError::UnknownChat),
        }
    }

    /// Takes a sent message back for everyone. Instagram only for now.
    pub fn unsend(&self, chat: String, message: String) -> Result<(), CoreError> {
        match self.shared.store.remote_of(&chat) {
            Some((Network::Instagram, _, remote)) => {
                let ig = self.ig.clone();
                self.rt.block_on(async move { ig.unsend(&remote, &message).await })
            }
            Some(_) => Err(CoreError::Failed("not supported yet".into())),
            None => Err(CoreError::UnknownChat),
        }
    }

    pub fn chats(&self) -> Vec<Chat> {
        self.shared.store.chats()
    }

    /// A chat's messages, oldest first: the newest `limit` before `before` (Unix ms) or now.
    pub fn messages(&self, chat: String, before: Option<i64>, limit: u32) -> Vec<Message> {
        self.shared.store.messages(&chat, before, limit)
    }

    /// Sends text; returns the new message (status Pending, then MessageStatus events).
    pub fn send_text(&self, chat: String, text: String, reply_to: Option<String>) -> Result<Message, CoreError> {
        let (network, _account, remote) = self.shared.store.remote_of(&chat).ok_or(CoreError::UnknownChat)?;
        match network {
            Network::Whatsapp => {
                let wa = self.wa.clone();
                self.rt.block_on(async move { wa.send_text(&chat, &remote, &text, reply_to).await })
            }
            // Telegram lives in the engine (tg.rs) now.
            Network::Telegram => Err(CoreError::Failed("not supported yet".into())),
            Network::Instagram => {
                let ig = self.ig.clone();
                self.rt.block_on(async move { ig.send_text(&chat, &remote, &text, reply_to).await })
            }
        }
    }

    /// The chat was read here: clears its count and tells the network.
    pub fn mark_read(&self, chat: String) {
        self.shared.store.mark_read(&chat);
        self.shared.emit(Event::ChatChanged { chat: chat.clone() });
        match self.shared.store.remote_of(&chat) {
            Some((Network::Whatsapp, _, remote)) => {
                let wa = self.wa.clone();
                let ids = self.shared.store.unread_ids(&chat, 20);
                self.rt.spawn(async move { wa.mark_read(&remote, ids).await });
            }
            Some((Network::Instagram, _, remote)) => {
                let ig = self.ig.clone();
                let last = self.shared.store.unread_ids(&chat, 1).into_iter().next().map(|(id, _)| id);
                self.rt.spawn(async move { ig.mark_read(&remote, last).await });
            }
            Some((Network::Telegram, _, _)) | None => {}
        }
    }
}

/// A QR code as a square of modules (row by row, true = dark), for the app to draw.
#[derive(Debug, Clone, uniffi::Record)]
pub struct QrMatrix {
    pub size: u32,
    pub dark: Vec<bool>,
}

#[uniffi::export]
pub fn qr_matrix(data: String) -> Option<QrMatrix> {
    let code = qrcode::QrCode::new(data.as_bytes()).ok()?;
    let size = code.width() as u32;
    let dark = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    Some(QrMatrix { size, dark })
}

/// Reads a QR code in a camera frame (8-bit luminance, `width` × `height`, row by row): its
/// text, if one is found (the phone scanning the computer's pairing code).
#[uniffi::export]
pub fn qr_decode(luma: Vec<u8>, width: u32, height: u32, row_stride: u32) -> Option<String> {
    let (w, h, stride) = (width as usize, height as usize, (row_stride as usize).max(width as usize));
    if w == 0 || h == 0 || luma.len() < stride * (h - 1) + w {
        return None;
    }
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| luma[y * stride + x]);
    img.detect_grids().into_iter().find_map(|g| g.decode().ok().map(|(_, text)| text))
}

/// The browser a network's pages are opened as in the app's web views (the one the engine's
/// requests then name), so the page and the engine are the same client.
#[uniffi::export]
pub fn web_user_agent(network: String) -> String {
    client_id::web_user_agent(&network)
}

/// What the app's web views and video player must say of the desktop Chrome a User-Agent names,
/// as JSON (empty when it names none): its client hints for the web view
/// (`brands` [{brand, major, full}], `full_version`, `platform`, `platform_version`,
/// `architecture`, `bitness`, `model`, `mobile`) and the headers of a `<video>` it loads
/// (`video_headers`, without Referer, which the caller adds per site).
#[uniffi::export]
pub fn browser_profile(user_agent: String) -> String {
    client_id::browser_profile(&user_agent)
}

/// Mosaik's version ("1.0.0-beta.2"), before the engine opens: Telegram's session list and
/// Signal's User-Agent give it.
#[uniffi::export]
pub fn set_app_version(version: String) {
    client_id::set_app_version(&version);
}

/// The device's data key (32 random bytes, kept by the Keystore on Android, by the system's
/// keyring on a computer), before the engine opens: its databases and session files are
/// encrypted with it, those still in the clear converted at open (at_rest.rs). Without it the
/// engine keeps working on plain files, and refuses to open encrypted ones.
#[uniffi::export]
pub fn set_storage_key(key: Vec<u8>) -> Result<(), EngineError> {
    let key = zeroize::Zeroizing::new(key);
    at_rest::set_key(&key).map_err(EngineError::msg)
}

/// One TLS provider for the whole process (ring, as the engine's own TLS uses): a library whose
/// HTTP or WebSocket client is built without one of its own takes this one, instead of
/// panicking at its first connection (WhatsApp's did, 14 Dec 2026). Done once; harmless again.
pub(crate) fn init_tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn init_logging() {
    #[cfg(target_os = "android")]
    android_logger::init_once(android_logger::Config::default().with_tag("omnicore").with_max_level(log::LevelFilter::Info));
}
