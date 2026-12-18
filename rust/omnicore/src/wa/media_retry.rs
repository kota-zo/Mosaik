//! Expired media. WhatsApp's servers drop a file after a while (the download answers 404 or
//! 410); WhatsApp Web then asks the phone to upload it again (a "media retry" receipt) and
//! downloads it from the new path the phone answers with. Same here, once per file for a while,
//! a few at a time, so a long scroll through old photos never floods the phone.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;
use whatsapp_rust::{MediaRetryResult, MediaReuploadRequest, MessageId, MessageRef};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use whatsapp_rust::prelude::Jid;

use super::{Wa, err};
use crate::engine::EngineError;

/// The message a media came with (to name it to the phone).
pub(crate) struct MediaMessage {
    /// The chat's JID.
    pub chat: String,
    pub id: String,
    /// The author's JID (empty for the user's own messages).
    pub sender: String,
    pub from_me: bool,
}

/// How long the whole exchange may take (the library bounds each step to 30 s).
const RETRY_TIMEOUT: Duration = Duration::from_secs(70);
/// The same file is not asked again before this (a picture redrawn, a second tap).
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(60);
/// Requests to the phone at once; more media failing meanwhile just fail this time.
const MAX_AT_ONCE: usize = 4;

/// What happened to the requests made in this run, per media URI.
#[derive(Default)]
struct Asked {
    /// When it was last asked; `true` when the phone said the file is gone for good.
    at: HashMap<String, (Instant, bool)>,
}

impl Asked {
    /// May `uri` be asked to the phone now?
    fn may_ask(&mut self, uri: &str, now: Instant) -> bool {
        match self.at.get(uri) {
            Some((_, true)) => false,
            Some((when, false)) if now.duration_since(*when) < ASK_AGAIN_AFTER => false,
            _ => {
                self.at.insert(uri.to_string(), (now, false));
                true
            }
        }
    }

    fn gone_for_good(&mut self, uri: &str, now: Instant) {
        self.at.insert(uri.to_string(), (now, true));
    }
}

static ASKED: Mutex<Option<Asked>> = Mutex::new(None);
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

fn asked<T>(f: impl FnOnce(&mut Asked) -> T) -> T {
    let mut g = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Asked::default))
}

/// A download answer that means "no longer on the server" (WhatsApp Web asks the phone then).
pub(crate) fn is_gone(status: Option<u16>) -> bool {
    matches!(status, Some(404 | 410))
}

/// Counts one request in flight; `None` when enough are already running.
struct Slot;

impl Slot {
    fn take() -> Option<Slot> {
        let mut n = IN_FLIGHT.load(Ordering::Relaxed);
        loop {
            if n >= MAX_AT_ONCE {
                return None;
            }
            match IN_FLIGHT.compare_exchange_weak(n, n + 1, Ordering::AcqRel, Ordering::Relaxed) {
                Ok(_) => return Some(Slot),
                Err(now) => n = now,
            }
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Wa {
    /// Downloads media; when its file is gone from WhatsApp's servers and its message is known,
    /// asks the phone to upload it again and downloads the new copy. The second value is the
    /// media's updated download data, to keep for next time.
    pub(crate) async fn download_or_reupload(&self, uri: &str, source: &Value, message: Option<MediaMessage>) -> Result<(Vec<u8>, Option<Value>), EngineError> {
        let status = match self.fetch(source).await {
            Ok(data) => return Ok((data, None)),
            Err((status, e)) if !is_gone(status) => return Err(e),
            Err((status, _)) => status,
        };
        let fail = || err(format!("this media is no longer on WhatsApp's servers (status {})", status.unwrap_or(0)));
        let Some(message) = message else { return Err(fail()) };
        // A free slot first: a file left out because enough requests run is asked next time.
        let Some(_slot) = Slot::take() else { return Err(fail()) };
        if !asked(|a| a.may_ask(uri, Instant::now())) {
            return Err(fail());
        }
        let path = match tokio::time::timeout(RETRY_TIMEOUT, self.ask_reupload(source, &message)).await {
            Ok(Ok(Some(path))) => path,
            Ok(Ok(None)) => {
                self.phone_seen(crate::inbox::now_ms());
                asked(|a| a.gone_for_good(uri, Instant::now()));
                return Err(err("the phone no longer has this media"));
            }
            Ok(Err(e)) => {
                log::warn!("whatsapp: media retry: {e}");
                return Err(fail());
            }
            Err(_) => {
                log::warn!("whatsapp: media retry: no answer from the phone");
                return Err(fail());
            }
        };
        // The phone answered: it is online.
        self.phone_seen(crate::inbox::now_ms());
        let mut fresh = source.clone();
        fresh["dp"] = Value::String(path);
        let data = self.fetch(&fresh).await.map_err(|(_, e)| e)?;
        Ok((data, Some(fresh)))
    }

    /// The media retry receipt and the phone's answer: the new direct path, or `None` when the
    /// phone does not have the file any more.
    async fn ask_reupload(&self, source: &Value, m: &MediaMessage) -> Result<Option<String>, EngineError> {
        let client = self.client()?;
        let key: [u8; 32] = B64
            .decode(source["mk"].as_str().unwrap_or_default())
            .ok()
            .and_then(|k| k.try_into().ok())
            .ok_or_else(|| err("media key missing"))?;
        let chat: Jid = m.chat.parse().map_err(|e| err(format!("{e:?}")))?;
        let sender: Option<Jid> = if m.sender.is_empty() { None } else { m.sender.parse().ok() };
        let id = MessageId::new(&m.id).map_err(|e| err(format!("{e:?}")))?;
        let target = MessageRef::new(&chat, id, sender.as_ref(), m.from_me).map_err(|e| err(format!("{e:?}")))?;
        let answer = client.media_reupload().request(&MediaReuploadRequest { target, media_key: &key }).await.map_err(err)?;
        match answer {
            MediaRetryResult::Success { direct_path, .. } => Ok(Some(direct_path)),
            MediaRetryResult::NotFound => Ok(None),
            other => Err(err(format!("{other:?}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_file_is_asked_again() {
        assert!(is_gone(Some(404)));
        assert!(is_gone(Some(410)));
        for s in [None, Some(401), Some(403), Some(429), Some(500)] {
            assert!(!is_gone(s));
        }
    }

    #[test]
    fn the_phone_is_asked_once_per_file_for_a_while() {
        let mut a = Asked::default();
        let t = Instant::now();
        assert!(a.may_ask("u1", t));
        assert!(!a.may_ask("u1", t + Duration::from_secs(5)));
        assert!(a.may_ask("u2", t));
        assert!(a.may_ask("u1", t + ASK_AGAIN_AFTER + Duration::from_secs(1)));
        a.gone_for_good("u1", t);
        assert!(!a.may_ask("u1", t + Duration::from_secs(3600)));
    }

    #[test]
    fn only_a_few_requests_run_at_once() {
        let slots: Vec<_> = (0..MAX_AT_ONCE).map(|_| Slot::take()).collect();
        assert!(slots.iter().all(Option::is_some));
        assert!(Slot::take().is_none());
        drop(slots);
        assert!(Slot::take().is_some());
    }
}
