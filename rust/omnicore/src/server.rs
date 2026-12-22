//! Where Mosaik's server is. The address built in (LICENSE_SERVER) is the default; a server
//! that moves publishes a small "where" document signed with the licence key, and the app
//! follows it, so moving the server never needs an app update.
//!
//! The document is looked up about once a week, and sooner when the server can't be reached,
//! at two places: the current server (`/where`) and a file in the public repository
//! (SERVER_DIRECTORY at build time). Only a document signed with the licence key built in,
//! newer than the one held, with https and wss addresses, is followed: a forged or replayed
//! document is ignored. tools/server-move.mjs makes one.
//!
//! ```json
//! {"v":1,"kind":"server","server":"https://…","relay":"wss://…","issued":1765000000}
//! ```
//! sent as base64url(JSON) "." base64url(Ed25519 signature), the licence tokens' format.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

const BUILT_IN: Option<&str> = option_env!("LICENSE_SERVER");
const PUBLIC_KEY: Option<&str> = option_env!("PREMIUM_PUBLIC_KEY");
/// The copy of the document in the public repository.
const DIRECTORY: &str = match option_env!("SERVER_DIRECTORY") {
    Some(d) => d,
    None => "https://raw.githubusercontent.com/kota-zo/Mosaik/main/server.json",
};
const FILE: &str = "server.json";
/// A regular look-up at most this often.
const EVERY: i64 = 7 * 86_400;
/// After a failure to reach the server, at most this often.
const AFTER_FAILURE: Duration = Duration::from_secs(6 * 3600);
/// A document dated this far in the future is refused (a clock a day off is tolerated).
const FUTURE_SLACK: i64 = 86_400;

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
pub struct Place {
    pub server: String,
    #[serde(default)]
    pub relay: String,
    pub issued: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct Held {
    /// The signed document followed, as received.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    doc: String,
    /// When the document was last looked up (seconds since 1970).
    #[serde(default)]
    checked: i64,
}

#[derive(Deserialize)]
struct Doc {
    v: i64,
    kind: String,
    server: String,
    #[serde(default)]
    relay: String,
    issued: i64,
}

struct State {
    dir: Option<PathBuf>,
    place: Option<Place>,
    last_failure_check: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State { dir: None, place: None, last_failure_check: None });

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn read_held(dir: &Path) -> Held {
    std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_held(dir: &Path, h: &Held) {
    let tmp = dir.join(format!("{FILE}.tmp"));
    if let Ok(b) = serde_json::to_vec(h) {
        if std::fs::write(&tmp, b).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join(FILE));
        }
    }
}

/// Checks a document against `key` (the licence public key, base64): the place it names.
fn verify_with(key: &str, doc: &str, now: i64) -> Result<Place, &'static str> {
    let pk: [u8; 32] = STANDARD.decode(key).ok().and_then(|k| k.try_into().ok()).ok_or("no key")?;
    let vk = ed25519_dalek::VerifyingKey::from_bytes(&pk).map_err(|_| "no key")?;
    let (body, sig) = doc.trim().split_once('.').ok_or("malformed")?;
    let sig = URL_SAFE_NO_PAD.decode(sig).map_err(|_| "malformed")?;
    let sig = ed25519_dalek::Signature::from_slice(&sig).map_err(|_| "malformed")?;
    vk.verify_strict(body.as_bytes(), &sig).map_err(|_| "bad signature")?;
    let d: Doc = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).map_err(|_| "malformed")?).map_err(|_| "malformed")?;
    if d.v != 1 || d.kind != "server" {
        return Err("not a server document");
    }
    let host_ok = |u: &str, scheme: &str| {
        u.strip_prefix(scheme).is_some_and(|rest| !rest.is_empty() && !rest.contains(['@', ' ', '\\']) && !rest.starts_with('/'))
    };
    if !host_ok(&d.server, "https://") || !(d.relay.is_empty() || host_ok(&d.relay, "wss://")) {
        return Err("bad address");
    }
    if d.issued <= 0 || d.issued > now + FUTURE_SLACK {
        return Err("bad date");
    }
    Ok(Place { server: d.server.trim_end_matches('/').to_string(), relay: d.relay.trim_end_matches('/').to_string(), issued: d.issued })
}

fn verify(doc: &str) -> Option<Place> {
    let key = PUBLIC_KEY.filter(|k| !k.is_empty())?;
    // None held yet (the server never moved): nothing to check, nothing to say.
    if doc.trim().is_empty() {
        return None;
    }
    verify_with(key, doc, now()).map_err(|e| log::warn!("server: document refused: {e}")).ok()
}

/// Reads the document held, once, at the engine's start.
pub fn init(dir: &Path) {
    let place = verify(&read_held(dir).doc);
    let mut s = state();
    s.dir = Some(dir.to_path_buf());
    s.place = place;
}

/// The server's address, without a trailing slash: the one the latest document names, else the
/// one built in.
pub fn base() -> Option<String> {
    if let Some(p) = &state().place {
        return Some(p.server.clone());
    }
    BUILT_IN.filter(|s| !s.is_empty()).map(|s| s.trim_end_matches('/').to_string())
}

