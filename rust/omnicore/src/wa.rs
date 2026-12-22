//! WhatsApp for the engine: a linked device on whatsapp-rust (MIT), writing every chat and
//! message into the inbox in the app's format.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use wacore::proto_helpers::MessageExt;
use wacore::types::presence::ReceiptType;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::{Bot, BotHandle, Client, Event as WaEvent, Jid, SendRequest, wa};

use crate::engine::EngineError;

/// Answering business messages (buttons, lists, quick replies).
mod answers;
/// Meta AI's answers (rich responses) as text.
mod bot_replies;
mod call;
mod cards;

/// A web page's preview reader, for the crate's fuzz tests.
#[cfg(test)]
pub(crate) fn fuzz_page_meta(html: &str) -> usize {
    let (t, d, i) = extras::page_meta(html);
    t.len() + d.len() + i.map_or(0, |i| i.len())
}

/// The vCard reader, for the crate's fuzz tests.
#[cfg(test)]
pub(crate) fn fuzz_vcard(text: &str) -> usize {
    let c = cards::parse_vcard(text);
    c.phones.len() + c.emails.len()
}
mod chat_state;
/// Reads and reactions that came before their message.
mod early_events;
/// Events and their answers, pinned messages, group invites sent.
mod events;
mod extras;
mod format;
/// Group admin: adding people, admins, settings, invite link, join requests.
mod group_admin;
mod identity;
/// Reconnects a link that stays open but carries nothing.
mod link_watch;
mod manage;
pub(crate) mod media_retry;
mod mp4;
/// Lines for what can't be read here (undecryptable messages, timer changes).
mod notices;
mod phone;
mod older;
mod push;
mod read_sync;
mod sticker_pace;
pub use call::{
    call_audio, call_sends_video, call_video_bitrate, call_video_codec, call_video_keyframe,
    call_video_receive, call_video_rotation, call_video_send,
};
pub(crate) use call::{call_account, shared_call_account};
pub(crate) use identity::jid_of_user;
#[allow(unused_imports)]
pub use manage::{poll_content, selectable};
pub(crate) use cards::{build_vcard, contact_content, event_content, first_url, invite_link_code, summary as card_summary};
pub(crate) use extras::fetch_preview;
pub use push::ChatSetting;

/// What a sent file is on WhatsApp.
pub enum Outgoing {
    Image { w: u32, h: u32 },
    Video { secs: u32, gif: bool },
    Audio { secs: u32, voice: bool, waveform: Vec<u8> },
    Document { name: String },
    Sticker,
}
use crate::inbox::{Inbox, NewMessage, now_ms};

const NET: &str = "whatsapp";

pub enum LoginEvent {
    Qr(String),
    Code(String),
    /// Linked (the account's number is stored).
    Done,
    Failed(String),
}

struct Inner {
    client: Option<Arc<Client>>,
    handle: Option<BotHandle>,
    connected: bool,
    /// When this account last said it is online (0: offline), and when each contact's
    /// presence was last asked for.
    available_at: i64,
    subscribed: std::collections::HashMap<String, i64>,
    /// A login by pairing code in progress (see `PhonePairing`).
    pair: PhonePairing,
    /// The phone's reads and the reactions that came before their message (early_events.rs).
    early: early_events::EarlyEvents,
    /// While the phone's address book is replayed whole: the contacts it named (identity.rs).
    replayed: Option<std::collections::HashSet<String>>,
}

/// A login by phone number, step by step. WhatsApp takes the request for a code
/// (`companion_hello`) only once it has offered this connection for linking, with the
/// `pair-device` that also carries the QR refs: whatsmeow's `PairPhone` asks its callers to
/// wait for the first QR, and mautrix-whatsapp waits for it before asking. whatsapp-rust's
/// `with_pair_code` asks as soon as the Noise socket is up, before that offer: the request
/// went unanswered for its 30 s, came back as a timeout ("couldn't reach WhatsApp"), and the
/// retries, also made as soon as the socket was up, met the same fate. So the code is asked
/// for here at the connection's first QR, and the QRs themselves are not shown.
#[derive(Default, Debug)]
struct PhonePairing {
    /// The number, while a login by pairing code is in progress.
    phone: Option<String>,
    /// WhatsApp offered this connection for linking (its first QR came).
    offered: bool,
    /// A code is to be asked for at the next offer.
    wanted: bool,
    /// How many times the code was asked for again after going unanswered.
    retries: u8,
}

/// What to do after a request for a pairing code went unanswered.
#[derive(Debug, PartialEq)]
enum PairRetry {
    /// Ask again now, on this connection, already offered for linking.
    Now(String),
    /// Ask again at the next offer (the connection is coming back).
    AtNextQr,
    /// Asked enough: tell the person.
    GiveUp,
}

impl PhonePairing {
    /// A new login: by phone number when `phone` is given, by QR code otherwise.
    fn start(phone: Option<String>) -> Self {
        Self { wanted: phone.is_some(), phone, offered: false, retries: 0 }
    }

    /// A QR came: the connection is offered for linking. Gives the number to ask a code
    /// for, once per offer that wants one.
    fn on_qr(&mut self) -> Option<String> {
        self.offered = true;
        if self.wanted {
            self.wanted = false;
            return self.phone.clone();
        }
        None
    }

    /// The connection closed: the next one has to be offered again before asking.
    fn on_disconnected(&mut self) {
        self.offered = false;
    }

    /// The request for a code went unanswered (WhatsApp unreachable or too slow).
    fn on_unanswered(&mut self) -> PairRetry {
        let Some(phone) = self.phone.clone() else { return PairRetry::GiveUp };
        if self.retries >= 2 {
            return PairRetry::GiveUp;
        }
        self.retries += 1;
        if self.offered {
            PairRetry::Now(phone)
        } else {
            self.wanted = true;
            PairRetry::AtNextQr
        }
    }

    /// Whether the QRs are for the login screen (a login by QR code).
    fn shows_qr(&self) -> bool {
        self.phone.is_none()
    }
}

#[derive(Clone)]
pub struct Wa {
    inbox: Arc<Inbox>,
    dir: PathBuf,
    /// The account's slot (several WhatsApp accounts: see accounts.rs).
    slot: u32,
    inner: Arc<Mutex<Inner>>,
    login_tx: mpsc::UnboundedSender<LoginEvent>,
    login_rx: Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<LoginEvent>>>,
}

fn err(e: impl std::fmt::Display) -> EngineError {
    let text = e.to_string();
    // WhatsApp's code 463: the account may not message new contacts for a while.
    if text.contains("code=463") {
        return EngineError::Failed("WhatsApp has temporarily restricted your account from messaging new contacts".into());
    }
    EngineError::Failed(text)
}

impl Wa {
    pub fn new(inbox: Arc<Inbox>, dir: PathBuf, slot: u32) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let wa = Self { inbox, dir, slot, inner: Arc::new(Mutex::new(Inner { client: None, handle: None, connected: false, available_at: 0, subscribed: Default::default(), pair: PhonePairing::default(), early: Default::default(), replayed: None })), login_tx: tx, login_rx: Arc::new(tokio::sync::Mutex::new(rx)) };
        wa.init_polls();
        wa.init_stars();
        wa.init_identity();
        wa
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// This account's setting key ("wa.me", "wa#2.me").
    pub(crate) fn skey(&self, name: &str) -> String {
        crate::accounts::slot_key("wa", self.slot, name)
    }

    /// The account rooms are filed under: its number, known from the client even before
    /// `Connected` stored it.
    pub(crate) fn login(&self) -> String {
        match self.me() {
            Some(m) => m,
            None => self.client().ok().and_then(|c| c.pn()).map(|pn| pn.to_non_ad_string()).unwrap_or_default(),
        }
    }

    pub fn paired(&self) -> bool {
        self.inbox.setting(&self.skey("me")).is_some_and(|m| !m.is_empty())
    }

    /// The account's ID (its phone number JID), once linked.
    pub fn me(&self) -> Option<String> {
        self.inbox.setting(&self.skey("me")).filter(|m| !m.is_empty())
    }

    pub fn my_name(&self) -> String {
        let me = self.me().unwrap_or_default();
        let name = self.inbox.setting(&self.skey("name")).unwrap_or_default();
        if name.is_empty() { format!("+{}", me.split(['@', ':']).next().unwrap_or_default()) } else { name }
    }

