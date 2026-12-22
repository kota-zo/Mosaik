//! WhatsApp, as a linked device, on whatsapp-rust (MIT).

use std::sync::{Arc, Mutex};

use wacore::proto_helpers::MessageExt;
use wacore::types::presence::ReceiptType;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::{Bot, BotHandle, Client, Event as WaEvent, InboundMessage, Jid, SendRequest, wa};

use crate::{AccountState, ChatKind, Content, CoreError, Event, Message, Network, Shared, Status};

/// The account key in chat IDs. One WhatsApp account per phone for now.
const ACCOUNT: &str = "main";

#[derive(Clone)]
pub struct WhatsApp {
    shared: Arc<Shared>,
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    state: AccountState,
    client: Option<Arc<Client>>,
    handle: Option<BotHandle>,
}

impl WhatsApp {
    pub fn new(shared: Arc<Shared>) -> Self {
        let state = if shared.store.setting("whatsapp.paired").is_some_and(|v| !v.is_empty()) { AccountState::Disconnected { reason: String::new() } } else { AccountState::LoggedOut };
        Self { shared, inner: Arc::new(Mutex::new(Inner { state, client: None, handle: None })) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn state(&self) -> AccountState {
        self.lock().state.clone()
    }

    fn set_state(&self, state: AccountState) {
        {
            let mut i = self.lock();
            if i.state == state {
                return;
            }
            i.state = state.clone();
        }
        self.shared.emit(Event::AccountChanged { network: Network::Whatsapp, state });
    }

    fn client(&self) -> Result<Arc<Client>, CoreError> {
        self.lock().client.clone().ok_or(CoreError::NotConnected)
    }

    pub async fn connect(&self, pair_phone: Option<String>) {
        if self.lock().handle.is_some() {
            return; // already running
        }
        self.set_state(AccountState::Connecting);
        let path = self.shared.dir.join("whatsapp.db");
        let backend = match crate::at_rest::whatsapp_store(&path).await {
            Ok(b) => b,
            Err(e) => {
                self.set_state(AccountState::Disconnected { reason: e.to_string() });
                return;
            }
        };
        let (qr, code) = (self.clone(), self.clone());
        let events = self.clone();
        let mut builder = Bot::builder()
            .with_backend(backend)
            // "Mosaik" in WhatsApp's Linked devices list.
            .with_device_props(crate::client_id::whatsapp_device_props())
            .on_qr_code(move |c, _timeout| {
                let w = qr.clone();
                async move {
                    w.set_state(AccountState::Pairing);
                    w.shared.emit(Event::PairQr { network: Network::Whatsapp, code: c });
                }
            })
            .on_pair_code(move |c, _timeout| {
                let w = code.clone();
                async move {
                    w.set_state(AccountState::Pairing);
                    w.shared.emit(Event::PairCode { network: Network::Whatsapp, code: c });
                }
            })
            .on_event(move |e, _client| {
                let w = events.clone();
                async move { w.on_event(&e) }
            });
        if let Some(phone) = pair_phone.filter(|p| !p.is_empty()) {
            let digits: String = phone.chars().filter(|c| c.is_ascii_digit()).collect();
            builder = builder.with_pair_code(PairCodeOptions { phone_number: digits, ..Default::default() });
        }
        let bot = match builder.build().await {
            Ok(b) => b,
            Err(e) => {
                self.set_state(AccountState::Disconnected { reason: e.to_string() });
                return;
            }
        };
        let client = bot.client();
        // The phone's language and region, as WhatsApp Web sends its browser's.
        client.set_client_profile(crate::client_id::whatsapp_profile()).await;
        let handle = bot.spawn();
        let mut i = self.lock();
        i.client = Some(client);
        i.handle = Some(handle);
    }

    pub async fn logout(&self) -> Result<(), CoreError> {
        let client = self.client()?;
        let _ = client.logout().await;
        {
            let mut i = self.lock();
            i.client = None;
            if let Some(h) = i.handle.take() {
                h.abort();
            }
        }
        self.shared.store.set_setting("whatsapp.paired", "");
        self.set_state(AccountState::LoggedOut);
        Ok(())
    }

    fn on_event(&self, e: &WaEvent) {
        match e {
            WaEvent::Connected(_) => {
                self.shared.store.set_setting("whatsapp.paired", "1");
                self.set_state(AccountState::Connected);
            }
            WaEvent::PairSuccess(_) => {
                self.shared.store.set_setting("whatsapp.paired", "1");
                self.set_state(AccountState::Connecting);
            }
            WaEvent::Disconnected(_) => self.set_state(AccountState::Disconnected { reason: String::new() }),
            WaEvent::LoggedOut(_) => {
                self.shared.store.set_setting("whatsapp.paired", "");
                self.set_state(AccountState::LoggedOut);
            }
            WaEvent::Messages(batch) => {
                for m in batch.messages.iter() {
                    self.on_message(m);
                }
            }
            WaEvent::Receipt(r) => {
                let status = match r.r#type {
                    ReceiptType::Delivered => Status::Delivered,
                    ReceiptType::Read => Status::Read,
                    ReceiptType::Played => Status::Played,
                    _ => return,
                };
                let chat = crate::store::chat_id(Network::Whatsapp, ACCOUNT, &r.source.chat.to_string());
                for id in &r.message_ids {
                    let id = id.to_string();
                    if self.shared.store.set_status(&chat, &id, status) {
                        self.shared.emit(Event::MessageStatus { chat: chat.clone(), id, status });
                    }
                }
            }
            _ => {}
        }
    }

    fn on_message(&self, m: &InboundMessage) {
        let src = &m.info.source;
        let chat_jid = src.chat.to_string();
        let kind = if src.is_group {
            ChatKind::Group
        } else if chat_jid.ends_with("@newsletter") {
            ChatKind::Channel
        } else {
            ChatKind::Direct
        };
        // A 1:1 chat is named after the other person (their profile name, until contacts sync).
        let name = if kind == ChatKind::Direct && !src.is_from_me { m.info.push_name.to_string() } else { String::new() };
        let chat = self.shared.store.upsert_chat(Network::Whatsapp, ACCOUNT, &chat_jid, kind, &name);
        let Some(content) = content_of(&m.message) else { return };
        let msg = Message {
            chat: chat.clone(),
            id: m.info.id.to_string(),
            sender: src.sender.to_string(),
            sender_name: if src.is_from_me { String::new() } else { m.info.push_name.to_string() },
            mine: src.is_from_me,
            ts: m.info.timestamp.as_millis(),
            content,
            reply_to: None,
            status: if src.is_from_me { Status::Sent } else { Status::Read },
            edited: false,
            deleted: false,
        };
        if self.shared.store.add_message(&msg) {
            self.shared.emit(Event::MessageAdded { message: msg });
            self.shared.emit(Event::ChatChanged { chat });
        }
    }

    pub async fn send_text(&self, chat: &str, remote: &str, text: &str, reply_to: Option<String>) -> Result<Message, CoreError> {
        // This older API can't quote: refused rather than sent as a message of its own.
        if reply_to.is_some() {
            return Err(CoreError::Failed("replies are not supported here".into()));
        }
        let client = self.client()?;
        let jid: Jid = remote.parse().map_err(|e| CoreError::Failed(format!("{e:?}")))?;
        let mut proto = wa::Message::default();
        proto.conversation = Some(text.to_string());
        let sent = client.send(SendRequest::new(&jid, proto)).await.map_err(|e| CoreError::Failed(e.to_string()))?;
        let msg = Message {
            chat: chat.to_string(),
            id: sent.message_id.to_string(),
            sender: String::new(),
            sender_name: String::new(),
            mine: true,
            ts: now_ms(),
            content: Content::Text { text: text.to_string() },
            reply_to: None,
            status: Status::Sent,
            edited: false,
            deleted: false,
        };
        self.shared.store.add_message(&msg);
        self.shared.emit(Event::ChatChanged { chat: chat.to_string() });
        Ok(msg)
    }

    pub async fn mark_read(&self, remote: &str, ids: Vec<(String, String)>) {
        let (Ok(client), Ok(jid)) = (self.client(), remote.parse::<Jid>()) else { return };
        if ids.is_empty() {
            return;
        }
        let group = remote.ends_with("@g.us");
        if group {
            // In a group, read receipts name each message's author.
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
}

/// What the app shows of a WhatsApp message (None: nothing to show, as protocol messages).
fn content_of(m: &wa::Message) -> Option<Content> {
    let base = m.get_base_message();
    if let Some(t) = base.text_content() {
        return Some(Content::Text { text: t.to_string() });
    }
    let caption = base.get_caption().unwrap_or("").to_string();
    let media = |kind: &str, mime: Option<&String>| Some(Content::Media { kind: kind.into(), caption: caption.clone(), mime: mime.cloned().unwrap_or_default() });
    if let Some(i) = base.image_message.as_option() {
        return media("image", i.mimetype.as_ref());
    }
    if let Some(v) = base.video_message.as_option() {
        return media("video", v.mimetype.as_ref());
    }
    if let Some(a) = base.audio_message.as_option() {
        return media("audio", a.mimetype.as_ref());
    }
    if let Some(d) = base.document_message.as_option() {
        return media("document", d.mimetype.as_ref());
    }
    if let Some(s) = base.sticker_message.as_option() {
        return media("sticker", s.mimetype.as_ref());
    }
    if base.protocol_message.as_option().is_some() || base.reaction_message.as_option().is_some() || base.sender_key_distribution_message.as_option().is_some() {
        return None; // edits, deletions, reactions, keys: not messages of their own (handled later)
    }
    // Contacts, live locations, events, group invites, business messages: their text.
    if let Some(text) = crate::wa::card_summary(base) {
        return Some(Content::Text { text });
    }
    Some(Content::Unsupported { label: "Unsupported message".into() })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}