/// The relay for phone↔PC links that the latest document names, if it names one.
pub fn relay() -> Option<String> {
    state().place.as_ref().map(|p| p.relay.clone()).filter(|r| !r.is_empty())
}

/// Keeps `doc` when it is valid and newer than the one held; whether it was kept.
fn offer(dir: &Path, doc: &str) -> bool {
    let Some(place) = verify(doc) else { return false };
    let mut s = state();
    if s.place.as_ref().is_some_and(|p| p.issued >= place.issued) {
        return false;
    }
    log::info!("server: moved to {} (document of {})", place.server, place.issued);
    let mut h = read_held(dir);
    h.doc = doc.trim().to_string();
    write_held(dir, &h);
    s.place = Some(place);
    true
}

async fn fetch(url: &str) -> Option<String> {
    let client = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().ok()?;
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let text = resp.text().await.ok()?;
    (text.len() < 4096).then_some(text)
}

/// Looks the document up at both places and follows the newest valid one.
async fn look_up(dir: PathBuf) {
    let mut places = vec![DIRECTORY.to_string()];
    if let Some(b) = base() {
        places.insert(0, format!("{b}/where"));
    }
    for url in places {
        if let Some(doc) = fetch(&url).await {
            offer(&dir, &doc);
        }
    }
    // Under the state's lock, as `offer` writes: this read-change-write never puts back a
    // document older than one another look-up kept meanwhile.
    let _held = state();
    let mut h = read_held(&dir);
    h.checked = now();
    write_held(&dir, &h);
}

/// The regular look-up, when a week has passed since the last one: the work to spawn, if due.
pub fn due() -> Option<impl std::future::Future<Output = ()> + Send + 'static> {
    PUBLIC_KEY.filter(|k| !k.is_empty())?;
    let dir = state().dir.clone()?;
    let last = read_held(&dir).checked;
    (now() - last >= EVERY || last > now() + FUTURE_SLACK).then(|| look_up(dir))
}

/// After the server could not be reached: a look-up now, at most every few hours. Whether the
/// server's address changed.
pub async fn unreachable() -> bool {
    if PUBLIC_KEY.filter(|k| !k.is_empty()).is_none() {
        return false;
    }
    let dir = {
        let mut s = state();
        if s.last_failure_check.is_some_and(|t| t.elapsed() < AFTER_FAILURE) {
            return false;
        }
        s.last_failure_check = Some(Instant::now());
        s.dir.clone()
    };
    let Some(dir) = dir else { return false };
    let before = base();
    look_up(dir).await;
    base() != before
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn keys() -> (SigningKey, String) {
        let sk = SigningKey::from_bytes(&[7u8; 32]);
        let pk = STANDARD.encode(sk.verifying_key().to_bytes());
        (sk, pk)
    }

    fn sign(sk: &SigningKey, json: &str) -> String {
        let body = URL_SAFE_NO_PAD.encode(json);
        let sig = sk.sign(body.as_bytes());
        format!("{body}.{}", URL_SAFE_NO_PAD.encode(sig.to_bytes()))
    }

    #[test]
    fn a_signed_document_names_the_place() {
        let (sk, pk) = keys();
        let doc = sign(&sk, r#"{"v":1,"kind":"server","server":"https://new.example/","relay":"wss://new.example","issued":1000}"#);
        let p = verify_with(&pk, &doc, 2000).unwrap();
        assert_eq!(p, Place { server: "https://new.example".into(), relay: "wss://new.example".into(), issued: 1000 });
    }

    #[test]
    fn forged_or_odd_documents_are_refused() {
        let (sk, pk) = keys();
        let other = SigningKey::from_bytes(&[9u8; 32]);
        let good = r#"{"v":1,"kind":"server","server":"https://new.example","issued":1000}"#;
        assert_eq!(verify_with(&pk, &sign(&other, good), 2000), Err("bad signature"));
        // A licence token signed with the same key is not a server document.
        let token = sign(&sk, r#"{"v":1,"k":"x","p":"premium","d":"d","e":5000}"#);
        assert!(verify_with(&pk, &token, 2000).is_err());
        for bad in [
            r#"{"v":1,"kind":"server","server":"http://new.example","issued":1000}"#,
            r#"{"v":1,"kind":"server","server":"https://","issued":1000}"#,
            r#"{"v":1,"kind":"server","server":"https://a@evil.example","issued":1000}"#,
            r#"{"v":1,"kind":"server","server":"https://new.example","relay":"ws://x","issued":1000}"#,
            r#"{"v":1,"kind":"server","server":"https://new.example","issued":0}"#,
            r#"{"v":2,"kind":"server","server":"https://new.example","issued":1000}"#,
        ] {
            assert!(verify_with(&pk, &sign(&sk, bad), 2000).is_err(), "{bad}");
        }
        // Dated far in the future.
        let late = r#"{"v":1,"kind":"server","server":"https://new.example","issued":500000}"#;
        assert_eq!(verify_with(&pk, &sign(&sk, late), 2000), Err("bad date"));
        // Tampered body.
        let doc = sign(&sk, good);
        let tampered = format!("{}x{}", &doc[..10], &doc[11..]);
        assert!(verify_with(&pk, &tampered, 2000).is_err());
    }
}