    /// The account's state as the app's accounts screen reads it.
    pub fn bridge_state(&self) -> &'static str {
        if self.lock().connected { "CONNECTED" } else { "CONNECTING" }
    }

    fn client(&self) -> Result<Arc<Client>, EngineError> {
        self.lock().client.clone().ok_or_else(|| err("WhatsApp is not connected"))
    }

    /// Forgets the steps an older login left (call before starting a new one).
    pub fn drain_login(&self) {
        if let Ok(mut rx) = self.login_rx.try_lock() {
            while rx.try_recv().is_ok() {}
        }
    }

    /// The next step of a login in progress (waits up to 3 minutes), while `alive`: a login
    /// given up (its terminal closed) must not take the code meant for the next one.
    pub async fn next_login_event(&self, alive: impl Fn() -> bool) -> LoginEvent {
        let gone = || LoginEvent::Failed("login session ended, start again".into());
        let until = tokio::time::Instant::now() + Duration::from_secs(180);
        while tokio::time::Instant::now() < until {
            // Let go of between two looks, so that a newer login gets its turn.
            let mut rx = self.login_rx.lock().await;
            if !alive() {
                return gone();
            }
            match tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
                Ok(Some(e)) if alive() => return e,
                Ok(Some(e)) => {
                    let _ = self.login_tx.send(e);
                    return gone();
                }
                Ok(None) => return LoginEvent::Failed("login ended".into()),
                Err(_) => {}
            }
        }
        LoginEvent::Failed("The code expired. Start again.".into())
    }

    /// Connects: resumes the saved session, or links a new one (pair: Some(phone) for a
    /// pairing code, Some("") for a QR code).
    pub async fn connect(&self, pair: Option<String>) {
        if self.lock().handle.is_some() {
            if pair.is_none() {
                return;
            }
            self.disconnect();
        }
        log::info!("whatsapp: connecting (new login: {})", pair.is_some());
        let path = self.dir.join(crate::accounts::slot_file("whatsapp", "db", self.slot));
        // A new login links a new device. The store may still hold a device WhatsApp unlinked
        // (removed from Linked devices on the phone): resumed, it is refused at once (401)
        // and no code ever comes. So a new login always starts from an empty store.
        if pair.is_some() {
            forget_store(&path);
        }
        let backend = match crate::at_rest::whatsapp_store(&path).await {
            Ok(b) => b,
            Err(e) => {
                let _ = self.login_tx.send(LoginEvent::Failed(e.to_string()));
                return;
            }
        };
        let (code, events) = (self.clone(), self.clone());
        crate::init_tls();
        let builder = Bot::builder()
            .with_backend(backend)
            .with_device_props(crate::client_id::whatsapp_device_props())
            // Online only while a chat is on screen (`view`), never by itself at each
            // (re)connection: otherwise ghost mode would show the account online, and the
            // phone would stop being notified while Mosaik runs.
            .with_presence_policy(whatsapp_rust::PresencePolicy::Manual)
            .on_pair_code(move |c, _timeout| {
                let w = code.clone();
                async move {
                    let _ = w.login_tx.send(LoginEvent::Code(c));
                }
            })
            .on_event(move |e, client| {
                let w = events.clone();
                async move { w.on_event(&e, &client).await }
            });
        // The QRs and the code are both handled in `on_event` (see `PhonePairing`).
        let by_phone = pair.filter(|p| !p.is_empty());
        self.lock().pair = PhonePairing::start(by_phone.clone());
        let bot = match builder.build().await {
            Ok(b) => b,
            Err(e) => {
                let _ = self.login_tx.send(LoginEvent::Failed(e.to_string()));
                return;
            }
        };
        let client = bot.client();
        // The phone's language and region, as WhatsApp Web sends its browser's.
        client.set_client_profile(crate::client_id::whatsapp_profile()).await;
        // Known before the Bot runs: its first QR may come before `spawn` returns, and
        // `on_event` only takes the QRs of the current client.
        self.lock().client = Some(client.clone());
        let handle = bot.spawn();
        self.lock().handle = Some(handle);
        self.watch_link(&client);
        if by_phone.is_some() {
            // WhatsApp never offered the connection for linking (no QR): say so instead of
            // leaving the login screen waiting for its 3 minutes.
            let w = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(PAIR_OFFER_WAIT).await;
                let stuck = {
                    let i = w.lock();
                    i.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, &client)) && i.pair.phone.is_some() && i.pair.wanted
                };
                if stuck && !client.is_logged_in() {
                    log::warn!("whatsapp: no offer to link after {PAIR_OFFER_WAIT:?}");
                    let _ = w.login_tx.send(LoginEvent::Failed(pair_code_failure("socket wait timed out", None).into()));
                }
            });
        }
    }

    /// Asks WhatsApp for a pairing code, on a connection it offered for linking. The code
    /// comes as `PairingCode` (shown by `on_pair_code`), a failure as `PairingCodeError`.
    fn ask_pair_code(&self, client: Arc<Client>, phone: String) {
        let w = self.clone();
        tokio::spawn(async move {
            if !w.lock().client.as_ref().is_some_and(|c| Arc::ptr_eq(c, &client)) || client.is_logged_in() {
                return;
            }
            log::info!("whatsapp: asking for a pairing code");
            if let Err(e) = client.pair_with_code(PairCodeOptions { phone_number: phone, ..Default::default() }).await {
                log::warn!("whatsapp: pairing code: {e}");
            }
        });
    }

    pub fn disconnect(&self) {
        let (client, handle) = {
            let mut i = self.lock();
            i.connected = false;
            (i.client.take(), i.handle.take())
        };
        // Aborting the run loop alone left the client's own tasks running (its keepalive went
        // on pinging the old socket, a ghost of this device beside the next connection): they
        // are told to stop first. Nothing is written to the store here, as a new login removes
        // it right after.
        if let Some(c) = client {
            c.signal_shutdown_sync();
        }
        if let Some(h) = handle {
            h.abort();
        }
    }

    /// The phone changed networks: the library drops the transport and dials again at once,
    /// with the same client. (A new Bot each time left the old one's keepalive and store
    /// behind, and two network changes close together could build two Bots for one device.)
    pub async fn reconnect(&self) {
        let client = self.lock().client.clone();
        match client {
            Some(c) => c.reconnect_immediately().await,
            None => self.connect(None).await,
        }
    }

    pub async fn logout(&self) {
        if let Ok(c) = self.client() {
            let _ = c.logout().await;
        }
        self.disconnect();
        self.inbox.set_setting(&self.skey("me"), "");
        self.forget_identity();
        forget_store(&self.dir.join(crate::accounts::slot_file("whatsapp", "db", self.slot)));
    }

    #[cfg(test)]
    pub(crate) async fn simulate_pair_success(&self) {
        use wacore::types::events::PairSuccess;
        // Build the client without starting its network loop.
        let store = crate::at_rest::whatsapp_store(&self.dir.join("pair-test.db")).await.unwrap();
        let bot = Bot::builder().with_backend(store).build().await.unwrap();
        let paired = PairSuccess::builder()
            .id("15550100000:4@s.whatsapp.net".parse().unwrap())
            .lid("123456@lid".parse().unwrap())
            .business_name(String::new())
            .platform("android".to_owned())
            .build();
        self.on_event(&WaEvent::PairSuccess(paired), &bot.client()).await;
        // Fail immediately instead of waiting for the three-minute login timeout.
        assert_eq!(self.login_rx.lock().await.len(), 1);
    }

    async fn on_event(&self, e: &WaEvent, client: &Arc<Client>) {
        match e {
            WaEvent::IncomingCall(call) => self.on_call(call),
            WaEvent::MissedCall(m) => self.on_missed_call(m),
            WaEvent::UndecryptableMessage(u) => self.on_unreadable(u),
            WaEvent::Connected(_) => {
                log::info!("whatsapp: connected");
                self.lock().connected = true;
                if let Some(pn) = client.pn() {
                    let me = pn.to_non_ad_string();
                    let was = self.me();
                    if was.as_ref().is_some_and(|w| *w != me) {
                        // Another account in this slot: nothing of the last one's address book.
                        self.forget_identity();
                    }
                    self.inbox.set_setting(&self.skey("me"), &me);
                    if was.is_none() {
                        // Just linked: the phone was there.
                        self.phone_seen(now_ms());
                        let _ = self.login_tx.send(LoginEvent::Done);
                    }
                }
                self.phone_known();
                self.scope_names();
                self.inbox.emit("bridge_state", "", "", NET, Some(json!({ "state_event": "CONNECTED" })));
                // Group names and members, and pictures: read again at each connection.
                let (wa, c) = (self.clone(), client.clone());
                tokio::spawn(async move { wa.sync_identities(c).await });
                // Votes still waiting for their poll's secret (polls from the phone's history).
                self.retry_waiting_votes();
            }
            // Linked: told at once. The connection that follows (WhatsApp closes the stream
            // to restart it) may be slow or fail, and the same account linked again in this
            // slot is already known: waiting for either left the login screen waiting while
            // the phone showed the device linked.
            WaEvent::PairSuccess(p) => {
                let me = p.id.to_non_ad_string();
                log::info!("whatsapp: linked");
                if self.me().is_some_and(|w| w != me) {
                    self.forget_identity();
                }
                self.inbox.set_setting(&self.skey("me"), &me);
                self.phone_seen(now_ms());
                let _ = self.login_tx.send(LoginEvent::Done);
            }
            WaEvent::Disconnected(_) => {
                {
                    let mut i = self.lock();
                    i.connected = false;
                    i.pair.on_disconnected();
                }
                self.inbox.emit("bridge_state", "", "", NET, Some(json!({ "state_event": "TRANSIENT_DISCONNECT" })));
            }
            WaEvent::PairError(p) => {
                log::warn!("whatsapp: pairing failed: {}", p.error);
                let _ = self.login_tx.send(LoginEvent::Failed(
                    "WhatsApp refused to link this device. Try again, or link with the QR code instead.".into(),
                ));
            }
            // A QR: shown for a login by QR code; for a login by phone number, the sign that
            // WhatsApp now takes the request for a code (see `PhonePairing`).
            WaEvent::PairingQrCode(q) => {
                let (show, ask) = {
                    let mut i = self.lock();
                    if !i.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, client)) {
                        return;
                    }
                    (i.pair.shows_qr(), i.pair.on_qr())
                };
                if show {
                    let _ = self.login_tx.send(LoginEvent::Qr(q.code.clone()));
                }
                if let Some(phone) = ask {
                    self.ask_pair_code(client.clone(), phone);
                }
            }
            // No code is coming for this number: without this the login screen waited forever.
            WaEvent::PairingCodeError(p) => {
                log::warn!("whatsapp: no pairing code: {} (refusal {:?})", p.error, p.rejection);
                // Unanswered (a slow or lost connection), not refused: ask again, twice at
                // most, on a connection offered for linking, instead of blaming the number.
                if p.rejection.is_none() && pair_code_unreachable(&p.error) {
                    let retry = {
                        let mut i = self.lock();
                        if i.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, client)) { i.pair.on_unanswered() } else { PairRetry::GiveUp }
                    };
                    match retry {
                        PairRetry::Now(phone) => {
                            log::info!("whatsapp: asking for the pairing code again");
                            self.ask_pair_code(client.clone(), phone);
                            return;
                        }
                        PairRetry::AtNextQr => {
                            log::info!("whatsapp: asking for the pairing code again once WhatsApp offers to link");
                            return;
                        }
                        PairRetry::GiveUp => {}
                    }
                }
                let _ = self.login_tx.send(LoginEvent::Failed(pair_code_failure(&p.error, p.rejection).into()));
            }
            WaEvent::LoggedOut(_) => {
                self.inbox.set_setting(&self.skey("me"), "");
                self.phone_forget();
                self.forget_identity();
                self.lock().connected = false;
                self.inbox.emit("bridge_state", "", "", NET, Some(json!({ "state_event": "BAD_CREDENTIALS" })));
                self.inbox.emit("accounts", "", "", NET, None);
            }
            WaEvent::SelfPushNameUpdated(n) => self.inbox.set_setting(&self.skey("name"), &n.new_name),
            WaEvent::ContactUpdate(c) => {
                let a = &c.action;
                let jid = c.jid.to_non_ad_string();
                for other in [a.lid_jid.as_deref(), a.pn_jid.as_deref()].into_iter().flatten() {
                    self.link(&jid, other);
                }
                let name = a.full_name.as_deref().filter(|n| !n.is_empty()).or(a.first_name.as_deref()).unwrap_or_default();
                self.contact_name(&jid, name);
            }
            WaEvent::ContactRemoved(c) => self.contact_removed(&c.jid.to_non_ad_string()),
            WaEvent::PictureUpdate(p) => {
                let (wa, c, jid) = (self.clone(), client.clone(), p.jid.to_non_ad_string());
                tokio::spawn(async move { wa.picture(&c, &jid, true).await });
            }
            WaEvent::ContactUpdated(p) => {
                let (wa, c, jid) = (self.clone(), client.clone(), p.jid.to_non_ad_string());
                tokio::spawn(async move { wa.picture(&c, &jid, true).await });
            }
            WaEvent::GroupUpdate(g) => self.on_group_update(client, &g.group_jid, &g.action),
            // Chat settings changed on the phone.
            WaEvent::ArchiveUpdate(u) => self.on_archive(&u.jid.to_non_ad_string(), u.action.archived.unwrap_or(false)),
            WaEvent::PinUpdate(u) => self.on_pin(&u.jid.to_non_ad_string(), u.action.pinned.unwrap_or(false)),
            WaEvent::MuteUpdate(u) => self.on_mute(&u.jid.to_non_ad_string(), u.action.muted.unwrap_or(false), u.action.mute_end_timestamp.unwrap_or(0)),
            // Both carry the messages they cover (up to a time, in seconds): later ones are kept.
            WaEvent::MarkChatAsReadUpdate(u) => {
                let upto = u.action.message_range.as_option().and_then(|r| r.last_message_timestamp);
                self.on_mark_read(&u.jid.to_non_ad_string(), u.action.read.unwrap_or(true), upto)
            }
            WaEvent::StarUpdate(u) => {
                // Without a time of its own, a replayed star is older than anything known here.
                let ts = u.action_timestamp.map(|t| t.as_millis()).unwrap_or(if u.from_full_sync { 0 } else { now_ms() });
                self.on_star(&u.chat_jid.to_non_ad_string(), &u.message_id, u.action.starred.unwrap_or(false), ts)
            }
            WaEvent::FavoritesUpdate(u) => self.on_favorites(u.action.favorites.iter().filter_map(|f| f.id.clone()).collect(), u.timestamp.as_millis()),
            WaEvent::ClearChatUpdate(u) => {
                let upto = u.action.message_range.as_option().and_then(|r| r.last_message_timestamp);
                self.on_clear_chat(&u.jid.to_non_ad_string(), upto)
            }
            WaEvent::DeleteMessageForMeUpdate(u) => self.on_delete_for_me(&u.chat_jid.to_non_ad_string(), &u.message_id),
            WaEvent::DeleteChatUpdate(u) => {
                let upto = u.action.message_range.as_option().and_then(|r| r.last_message_timestamp);
                self.on_delete_chat(&u.jid.to_non_ad_string(), upto)
            }
            WaEvent::Messages(batch) => {
                for m in batch.messages.iter() {
                    let src = &m.info.source;
                    // Sent from the phone (device 0): it is online.
                    if src.is_from_me && src.sender.device == 0 {
                        self.phone_seen(m.info.timestamp.as_millis());
                    }
                    self.ingest(Incoming {
                        chat: &src.chat.to_non_ad_string(),
                        id: m.info.id.as_ref(),
                        sender: &src.sender.to_non_ad_string(),
                        from_me: src.is_from_me,
                        group: src.is_group,
                        push_name: &m.info.push_name,
                        ts: m.info.timestamp.as_millis(),
                        message: &m.message,
                        live: true,
                    });
                }
            }
            WaEvent::Receipt(r) => {
                // The phone's own receipt (read there): it is online.
                if r.source.is_from_me && r.source.sender.device == 0 {
                    self.phone_seen(r.timestamp.as_millis());
                }
                // A person has two IDs (phone number and LID) and a receipt may come under either:
                // the chat is looked up under both, and each message in the one that has it
                // (otherwise read messages stayed at one tick).
                let chat = r.source.chat.to_non_ad_string();
                let mut rooms: Vec<String> = std::iter::once(chat.clone()).chain(self.alias(&chat)).filter_map(|j| self.room_of(&j)).collect();
                rooms.dedup();
                // The phone read messages not here yet (still on their way, or to come with the
                // history): applied when they come.
                let own_read = r.source.is_from_me && matches!(r.r#type, ReceiptType::Read | ReceiptType::ReadSelf | ReceiptType::Played);
                if rooms.is_empty() {
                    log::info!("whatsapp receipt {:?}: no chat here for it", r.r#type);
                    if own_read {
                        let now = std::time::Instant::now();
                        let mut i = self.lock();
                        for id in &r.message_ids {
                            i.early.wait_read(&id.to_string(), now);
                        }
                    }
                    return;
                }
                let ts = r.timestamp.as_millis();
                let mut matched = 0usize;
                for id in &r.message_ids {
                    let id = id.to_string();
                    let Some(room) = rooms.iter().find(|room| self.inbox.event_of(room, &id).is_some()) else {
                        if own_read {
                            self.lock().early.wait_read(&id, std::time::Instant::now());
                        }
                        continue;
                    };
                    matched += 1;
                    match r.r#type {
                        ReceiptType::Delivered if !r.source.is_from_me => {
                            self.inbox.note_receipt(NET, room, &r.source.sender.to_non_ad_string(), &id, "delivered", ts);
                            self.inbox.set_status(room, &id, "delivered")
                        }
                        ReceiptType::Read | ReceiptType::Played if !r.source.is_from_me => {
                            let reader = r.source.sender.to_non_ad_string();
                            self.inbox.note_receipt(NET, room, &reader, &id, "read", ts);
                            if matches!(r.r#type, ReceiptType::Played) {
                                self.inbox.note_receipt(NET, room, &reader, &id, "played", ts);
                            }
                            // Read means received too (the delivery receipt may never come).
                            self.inbox.set_status(room, &id, "delivered");
                            self.inbox.receipt(NET, room, &r.source.sender.to_non_ad_string(), &id, ts);
                        }
                        _ => {}
                    }
                }
                // Read in a one-to-one chat, but none of its message IDs is known here (sent from
                // another device, or kept under another ID): read up to its time all the same,
                // else our messages stayed "Delivered" when the person had seen them.
                if matched == 0 && !r.source.is_from_me && matches!(r.r#type, ReceiptType::Read | ReceiptType::Played) {
                    let reader = r.source.sender.to_non_ad_string();
                    for room in &rooms {
                        if self.inbox.is_dm(room) {
                            self.inbox.receipt_upto(NET, room, &reader, ts);
                        }
                    }
                }
                if matched < r.message_ids.len() {
                    log::info!("whatsapp receipt {:?}: {matched} of {} messages known", r.r#type, r.message_ids.len());
                }
                if r.source.is_from_me && matches!(r.r#type, ReceiptType::Read | ReceiptType::ReadSelf) {
                    // Read on the phone: up to the messages it read.
                    let ids: Vec<String> = r.message_ids.iter().map(|i| i.to_string()).collect();
                    self.on_own_read(&rooms, &ids, ts);
                }
            }
            WaEvent::Presence(p) => {
                // Online / last seen of a person whose chat is open (see `view`).
                let from = p.from.to_non_ad_string();
                let online = matches!(p.status, wacore::types::presence::PresenceStatus::Available);
                let last_seen = p.last_seen.map(|t| t.as_millis()).unwrap_or(0);
                let rooms: Vec<String> = std::iter::once(from.clone()).chain(self.alias(&from)).filter_map(|j| self.room_of(&j)).collect();
                for room in rooms {
                    self.inbox.set_presence(&room, online, last_seen);
                }
            }
            WaEvent::ChatPresence(p) => {
                let chat = p.source.chat.to_non_ad_string();
                if let Some(room) = self.room_of(&chat) {
                    let user = Inbox::user_id(NET, &p.source.sender.to_non_ad_string());
                    let typing = format!("{:?}", p.state).to_lowercase();
                    let (timeout, kind) = if typing.contains("composing") || typing.contains("typing") {
                        (15000, if typing.contains("audio") || typing.contains("record") { "recording_media" } else { "text" })
                    } else {
                        (0, "text")
                    };
                    self.inbox.emit("typing", &room, "", NET, Some(json!({ "user_id": user, "timeout_ms": timeout, "type": kind })));
                }
            }
            WaEvent::HistorySync(h) => {
                // An answer to a request for a chat's older messages (see older.rs).
                let on_demand = h.sync_type() == wa::message::HistorySyncType::ON_DEMAND as i32;
                let hs = h.get();
                if let Some(hs) = hs {
                    for m in hs.phone_number_to_lid_mappings.iter() {
                        if let (Some(pn), Some(lid)) = (&m.pn_jid, &m.lid_jid) {
                            self.link(pn, lid);
                        }
                    }
                    for c in hs.inline_contacts.iter() {
                        if let (Some(pn), Some(lid)) = (&c.pn_jid, &c.lid_jid) {
                            self.link(pn, lid);
                        }
                        let name = c.full_name.as_deref().filter(|n| !n.is_empty()).or(c.first_name.as_deref()).unwrap_or_default();
                        if let Some(j) = c.pn_jid.as_deref().or(c.lid_jid.as_deref()) {
                            self.contact_name(j, name);
                        }
                    }
                    for p in hs.pushnames.iter() {
                        if let (Some(id), Some(name)) = (&p.id, &p.pushname) {
                            self.push_name(id, name);
                        }
                    }
                    for c in hs.conversations.iter() {
                        self.history_conversation(c, on_demand);
                    }
                }
                self.older_answer(h.peer_data_request_session_id(), on_demand, hs.map(|hs| &hs.conversations[..]).unwrap_or_default());
            }
            _ => {}
        }
    }

    fn room_of(&self, chat: &str) -> Option<String> {
        let login = self.login(); // before the database is locked
        self.inbox
            .db()
            .query_row("SELECT room_id FROM room WHERE network=? AND login_id=? AND portal_id=?", rusqlite::params![NET, login, chat], |r| r.get(0))
            .ok()
    }

    /// The room of a WhatsApp chat, created on first sight.
    fn room(&self, chat: &str, group: bool, name: &str) -> Option<String> {
        // The account: known from the client even before Connected stored it.
        // Not stored here: `Connected` stores it, and tells a new login it is done only when it
        // was not known before (storing it here would leave the login screen waiting).
        let login = self.login();
        if chat == "status@broadcast" {
            // Statuses: kept in a hidden room (no chat in the list, no notification), shown
            // as stories.
            let (room, created) = self.inbox.room_for(NET, &login, chat, false, "Status");
            if created {
                let _ = self.inbox.db().execute("UPDATE room SET kind='status', muted_until=-1 WHERE room_id=?", [&room]);
            }
            return Some(room);
        }
        if is_list(chat) {
            // The user's own broadcast list: what was sent to it, under its name on the phone
            // when the history gave it.
            let name = if name.trim().is_empty() && self.room_of(chat).is_none() { "Broadcast list" } else { name };
            return Some(self.inbox.room_for(NET, &login, chat, false, name).0).filter(|r| !r.is_empty());
        }
        if chat.ends_with("@broadcast") {
            return None;
        }
        // A person known under their other ID (phone number or LID) already has a chat: that one.
        if !group
            && identity::is_person(chat)
            && self.room_of(chat).is_none()
            && let Some(room) = self.alias(chat).and_then(|other| self.room_of(&other))
        {
            return Some(room);
        }
        // Meta AI (and WhatsApp's other AI bots): a chat named as the app names it.
        let name = if chat.ends_with("@bot") && name.trim().is_empty() { "Meta AI" } else { name };
        let (room, created) = self.inbox.room_for(NET, &login, chat, !group && !chat.ends_with("@newsletter"), name);
        if created && (group || !chat.ends_with("@newsletter")) {
            // A new chat: its picture, and for a group its name and members.
            if let Ok(c) = self.client() {
                let (wa, room2, chat2) = (self.clone(), room.clone(), chat.to_string());
                tokio::spawn(async move {
                    if let Ok(jid) = chat2.parse::<Jid>() {
                        if group {
                            wa.sync_group(&c, &room2, &jid).await;
                        } else {
                            wa.name_dm(&c, &room2, &chat2).await;
                        }
                        wa.picture(&c, &chat2, false).await;
                    }
                });
            }
        }
        Some(room)
    }

    /// A chat from a history sync. Older messages asked for (`on_demand`) leave the chat's
    /// state alone: the phone sends it as it was then.
    fn history_conversation(&self, c: &wa::Conversation, on_demand: bool) {
        let chat = c.new_jid.clone().unwrap_or_else(|| c.id.clone());
        let group = chat.ends_with("@g.us");
        // A broadcast list never written to since: no empty chat for it.
        if is_list(&chat) && c.messages.is_empty() {
            return;
        }
        for other in [c.pn_jid.as_deref(), c.lid_jid.as_deref()].into_iter().flatten() {
            self.link(&chat, other);
        }
        let name = c.name.clone().or_else(|| c.display_name.clone()).unwrap_or_default();
        let name = if group { if identity::real_name(&name) { name } else { String::new() } } else { self.best_name(&chat, &name) };
        let Some(room) = self.room(&chat, group, &name) else { return };
        // Which of the person's IDs the phone files this chat under (older.rs).
        self.note_history_chat(&room, &chat, true);
        if c.archived == Some(true) && !on_demand {
            let _ = self.inbox.db().execute("UPDATE room SET tags='[\"fi.omnichat.archived\"]' WHERE room_id=? AND tags='[]'", [&room]);
        }
        if let Some(end) = c.mute_end_time.filter(|t| *t > 0 && !on_demand) {
            let _ = self.inbox.db().execute("UPDATE room SET muted_until=? WHERE room_id=?", rusqlite::params![end as i64 * 1000, room]);
        }
        let me = self.me().unwrap_or_default();
        for hm in c.messages.iter() {
            let Some(wmi) = hm.message.as_option() else { continue };
            let Some(msg) = wmi.message.as_option() else { continue };
            let Some(key) = wmi.key.as_option() else { continue };
            // A poll's secret (what opens the votes sent to it later) comes beside the message
            // in the phone's history, not inside it as in a live one: put where polls read it.
            let with_secret;
            let msg = match wmi.message_secret.as_ref().filter(|s| s.len() == 32) {
                Some(secret) if is_poll(msg) && msg.message_context_info.as_option().and_then(|c| c.message_secret.as_ref()).is_none_or(|x| x.is_empty()) => {
                    let mut m = msg.clone();
                    m.message_context_info.get_or_insert_default().message_secret = Some(secret.clone());
                    with_secret = m;
                    &with_secret
                }
                _ => msg,
            };
            let from_me = key.from_me.unwrap_or(false);
            let sender = if from_me { me.clone() } else { key.participant.clone().or_else(|| wmi.participant.clone()).unwrap_or_else(|| chat.clone()) };
            self.ingest(Incoming {
                chat: &chat,
                id: key.id.as_deref().unwrap_or_default(),
                sender: &sender,
                from_me,
                group,
                push_name: wmi.push_name.as_deref().unwrap_or_default(),
                ts: wmi.message_timestamp.unwrap_or(0) as i64 * 1000,
                message: msg,
                live: false,
            });
            // A poll from the phone's history carries its votes with it, already opened.
            if !wmi.poll_updates.is_empty() {
                self.history_votes(&room, &chat, key.id.as_deref().unwrap_or_default(), &wmi.poll_updates);
            }
        }
        // What the phone shows as unread (and marked unread).
        if !on_demand {
            self.history_read_state(&room, c.unread_count, c.marked_as_unread);
        }
        self.inbox.emit("room", &room, "", NET, None);
    }

    fn ingest(&self, m: Incoming) {
        if m.id.is_empty() {
            return;
        }
        let base = m.message.get_base_message();
        // A live location's newer positions (sent to everyone it is shared with at once).
        if m.chat == "location@broadcast" {
            if let Some(c) = base.live_location_message.as_option().and_then(|_| self.content("", base)) {
                self.live_moved(None, m.sender, m.from_me, m.ts, &c);
            }
            return;
        }
        let (chat, group) = chat_shown(m.chat, m.sender, m.from_me, m.group);
        let m = Incoming { chat, group, ..m };
        // A DM is named after the person: the address book's name, else theirs.
        let name = if !m.group && !m.from_me { self.best_name(m.chat, m.push_name) } else { String::new() };
        let Some(room) = self.room(m.chat, m.group, &name) else { return };
        // A stand-in for this message when it couldn't be decrypted at first (notices.rs).
        self.drop_pending(&room, m.id);
        if m.live && !m.group {
            self.note_history_chat(&room, m.chat, false);
        }
        if !m.from_me {
            self.push_name(m.sender, m.push_name);
            self.sender_seen(&room, m.sender, m.group);
        }
        // Reactions, edits and deletions change an earlier message.
        if let Some(r) = base.reaction_message.as_option() {
            if let Some(k) = r.key.as_option() {
                let target = k.id.as_deref().unwrap_or_default();
                let emoji = r.text.as_deref().unwrap_or_default();
                // Its message not here yet: the reaction waits for it (early_events.rs).
                if !target.is_empty() && self.inbox.event_of(&room, target).is_none() {
                    let ts = r.sender_timestamp_ms.unwrap_or(m.ts);
                    let w = early_events::WaitingReaction { target: target.into(), sender: m.sender.into(), from_me: m.from_me, emoji: emoji.into(), ts };
                    self.lock().early.wait_reaction(w, std::time::Instant::now());
                } else {
                    self.inbox.react(NET, &room, target, m.sender, m.from_me, emoji, m.ts);
                }
            }
            return;
        }
        if let Some(p) = base.protocol_message.as_option() {
            let target = p.key.as_option().and_then(|k| k.id.clone()).unwrap_or_default();
            let delete = p.r#type == Some(wa::message::protocol_message::Type::Revoke);
            if (delete || p.edited_message.as_option().is_some()) && !self.may_change(&room, &target, m.sender, m.from_me, m.group, delete) {
                log::info!("whatsapp: a deletion or edit of someone else's message, ignored");
                return;
            }
            match p.r#type {
                Some(wa::message::protocol_message::Type::Revoke) => self.inbox.redact(&room, &target),
                // The chat's disappearing messages timer changed (on the phone or by the other person).
                Some(wa::message::protocol_message::Type::EphemeralSetting) => {
                    self.timer_changed(&room, &m, p.ephemeral_expiration.unwrap_or(0));
                }
                _ => {
                    if let Some(edited) = p.edited_message.as_option() {
                        // A caption edit: the same kind of message, holding only the new caption.
                        let b = edited.get_base_message();
                        let caption_only = [b.image_message.as_option().map(|i| (i.media_key.is_none(), i.caption.clone())),
                            b.video_message.as_option().map(|v| (v.media_key.is_none(), v.caption.clone())),
                            b.document_message.as_option().map(|d| (d.media_key.is_none(), d.caption.clone()))]
                        .into_iter()
                        .flatten()
                        .find(|(no_media, _)| *no_media);
                        if let Some((_, caption)) = caption_only {
                            self.inbox.edit_caption(&room, &target, caption.as_deref().unwrap_or_default(), m.ts);
                        } else if let Some(c) = self.content(&room, b) {
                            self.inbox.edit(&room, &target, c, m.ts);
                        }
                    }
                }
            }
            return;
        }
        // A message pinned or kept (in a disappearing chat): a line in the chat, linked to it.
        if let Some(p) = base.pin_in_chat_message.as_option() {
            let target = p.key.as_option().and_then(|k| k.id.clone()).unwrap_or_default();
            let unpin = p.r#type == Some(wa::message::pin_in_chat_message::Type::UNPIN_FOR_ALL);
            // Which messages are pinned, for how long (events.rs).
            let secs = events::pin_secs(m.message.message_context_info.as_option().and_then(|c| c.message_add_on_duration_in_secs));
            self.note_pin(&room, &target, !unpin, m.ts, secs);
            self.notice_about(&room, &m, if unpin { "Unpinned a message" } else { "Pinned a message" }, &target);
            return;
        }
        if let Some(k) = base.keep_in_chat_message.as_option() {
            let target = k.key.as_option().and_then(|k| k.id.clone()).unwrap_or_default();
            let undo = k.keep_type == Some(wa::KeepType::UNDO_KEEP_FOR_ALL);
            self.notice_about(&room, &m, if undo { "Unkept a message" } else { "Kept a message" }, &target);
            return;
        }
        // Polls and votes.
        let poll = [&base.poll_creation_message, &base.poll_creation_message_v2, &base.poll_creation_message_v3, &base.poll_creation_message_v5, &base.poll_creation_message_v6]
            .into_iter()
            .find_map(|p| p.as_option());
        // An answer to an event ("going", "not going", "maybe"): counted on its card.
        if let Some(r) = base.enc_event_response_message.as_option() {
            let (wa, room, responder, from_me, r, ts) = (self.clone(), room.clone(), if m.from_me { self.me().unwrap_or_default() } else { m.sender.to_string() }, m.from_me, r.clone(), m.ts);
            tokio::spawn(async move { wa.event_answer_in(&room, &responder, from_me, &r, ts).await });
            return;
        }
        if base.event_message.as_option().is_some() {
            self.event_in(&room, &m);
        }
        if let Some(u) = base.poll_update_message.as_option() {
            let (wa, room, voter, from_me, u, ts) = (self.clone(), room.clone(), if m.from_me { self.me().unwrap_or_default() } else { m.sender.to_string() }, m.from_me, u.clone(), m.ts);
            tokio::spawn(async move { wa.vote_in(&room, &voter, from_me, &u, ts).await });
            return;
        }
        let content = match poll {
            Some(p) => self.poll_in(&room, &m, p),
            None => self.content(&room, base),
        };
        let Some(mut content) = content else { return };
        // A live location moving: the position of the one shown, not a new message.
        if content.get("com.omnichat.live_location").is_some() && self.live_moved(Some(&room), m.sender, m.from_me, m.ts, &content) {
            return;
        }
        // Who invites to a group (joining names them).
        if content.get("com.omnichat.wa_invite").is_some() {
            content["com.omnichat.wa_invite"]["admin"] = json!(if m.from_me { self.me().unwrap_or_default() } else { m.sender.to_string() });
        }
        // View once: the app lets it be opened once, then deletes the file.
        let view_once = m.message.view_once_message.as_option().is_some()
            || m.message.view_once_message_v2.as_option().is_some()
            || base.image_message.as_option().and_then(|i| i.view_once).unwrap_or(false)
            || base.video_message.as_option().and_then(|v| v.view_once).unwrap_or(false);
        if view_once {
            content["com.omnichat.view_once"] = json!("viewed");
        }
        // Mentions: "@<number>" in the text; the people are kept so the app shows their names.
        if let Some(ids) = context_of(base).map(|c| &c.mentioned_jid).filter(|l| !l.is_empty())
            && content.get("body").is_some() {
                let mut map = serde_json::Map::new();
                for j in ids {
                    let bare = identity::bare_jid(j);
                    if let Some(user) = bare.split('@').next().filter(|u| !u.is_empty()) {
                        map.insert(user.to_string(), json!(Inbox::user_id(NET, &bare)));
                    }
                }
                if !map.is_empty() {
                    content["com.omnichat.mentions"] = Value::Object(map);
                }
            }
        if let Some(reply) = context_of(base).and_then(|c| c.stanza_id.clone())
            && let Some(ev) = self.inbox.event_of(&room, &reply) {
                content["m.relates_to"] = json!({ "m.in_reply_to": { "event_id": ev } });
            }
        // Read on the phone before it came here: filed as read (never counted, nor notified).
        let (read_before, reactions) = {
            let now = std::time::Instant::now();
            let mut i = self.lock();
            if i.early.is_empty() { (false, vec![]) } else { (i.early.take_read(m.id, now), i.early.take_reactions(m.id, now)) }
        };
        if read_before && !m.from_me {
            self.inbox.read_elsewhere(&room, m.ts, false);
        }
        self.inbox.add_message(NET, NewMessage {
            room: &room,
            remote_id: m.id,
            remote_sender: if m.from_me { "" } else { m.sender },
            mine: m.from_me,
            ts: m.ts,
            content,
            status: "sent",
            live: m.live,
        });
        self.star_filed(&room, m.id);
        // Reactions that came before it.
        for r in reactions {
            self.inbox.react(NET, &room, &r.target, &r.sender, r.from_me, &r.emoji, r.ts);
        }
    }

    /// A WhatsApp message in the app's format (None: nothing to show).
    fn content(&self, room: &str, base: &wa::Message) -> Option<Value> {
        if let Some(t) = base.text_content() {
            let mut c = json!({ "msgtype": "m.text", "body": t });
            format::apply(&mut c);
            if let Some(p) = cards::link_preview(base, &|b| self.thumb(b)) {
                c["com.beeper.linkpreviews"] = p;
            }
            return Some(c);
        }
        let caption = base.get_caption().unwrap_or("").to_string();
        let media = |msgtype: &str, kind: &str, mime: Option<&String>, dp: Option<&String>, mk: Option<&Vec<u8>>, sha: Option<&Vec<u8>>, esha: Option<&Vec<u8>>, len: Option<u64>, file: &str| {
            let mime = mime.cloned().unwrap_or_default();
            let source = json!({
                "dp": dp.cloned().unwrap_or_default(), "mk": B64.encode(mk.cloned().unwrap_or_default()),
                "sha": B64.encode(sha.cloned().unwrap_or_default()), "esha": B64.encode(esha.cloned().unwrap_or_default()),
                "len": len.unwrap_or(0), "type": kind, "mime": mime, "name": file,
            });
            let uri = self.inbox.media_later(room, &source);
            let body = if caption.is_empty() { if file.is_empty() { kind.to_string() } else { file.to_string() } } else { caption.clone() };
            json!({ "msgtype": msgtype, "body": body, "url": uri, "filename": if file.is_empty() { kind.to_string() } else { file.to_string() },
                    "info": { "mimetype": mime, "size": len.unwrap_or(0) } })
        };
        if let Some(i) = base.image_message.as_option() {
            let mut c = media("m.image", "image", i.mimetype.as_ref(), i.direct_path.as_ref(), i.media_key.as_ref(), i.file_sha256.as_ref(), i.file_enc_sha256.as_ref(), i.file_length, "");
            c["info"]["w"] = json!(i.width.unwrap_or(0));
            c["info"]["h"] = json!(i.height.unwrap_or(0));
            return Some(c);
        }
        // A round video note ("PTV") is a video message in its own field.
        if let Some(v) = base.video_message.as_option().or(base.ptv_message.as_option()) {
            let mut c = media("m.video", "video", v.mimetype.as_ref(), v.direct_path.as_ref(), v.media_key.as_ref(), v.file_sha256.as_ref(), v.file_enc_sha256.as_ref(), v.file_length, "");
            c["info"]["duration"] = json!(v.seconds.unwrap_or(0) as i64 * 1000);
            if base.ptv_message.is_set() {
                c["com.omnichat.video_note"] = json!(true);
            }
            return Some(c);
        }
        if let Some(a) = base.audio_message.as_option() {
            let mut c = media("m.audio", "audio", a.mimetype.as_ref(), a.direct_path.as_ref(), a.media_key.as_ref(), a.file_sha256.as_ref(), a.file_enc_sha256.as_ref(), a.file_length, "");
            let ms = a.seconds.unwrap_or(0) as i64 * 1000;
            c["info"]["duration"] = json!(ms);
            if a.ptt == Some(true) {
                c["body"] = json!("Voice message");
                c["org.matrix.msc3245.voice"] = json!({});
                let wave: Vec<i64> = a.waveform.as_ref().map(|w| w.iter().map(|b| *b as i64 * 1024 / 100).collect()).unwrap_or_default();
                c["org.matrix.msc1767.audio"] = json!({ "duration": ms, "waveform": wave });
            }
            return Some(c);
        }
        if let Some(d) = base.document_message.as_option() {
            let file = d.file_name.clone().or_else(|| d.title.clone()).unwrap_or_else(|| "document".into());
            return Some(media("m.file", "document", d.mimetype.as_ref(), d.direct_path.as_ref(), d.media_key.as_ref(), d.file_sha256.as_ref(), d.file_enc_sha256.as_ref(), d.file_length, &file));
        }
        // A Lottie sticker comes wrapped in its own message.
        let lottie = base.lottie_sticker_message.as_option().and_then(|w| w.message.as_option()).and_then(|m| m.sticker_message.as_option());
        if let Some(s) = base.sticker_message.as_option().or(lottie) {
            let mut c = media("m.image", "sticker", s.mimetype.as_ref(), s.direct_path.as_ref(), s.media_key.as_ref(), s.file_sha256.as_ref(), s.file_enc_sha256.as_ref(), s.file_length, "");
            c["type"] = json!("m.sticker");
            c["body"] = json!("Sticker");
            if s.width.unwrap_or(0) > 0 {
                c["info"]["w"] = json!(s.width);
                c["info"]["h"] = json!(s.height);
            }
            return Some(c);
        }
        if let Some(p) = base.sticker_pack_message.as_option() {
            return Some(crate::engine_stickers::wa_pack_content(p));
        }
        if let Some(l) = base.location_message.as_option() {
            let (lat, lon) = (l.degrees_latitude.unwrap_or(0.0), l.degrees_longitude.unwrap_or(0.0));
            return Some(json!({ "msgtype": "m.location", "body": l.name.clone().unwrap_or_else(|| "Location".into()), "geo_uri": format!("geo:{lat},{lon}") }));
        }
        // An admin shared the group's recent messages with people who joined: with whom.
        if let Some(n) = base.message_history_notice.as_option() {
            return Some(self.history_notice(n));
        }
        // Contacts, live locations, events, group invites, business messages.
        if let Some(c) = cards::content(base, &|b| self.thumb(b)) {
            return Some(c);
        }
        if base.sender_key_distribution_message.as_option().is_some() || base.message_context_info.as_option().is_some() && base.conversation.is_none() {
            return None;
        }
        None
    }

    /// A small picture sent inside a message, kept as media: its URI.
    fn thumb(&self, data: &[u8]) -> Option<String> {
        self.inbox.save_media("", data, "image/jpeg", "thumb.jpg").ok().map(|(uri, _)| uri)
    }

    // ---- Presence ----

    /// The person of a chat on screen: their online status is asked for (WhatsApp sends it
    /// only to those who are online themselves, so the user shows online meanwhile, unless
    /// `hidden`). Called every few seconds while the chat shows; `None` when it closes.
    pub async fn view(&self, portal: Option<&str>, hidden: bool) {
        let Ok(client) = self.client() else { return };
        let now = crate::inbox::now_ms();
        let Some(portal) = portal else {
            // Left the chat: offline again, as WhatsApp's app when it goes to the background.
            if std::mem::take(&mut self.lock().available_at) > 0 {
                let _ = client.presence().set_unavailable().await;
            }
            return;
        };
        if !portal.ends_with("@s.whatsapp.net") && !portal.ends_with("@lid") {
            return; // groups: no presence
        }
        let say = !hidden && {
            let mut i = self.lock();
            let due = now - i.available_at > 60_000;
            if due {
                i.available_at = now;
            }
            due
        };
        if say {
            let _ = client.presence().set_available().await;
        }
        let again = {
            let mut i = self.lock();
            let due = i.subscribed.get(portal).is_none_or(|t| now - t > 120_000);
            if due {
                i.subscribed.insert(portal.to_string(), now);
            }
            due
        };
        if again
            && let Ok(jid) = Self::jid(portal) {
                let _ = client.presence().subscribe(jid).await;
            }
    }

    // ---- Sending ----

    fn jid(portal: &str) -> Result<Jid, EngineError> {
        // whatsapp-rust has no send to a list's people: refused before anything leaves.
        if is_list(portal) {
            return Err(err("Broadcast lists can only be read here: send from WhatsApp on your phone."));
        }
        portal.parse::<Jid>().map_err(|e| err(format!("{e:?}")))
    }

    pub async fn send_text(&self, portal: &str, text: &str, reply: Option<(String, String, String)>, mentions: Vec<String>) -> Result<String, EngineError> {
        let client = self.client()?;
        let jid = Self::jid(portal)?;
        // "@all": WhatsApp's mention of everyone in the group (each member is in the list too).
        let everyone = mentions.iter().any(|m| m == "@all");
        let mentions: Vec<String> = mentions.into_iter().filter(|m| m != "@all").collect();
        let mut proto = wa::Message::default();
        match reply {
            Some((room, remote_id, remote_sender)) => {
                let mut ext = wa::message::ExtendedTextMessage::default();
                ext.text = Some(text.to_string());
                let mut ctx = wa::ContextInfo::default();
                ctx.stanza_id = Some(remote_id.clone());
                ctx.participant = Some(if remote_sender.is_empty() { self.me().unwrap_or_default() } else { remote_sender });
                let quoted_body: String = self
                    .inbox
                    .db()
                    .query_row(
                        "SELECT COALESCE(json_extract(e.content, '$.body'), '') FROM rs_message m JOIN event e ON e.event_id=m.event_id WHERE m.room_id=? AND m.remote_id=?",
                        rusqlite::params![room, remote_id],
                        |r| r.get(0),
                    )
                    .unwrap_or_default();
                let mut q = wa::Message::default();
                q.conversation = Some(quoted_body);
                ctx.quoted_message = q.into();
                ctx.mentioned_jid = mentions.clone();
                if everyone {
                    ctx.non_jid_mentions = Some(1);
                }
                ext.context_info = ctx.into();
                proto.extended_text_message = ext.into();
            }
            None if !mentions.is_empty() || everyone => {
                // Mentions travel in the text's context.
                let mut ext = wa::message::ExtendedTextMessage::default();
                ext.text = Some(text.to_string());
                let mut ctx = wa::ContextInfo::default();
                ctx.mentioned_jid = mentions.clone();
                if everyone {
                    ctx.non_jid_mentions = Some(1);
                }
                ext.context_info = ctx.into();
                proto.extended_text_message = ext.into();
            }
            None => proto.conversation = Some(text.to_string()),
        }
        // A link: its preview goes with the text, made here as WhatsApp's app makes it.
        if let Some(url) = cards::first_url(text).filter(|_| self.previews_on())
            && let Some((title, description, thumb)) = extras::fetch_preview(&url).await
        {
            let mut ext = proto.extended_text_message.as_option().cloned().unwrap_or_default();
            ext.text = Some(text.to_string());
            ext.matched_text = Some(url);
            ext.title = Some(title);
            if !description.is_empty() {
                ext.description = Some(description);
            }
            ext.jpeg_thumbnail = thumb;
            proto.conversation = None;
            proto.extended_text_message = ext.into();
        }
        let sent = client.send(SendRequest::new(&jid, proto)).await.map_err(err)?;
        Ok(sent.message_id.to_string())
    }

    /// Uploads a file and sends it as the given kind of message; view_once makes a photo or
    /// video openable once.
    pub async fn send_media_once(&self, portal: &str, data: Vec<u8>, mime: &str, out: Outgoing, caption: &str, view_once: bool) -> Result<String, EngineError> {
        use whatsapp_rust::download::MediaType;
        let client = self.client()?;
        let jid = Self::jid(portal)?;
        let kind = match &out {
            Outgoing::Image { .. } => MediaType::Image,
            Outgoing::Video { .. } => MediaType::Video,
            Outgoing::Audio { .. } => MediaType::Audio,
            Outgoing::Document { .. } => MediaType::Document,
            Outgoing::Sticker => MediaType::Sticker,
        };
        // A video whose index is at the end plays only once fully downloaded: index first.
        let data = match &out {
            Outgoing::Video { .. } if mime.contains("mp4") || mime.contains("quicktime") => mp4::faststart(&data).unwrap_or(data),
            _ => data,
        };
        let animated_sticker = data.len() > 21 && &data[..4] == b"RIFF" && &data[12..16] == b"VP8X" && data[20] & 2 != 0;
        let up = client.upload(data, kind, whatsapp_rust::UploadOptions::default()).await.map_err(err)?;
        let cap = (!caption.is_empty()).then(|| caption.to_string());
        let mut proto = wa::Message::default();
        macro_rules! fill {
            ($m:expr) => {{
                $m.url = Some(up.url.clone());
                $m.direct_path = Some(up.direct_path.clone());
                $m.media_key = Some(up.media_key.to_vec());
                $m.file_sha256 = Some(up.file_sha256.to_vec());
                $m.file_enc_sha256 = Some(up.file_enc_sha256.to_vec());
                $m.file_length = Some(up.file_length);
                $m.media_key_timestamp = Some(up.media_key_timestamp);
                $m.mimetype = Some(mime.to_string());
            }};
        }
        match out {
            Outgoing::Image { w, h } => {
                let mut m = wa::message::ImageMessage::default();
                fill!(m);
                m.caption = cap;
                if w > 0 { m.width = Some(w); m.height = Some(h); }
                if view_once { m.view_once = Some(true); }
                proto.image_message = m.into();
            }
            Outgoing::Video { secs, gif } => {
                let mut m = wa::message::VideoMessage::default();
                fill!(m);
                m.caption = cap;
                m.seconds = Some(secs);
                if gif { m.gif_playback = Some(true); }
                if view_once { m.view_once = Some(true); }
                m.streaming_sidecar = up.streaming_sidecar.clone();
                proto.video_message = m.into();
            }
            Outgoing::Audio { secs, voice, waveform } => {
                let mut m = wa::message::AudioMessage::default();
                fill!(m);
                m.seconds = Some(secs);
                if voice {
                    m.ptt = Some(true);
                    if !waveform.is_empty() { m.waveform = Some(waveform); }
                }
                m.streaming_sidecar = up.streaming_sidecar.clone();
                proto.audio_message = m.into();
            }
            Outgoing::Document { name } => {
                let mut m = wa::message::DocumentMessage::default();
                fill!(m);
                m.caption = cap;
                m.title = Some(name.clone());
                m.file_name = Some(name);
                proto.document_message = m.into();
            }
            Outgoing::Sticker => {
                let mut m = wa::message::StickerMessage::default();
                fill!(m);
                m.width = Some(512);
                m.height = Some(512);
                m.is_animated = Some(animated_sticker);
                proto.sticker_message = m.into();
            }
        }
        let sent = client.send(SendRequest::new(&jid, proto)).await.map_err(err)?;
        Ok(sent.message_id.to_string())
    }

    pub async fn send_location(&self, portal: &str, lat: f64, lon: f64, name: &str) -> Result<String, EngineError> {
        let client = self.client()?;
        let jid = Self::jid(portal)?;
        let mut m = wa::message::LocationMessage::default();
        m.degrees_latitude = Some(lat);
        m.degrees_longitude = Some(lon);
        if !name.is_empty() { m.name = Some(name.to_string()); }
        let mut proto = wa::Message::default();
        proto.location_message = m.into();
        let sent = client.send(SendRequest::new(&jid, proto)).await.map_err(err)?;
        Ok(sent.message_id.to_string())
    }

    pub(super) fn key(&self, portal: &str, id: &str, sender: &str, mine: bool) -> wa::MessageKey {
        let mut k = wa::MessageKey::default();
        k.remote_jid = Some(portal.to_string());
        k.from_me = Some(mine);
        k.id = Some(id.to_string());
        if portal.ends_with("@g.us") && !mine {
            k.participant = Some(sender.to_string());
        }
        k
    }

    pub async fn react(&self, portal: &str, id: &str, sender: &str, mine: bool, emoji: &str) {
        let (Ok(client), Ok(jid)) = (self.client(), Self::jid(portal)) else { return };
        let _ = client.send_reaction_raw(jid, self.key(portal, id, sender, mine), emoji).await;
    }

    pub async fn revoke(&self, portal: &str, id: &str, sender: &str, mine: bool) -> Result<(), EngineError> {
        let client = self.client()?;
        let jid = Self::jid(portal)?;
        let mut p = wa::message::ProtocolMessage::default();
        p.r#type = Some(wa::message::protocol_message::Type::Revoke);
        p.key = self.key(portal, id, sender, mine).into();
        let mut m = wa::Message::default();
        m.protocol_message = p.into();
        client.send(SendRequest::new(&jid, m)).await.map_err(err)?;
        Ok(())
    }

    pub async fn edit(&self, portal: &str, id: &str, text: &str) -> Result<(), EngineError> {
        let client = self.client()?;
        let jid = Self::jid(portal)?;
        let mut inner = wa::Message::default();
        inner.conversation = Some(text.to_string());
        let mut p = wa::message::ProtocolMessage::default();
        p.r#type = Some(wa::message::protocol_message::Type::MessageEdit);
        p.key = self.key(portal, id, "", true).into();
        p.edited_message = inner.into();
        p.timestamp_ms = Some(now_ms());
        let mut m = wa::Message::default();
        m.protocol_message = p.into();
        client.send(SendRequest::new(&jid, m)).await.map_err(err)?;
        Ok(())
    }

    /// A new caption for one of the user's photos, videos or documents: the edit carries a
    /// message of the same kind holding only the caption (`kind`: image, video or document).
    pub async fn edit_caption(&self, portal: &str, id: &str, kind: &str, caption: &str) -> Result<(), EngineError> {
        let client = self.client()?;
        let jid = Self::jid(portal)?;
        let mut inner = wa::Message::default();
        let caption = Some(caption.to_string());
        match kind {
            "image" => {
                let mut i = wa::message::ImageMessage::default();
                i.caption = caption;
                inner.image_message = i.into();
            }
            "video" => {
                let mut v = wa::message::VideoMessage::default();
                v.caption = caption;
                inner.video_message = v.into();
            }
            "document" => {
                let mut d = wa::message::DocumentMessage::default();
                d.caption = caption;
                inner.document_message = d.into();
            }
            _ => return Err(EngineError::msg("this message has no caption")),
        }
        let mut p = wa::message::ProtocolMessage::default();
        p.r#type = Some(wa::message::protocol_message::Type::MessageEdit);
        p.key = self.key(portal, id, "", true).into();
        p.edited_message = inner.into();
        p.timestamp_ms = Some(now_ms());
        let mut m = wa::Message::default();
        m.protocol_message = p.into();
        client.send(SendRequest::new(&jid, m)).await.map_err(err)?;
        Ok(())
    }

    pub async fn mark_read(&self, portal: &str, ids: Vec<(String, String)>) {
        let (Ok(client), Ok(jid)) = (self.client(), Self::jid(portal)) else { return };
        if ids.is_empty() {
            return;
        }
        if portal.ends_with("@g.us") || portal == "status@broadcast" {
            for (id, sender) in ids {
                if let Ok(s) = sender.parse::<Jid>() {
                    let _ = client.mark_as_read(&jid, Some(&s), &[id.as_str()]).await;
                }
            }
        } else {
            let refs: Vec<&str> = ids.iter().map(|(id, _)| id.as_str()).collect();
            let _ = client.mark_as_read(&jid, None, &refs).await;
        }
    }

    /// "Opened" for view once media (and "played" for a voice note), as WhatsApp sends it.
    pub async fn mark_played(&self, portal: &str, id: &str, sender: &str) {
        let (Ok(client), Ok(jid)) = (self.client(), Self::jid(portal)) else { return };
        let who = if portal.ends_with("@g.us") { sender.parse::<Jid>().ok() } else { None };
        if let Err(e) = client.mark_as_played(&jid, who.as_ref(), &[id]).await {
            log::warn!("whatsapp: played receipt: {e}");
        }
    }

    pub async fn typing(&self, portal: &str, on: bool) {
        let (Ok(client), Ok(jid)) = (self.client(), Self::jid(portal)) else { return };
        let cs = client.chatstate();
        let _ = if on { cs.send_composing(&jid).await } else { cs.send_paused(&jid).await };
    }

    pub async fn download(&self, source: &Value) -> Result<Vec<u8>, EngineError> {
        self.fetch(source).await.map_err(|(_, e)| e)
    }

    /// One download of media; a failure comes with the HTTP status the server answered.
    pub(crate) async fn fetch(&self, source: &Value) -> Result<Vec<u8>, (Option<u16>, EngineError)> {
        use whatsapp_rust::ErrorChainExt;
        use whatsapp_rust::download::{DownloadLimits, DownloadParams, MediaType};
        let client = self.client().map_err(|e| (None, e))?;
        // The whole file is held in memory: a sender's huge file (WhatsApp takes 2 GB) would
        // take the app down, again at each try.
        if source["len"].as_u64().is_some_and(|n| n > crate::chrome_net::MAX_MEDIA as u64) {
            return Err((None, err("this file is too large to download here")));
        }
        let b = |k: &str| B64.decode(source[k].as_str().unwrap_or_default()).unwrap_or_default();
        let kind = match source["type"].as_str().unwrap_or_default() {
            "image" => MediaType::Image,
            "video" => MediaType::Video,
            "audio" => MediaType::Audio,
            "sticker" => MediaType::Sticker,
            "sticker-pack" => MediaType::StickerPack,
            _ => MediaType::Document,
        };
        let params = DownloadParams::encrypted(source["dp"].as_str().unwrap_or_default(), &b("mk"), &b("sha"), &b("esha"), source["len"].as_u64().unwrap_or(0), kind).map_err(|e| (None, err(format!("{e:?}"))))?;
        // Stickers come in bursts (a pack, a chat full of them): paced (sticker_pace.rs).
        if !matches!(kind, MediaType::Sticker | MediaType::StickerPack) {
            return client.download(&params, DownloadLimits::default()).await.map_err(|e| (e.http_status(), err(e)));
        }
        let slowed = |left: std::time::Duration| (Some(429), err(format!("WhatsApp asked to slow down: try again in {} seconds", left.as_secs().max(1))));
        if let Some(left) = sticker_pace::wait(self.slot) {
            return Err(slowed(left));
        }
        let slots = sticker_pace::slots(self.slot);
        let _turn = slots.acquire().await.map_err(|e| (None, err(e)))?;
        // A 429 may have come while this one waited for its turn.
        if let Some(left) = sticker_pace::wait(self.slot) {
            return Err(slowed(left));
        }
        match client.download(&params, DownloadLimits::default()).await {
            Ok(data) => Ok(data),
            Err(e) => {
                let (status, text) = (e.http_status(), format!("{e:?} {e}"));
                if sticker_pace::rate_limited(status, &text) {
                    log::warn!("whatsapp: sticker downloads rate limited, pausing them");
                    sticker_pace::limited(self.slot);
                    return Err(slowed(sticker_pace::wait(self.slot).unwrap_or_default()));
                }
                Err((status, err(e)))
            }
        }
    }
}

struct Incoming<'a> {
    chat: &'a str,
    id: &'a str,
    sender: &'a str,
    from_me: bool,
    group: bool,
    push_name: &'a str,
    ts: i64,
    message: &'a wa::Message,
    live: bool,
}

/// Whether a chat is a broadcast list (not the statuses, nor the live locations' updates).
fn is_list(chat: &str) -> bool {
    chat.ends_with("@broadcast") && !matches!(chat, "status@broadcast" | "location@broadcast")
}

/// Where a message shows, and whether that is a group: one sent to a broadcast list by someone
/// else shows in the chat with them, as in WhatsApp; the user's own, in the list's chat.
fn chat_shown<'a>(chat: &'a str, sender: &'a str, from_me: bool, group: bool) -> (&'a str, bool) {
    if !is_list(chat) {
        (chat, group)
    } else if from_me {
        (chat, false)
    } else {
        (sender, false)
    }
}

fn context_of(m: &wa::Message) -> Option<&wa::ContextInfo> {
    if let Some(e) = m.extended_text_message.as_option() {
        return e.context_info.as_option();
    }
    if let Some(i) = m.image_message.as_option() {
        return i.context_info.as_option();
    }
    if let Some(v) = m.video_message.as_option() {
        return v.context_info.as_option();
    }
    if let Some(a) = m.audio_message.as_option() {
        return a.context_info.as_option();
    }
    if let Some(d) = m.document_message.as_option() {
        return d.context_info.as_option();
    }
    if let Some(s) = m.sticker_message.as_option() {
        return s.context_info.as_option();
    }
    let others = [
        m.contact_message.as_option().and_then(|c| c.context_info.as_option()),
        m.contacts_array_message.as_option().and_then(|c| c.context_info.as_option()),
        m.location_message.as_option().and_then(|c| c.context_info.as_option()),
        m.live_location_message.as_option().and_then(|c| c.context_info.as_option()),
        m.group_invite_message.as_option().and_then(|c| c.context_info.as_option()),
        m.event_message.as_option().and_then(|c| c.context_info.as_option()),
        m.buttons_response_message.as_option().and_then(|c| c.context_info.as_option()),
        m.list_response_message.as_option().and_then(|c| c.context_info.as_option()),
        m.template_button_reply_message.as_option().and_then(|c| c.context_info.as_option()),
        m.interactive_response_message.as_option().and_then(|c| c.context_info.as_option()),
    ];
    others.into_iter().flatten().next()
}

impl crate::accounts::Account for Wa {
    fn slot(&self) -> u32 {
        self.slot
    }
    fn login_id(&self) -> Option<String> {
        self.me()
    }
    fn is_paired(&self) -> bool {
        self.paired()
    }
}

/// How long a login by phone number waits for WhatsApp to offer the connection for linking
/// (mautrix-whatsapp gives its connection 30 s; a slow mobile network gets twice that).
const PAIR_OFFER_WAIT: Duration = Duration::from_secs(60);

/// What the person reads when WhatsApp gives no pairing code (the library's names meant nothing to them).
fn pair_code_failure(error: &str, refusal: Option<whatsapp_rust::pair_code::PairCodeRejection>) -> &'static str {
    use whatsapp_rust::pair_code::PairCodeRejection as R;
    match refusal {
        Some(R::FeatureNotAvailable) => return "Linking with a phone number isn't available for this account: link with the QR code instead.",
        Some(R::RateOverlimit) | Some(R::BadRequest) => return "WhatsApp asks to wait before a new code: try again in a few minutes, or link with the QR code.",
        Some(R::InternalServerError) => return "WhatsApp had a problem on its side: try again in a few minutes, or link with the QR code.",
        _ => {}
    }
    if refusal.is_none() && pair_code_unreachable(error) {
        "Mosaik couldn't reach WhatsApp to ask for a code. Check the internet connection, then try again, or link with the QR code."
    } else if error.contains("international") {
        "Type the number with its country code (for example +33 6 12 34 56 78)."
    } else if error.contains("too short") || error.contains("required") {
        "This phone number is too short: type it in full, with its country code."
    } else if error.contains("outstanding") {
        "A code was asked for a moment ago: wait a minute, then ask again."
    } else {
        "WhatsApp didn't give a code for this number. Check that it is the number of your WhatsApp account, with its country code, or link with the QR code instead."
    }
}

/// Whether no code came because WhatsApp couldn't be reached in time (a slow or lost
/// connection), not because it refused: asking again may work.
fn pair_code_unreachable(error: &str) -> bool {
    ["socket wait", "timed out", "not connected", "socket error", "disconnect node", "channel closed"].iter().any(|k| error.contains(k))
}

/// Whether a message is a poll (any of its versions).
fn is_poll(m: &wa::Message) -> bool {
    [&m.poll_creation_message, &m.poll_creation_message_v2, &m.poll_creation_message_v3, &m.poll_creation_message_v5, &m.poll_creation_message_v6]
        .into_iter()
        .any(|p| p.is_set())
}

/// Removes a WhatsApp store (its keys and sessions) with SQLite's side files and the copies kept aside.
fn forget_store(path: &std::path::Path) {
    for side in ["-wal", "-shm", "-journal"] {
        let mut p = path.as_os_str().to_owned();
        p.push(side);
        let _ = std::fs::remove_file(std::path::PathBuf::from(p));
    }
    crate::accounts::remove_file_and_kept(path);
}

#[cfg(test)]
mod pairing_tests {
    use super::*;

    /// WhatsApp's client finds a TLS provider: the engine's own for the process, and the
    /// library's own feature (without either, its first request panicked on the phone).
    #[test]
    fn whatsapps_client_has_a_tls_provider() {
        crate::init_tls();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
        let cargo = include_str!("../Cargo.toml");
        let wa = &cargo[cargo.find("whatsapp-rust = {").unwrap()..];
        assert!(wa[..wa.find("] }").unwrap()].contains("\"ring\""), "whatsapp-rust's \"ring\" feature");
    }

    /// A login given up (Ctrl+C) leaves the code that comes to the login started after it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_login_given_up_takes_no_code() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("omni-wa-given-up-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wa = Wa::new(Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap()), dir.clone(), 0);
        let on = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (w, o) = (wa.clone(), on.clone());
        let old = tokio::spawn(async move { w.next_login_event(|| o.load(std::sync::atomic::Ordering::SeqCst)).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        on.store(false, std::sync::atomic::Ordering::SeqCst);
        wa.login_tx.send(LoginEvent::Code("ABCD-EFGH".into())).ok().unwrap();
        let got = tokio::time::timeout(Duration::from_secs(5), wa.next_login_event(|| true)).await.unwrap();
        assert!(matches!(got, LoginEvent::Code(c) if c == "ABCD-EFGH"));
        assert!(matches!(old.await.unwrap(), LoginEvent::Failed(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Live check of a login's first step by phone number (`WA_LIVE_PHONE`: digits with the
    /// country code): connects in a throwaway folder, waits for WhatsApp's pairing code and
    /// says it came (its shape only, never the code), then stops; nothing is linked unless the
    /// code is typed on the phone, and it isn't shown here. Run with:
    ///   WA_LIVE_PHONE=41… cargo test --lib wa::pairing_tests::live_phone_code -- --ignored --nocapture
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "hits the live WhatsApp servers"]
    async fn live_phone_code() {
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let Ok(phone) = std::env::var("WA_LIVE_PHONE") else { return println!("(set WA_LIVE_PHONE)") };
        let dir = std::env::temp_dir().join(format!("omni-wa-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let wa = Wa::new(inbox, dir.clone(), 0);
        wa.drain_login();
        let w = wa.clone();
        tokio::spawn(async move { w.connect(Some(phone)).await });
        let t = std::time::Instant::now();
        loop {
            match wa.next_login_event(|| true).await {
                LoginEvent::Code(c) => {
                    let shape: String = c.chars().map(|ch| if ch.is_ascii_alphanumeric() { 'X' } else { ch }).collect();
                    println!("CODE: received after {:.1}s, shaped {shape}", t.elapsed().as_secs_f32());
                    break;
                }
                LoginEvent::Qr(_) => println!("(a QR came: the connection is offered for linking)"),
                LoginEvent::Done => {
                    println!("DONE?");
                    break;
                }
                LoginEvent::Failed(e) => {
                    println!("FAILED: {e}");
                    break;
                }
            }
        }
        wa.disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The reported case: a login by phone number asked for its code as soon as the socket
    /// was up, before WhatsApp offered the connection for linking, and every retry did the
    /// same. Nothing is asked until the first QR, and the QRs stay off the login screen.
    #[test]
    fn a_phone_login_asks_for_its_code_at_the_first_qr_only() {
        let mut p = PhonePairing::start(Some("33612345678".into()));
        assert!(!p.shows_qr());
        assert!(p.wanted && !p.offered, "nothing asked before WhatsApp offers to link");
        assert_eq!(p.on_qr().as_deref(), Some("33612345678"));
        // The QRs that rotate in afterwards don't ask again.
        assert_eq!(p.on_qr(), None);
        assert_eq!(p.on_qr(), None);
    }

    #[test]
    fn an_unanswered_request_is_asked_again_on_an_offered_connection() {
        let mut p = PhonePairing::start(Some("33612345678".into()));
        p.on_qr();
        // Still offered: asked again at once.
        assert_eq!(p.on_unanswered(), PairRetry::Now("33612345678".into()));
        // The connection dropped: asked again only once the next one is offered.
        p.on_disconnected();
        assert_eq!(p.on_unanswered(), PairRetry::AtNextQr);
        assert_eq!(p.on_qr().as_deref(), Some("33612345678"));
        // Twice at most, then the person is told.
        assert_eq!(p.on_unanswered(), PairRetry::GiveUp);
    }

    #[test]
    fn a_qr_login_shows_its_qrs_and_asks_no_code() {
        let mut p = PhonePairing::start(None);
        assert!(p.shows_qr());
        assert_eq!(p.on_qr(), None);
        assert_eq!(p.on_unanswered(), PairRetry::GiveUp);
    }

    /// A timeout is "unreachable" (asked again), a refusal names its reason.
    #[test]
    fn pair_code_failures_read_as_before() {
        assert!(pair_code_unreachable("IQ request timed out"));
        assert!(pair_code_failure("socket wait timed out", None).starts_with("Mosaik couldn't reach WhatsApp"));
        assert!(pair_code_failure("bad", Some(whatsapp_rust::pair_code::PairCodeRejection::RateOverlimit)).starts_with("WhatsApp asks to wait"));
    }
}
