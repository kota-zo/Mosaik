//! The account cookie is scoped to the accounts service. Only its short-lived bearer goes
//! to the fixed messaging origin. Redirects and additional sign-in challenges end the exchange.
use http::{StatusCode, header};
use wreq::{Client, Response};
use std::time::Duration;

const SSO: &str = "https://accounts.snapchat.com/accounts/sso?client_id=web-calling-corp--prod";
/// The page Snapchat's web client runs in: its requests' Origin, Referer and fetch metadata.
pub(super) const PAGE: &str = "https://www.snapchat.com/web";
/// Where the browser of the account in `slot` is kept (client_id.rs; Snap::browser reads it):
/// "snap.browser" for the first account (as before several accounts), "snap#2.browser"…
pub(super) fn browser_key(slot: u32) -> String {
    crate::accounts::slot_key("snap", slot, "browser")
}
pub(super) enum Endpoint {
    Feed,
    OlderConversations,
    Delta,
    DeltaBatch,
    PublicNames,
    Friends,
    Send,
    UpdateMessage,
    BatchUpdateMessages,
    CreateConversation,
    UpdateConversation,
    SendTyping,
    QueryMessageWindow,
    InitializeWebKey,
    GetUploadLocations,
    /// The account's own core data and Snapchat Web's settings: for the terms (snap/terms.rs).
    CoreData,
    Settings,
    AcceptTerms,
}

impl Endpoint {
    fn url(self) -> &'static str {
        match self {
            Self::OlderConversations => {
                "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/QueryConversations"
            }
            Self::Delta => "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/DeltaSync",
            Self::Feed => "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/SyncConversations",
            Self::DeltaBatch => "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/BatchDeltaSync",
            Self::PublicNames => "https://web.snapchat.com/com.snapchat.atlas.gw.AtlasGw/GetSnapchatterPublicInfo",
            Self::Friends => "https://web.snapchat.com/com.snapchat.atlas.gw.AtlasGw/SyncFriendData",
            Self::Send => "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/CreateContentMessage",
            Self::UpdateMessage => {
                "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/UpdateContentMessage"
            }
            Self::BatchUpdateMessages => {
                "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/BatchUpdateContentMessages"
            }
            Self::CreateConversation => {
                "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/CreateConversation"
            }
            Self::UpdateConversation => {
                "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/UpdateConversation"
            }
            Self::SendTyping => {
                "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/SendTypingNotification"
            }
            Self::QueryMessageWindow => {
                "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/QueryMessageWindow"
            }
            Self::InitializeWebKey => {
                "https://web.snapchat.com/snapchat.fidelius.FideliusIdentityService/InitializeWebKey"
            }
            Self::CoreData => "https://web.snapchat.com/com.snapchat.deltaforce.external.DeltaForce/DeltaSync",
            Self::Settings => "https://web.snapchat.com/snapchat.cdp.cof.CircumstancesService/targetingQuery",
            Self::AcceptTerms => "https://web.snapchat.com/com.snapchat.atlas.gw.AtlasGw/AcceptTermsOfUse",
            Self::GetUploadLocations => {
                "https://web.snapchat.com/snapchat.content.v2.MediaDeliveryService/getUploadLocations"
            }
        }
    }
}

pub(super) async fn put_upload(http: &Client, url: &str, data: Vec<u8>) -> Result<(), Error> {
    if !url.starts_with("https://") {
        return Err(Error::Protocol("Invalid Bolt upload URL."));
    }
    // The web client's upload: a cross-site request without cookies to the media service.
    let response = crate::chrome_net::fetch_without_cookies(http.put(url), &http::Method::PUT, url, PAGE)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .timeout(upload_time(data.len()))
        .body(data)
        .send()
        .await
        .map_err(|_| Error::Offline)?;
    status(&response)?;
    Ok(())
}

pub(crate) fn is_cdn(url: &str) -> bool {
    let host = url
        .strip_prefix("https://")
        .and_then(|r| r.split('/').next())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        host.as_str(),
        "cf-st.sc-cdn.net" | "bolt-gcdn.sc-cdn.net" | "sdk.bitmoji.com" | "images.bitmoji.com" | "app.snapchat.com"
    )
}

/// Where a sticker's picture may come from: Snapchat's own hosts, and GIPHY's.
pub(super) fn is_media_host(url: &str) -> bool {
    let host = url.strip_prefix("https://").and_then(|r| r.split('/').next()).unwrap_or("").to_ascii_lowercase();
    is_cdn(url)
        || matches!(
            host.as_str(),
            "i.giphy.com" | "media.giphy.com" | "media0.giphy.com" | "media1.giphy.com" | "media2.giphy.com" | "media3.giphy.com" | "media4.giphy.com"
        )
}

pub(super) async fn fetch_cdn(http: &Client, url: &str) -> Result<Vec<u8>, Error> {
    fetch_media(http, url, false).await
}

/// An encrypted Bolt object (or Bolt's network map): the web client reads those with a script
/// (it decrypts them), so a cross-site fetch without cookies rather than an `<img>`.
pub(super) async fn fetch_bolt(http: &Client, url: &str) -> Result<Vec<u8>, Error> {
    fetch_media(http, url, true).await
}

async fn fetch_media(http: &Client, url: &str, script: bool) -> Result<Vec<u8>, Error> {
    if !is_media_host(url) {
        return Err(Error::Protocol("Snapchat media host not allowed."));
    }
    // As the page's <img> (or <video>) loads it, or its script.
    let rb = if script {
        patient(crate::chrome_net::fetch_without_cookies(http.get(url), &http::Method::GET, url, PAGE))
    } else {
        crate::chrome_net::subresource(http.get(url), url, PAGE, crate::chrome_net::Media::of(url))
    };
    let response = rb
        .send()
        .await
        .map_err(|_| Error::Offline)?;
    status(&response)?;
    bounded(response, if script { MAX_MEDIA } else { MAX_FRAME }).await
}

/// Fetches and caches Snapchat's public Bolt `network_mapping.bin` (mapping numeric `location_id`
/// -> short CDN bucket like `92 -> "bg"`, `4 -> "d"`, `8 -> "h"`, etc.).
pub(super) async fn bolt_bucket(http: &Client, location_id: u64) -> String {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;
    static MAP: OnceLock<Mutex<HashMap<u64, String>>> = OnceLock::new();
    // When the list was last asked for: again after a day, or for a place it doesn't have
    // (a new one), at most every ten minutes.
    static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
    let cache = MAP.get_or_init(|| Mutex::new(HashMap::new()));
    let hit = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&location_id).cloned();
    let ask = {
        let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        let every = Duration::from_secs(if hit.is_some() { 86_400 } else { 600 });
        let due = asked.is_none_or(|t| t.elapsed() >= every);
        if due {
            *asked = Some(Instant::now());
        }
        due
    };
    if let Some(hit) = hit.clone().filter(|_| !ask) {
        return hit;
    }
    if ask
        && let Ok(raw) = fetch_bolt(http, "https://bolt-gcdn.sc-cdn.net/sc-bolt-nm-prod/network_mapping.bin").await {
            let mut parsed = HashMap::new();
            for item in super::wire::Fields::new(&raw).flatten() {
                if item.0 != 2 {
                    continue;
                }
                let super::wire::Value::Bytes(loc_msg) = item.1 else { continue };
                let mut lid = 0u64;
                let mut short_bucket = String::new();
                for f in super::wire::Fields::new(loc_msg).flatten() {
                    match f {
                        (1, super::wire::Value::Varint(v)) => lid = v,
                        (6, super::wire::Value::Bytes(s)) => {
                            if let Ok(text) = std::str::from_utf8(s)
                                && !text.is_empty() {
                                    short_bucket = text.to_string();
                                }
                        }
                        _ => {}
                    }
                }
                if lid > 0 && !short_bucket.is_empty() {
                    parsed.insert(lid, short_bucket);
                }
            }
            if !parsed.is_empty() {
                *cache.lock().unwrap_or_else(|e| e.into_inner()) = parsed;
            }
        }
    if let Some(hit) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&location_id).cloned() {
        return hit;
    }
    // Built-in fallback for common global/EU/US Bolt locations.
    match location_id {
        1 => "a",
        2 => "b",
        3 => "c",
        4 => "d",
        5 => "e",
        8 => "h",
        92 => "bg",
        _ => "bg",
    }
    .to_string()
}
pub(super) const MAX_FRAME: usize = 16 * 1024 * 1024;
/// The largest photo or video received or sent: held in memory, twice while it is decrypted.
pub(super) const MAX_MEDIA: usize = 128 << 20;
/// A video may take longer than the client's 30 s, which count to the end of the body: what is
/// watched is that something still comes.
const MEDIA_TIME: Duration = Duration::from_secs(600);
const MEDIA_SILENCE: Duration = Duration::from_secs(30);

fn patient(rb: wreq::RequestBuilder) -> wreq::RequestBuilder {
    rb.timeout(MEDIA_TIME).read_timeout(MEDIA_SILENCE)
}

/// How long an upload may take: 30 s, and what its size needs at 64 KB/s. (No silence to watch:
/// the server says nothing until it has the whole file.)
fn upload_time(bytes: usize) -> Duration {
    Duration::from_secs(30 + bytes as u64 / (64 << 10)).min(MEDIA_TIME)
}

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("Reconnect your Snapchat session.")]
    Auth,
    #[error("Snapchat requires verification in your browser.")]
    Verify,
    /// One request refused with a session Snapchat had just accepted: not a sign that the
    /// session itself is no longer good (a new authorization tells).
    #[error("Snapchat refused the request.")]
    Refused,
    #[error("Snapchat is temporarily rate limiting requests.")]
    Limited(u64),
    #[error("Could not reach Snapchat.")]
    Offline,
    /// Larger than what is read here: another address would give the same (in the words of
    /// chrome_net.rs, which say not to try again).
    #[error("this file is too large to download here")]
    TooLarge,
    #[error("{0}")]
    Protocol(&'static str),
}

pub(super) struct Access {
    pub me: String,
    bearer: header::HeaderValue,
    // The messaging service also wants the session's nonce, as the cookie `sc-a-nonce`.
    nonce: header::HeaderValue,
    /// The web client's name with the account's browser. The messaging service refuses
    /// requests ("invalid user agent") without a web client's name.
    client_ua: String,
    /// The account's rate limit (see [limit_left]).
    gate: u64,
}

/// Until when each session asked to wait: Snapchat's delay holds for everything the account
/// asks (history, media, writes), not only for the request that was refused.
static LIMITED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, std::time::Instant>>> = std::sync::LazyLock::new(Default::default);

/// A session's key in [LIMITED] (its nonce, not kept in clear).
fn gate_of(nonce: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    nonce.hash(&mut h);
    h.finish()
}

/// Refused here, without a request, while the wait Snapchat asked for isn't over.
fn limit_left(gate: u64) -> Result<(), Error> {
    let until = LIMITED.lock().unwrap_or_else(|e| e.into_inner()).get(&gate).copied();
    match until.map(|t| t.saturating_duration_since(std::time::Instant::now())) {
        Some(left) if !left.is_zero() => Err(Error::Limited(left.as_secs_f64().ceil() as u64)),
        _ => Ok(()),
    }
}

/// An answer, its rate limit noted for the session's next requests.
fn noted<T>(gate: u64, r: Result<T, Error>) -> Result<T, Error> {
    if let Err(Error::Limited(seconds)) = &r {
        let until = std::time::Instant::now() + Duration::from_secs(*seconds);
        let mut all = LIMITED.lock().unwrap_or_else(|e| e.into_inner());
        let e = all.entry(gate).or_insert(until);
        *e = (*e).max(until);
    }
    r
}

impl Access {
    /// What the duplex socket's upgrade carries: the bearer's token alone (the page passes it
    /// as a subprotocol, which cannot hold "Bearer ") and the session's nonce cookie (a
    /// snapchat.com cookie the browser also sends to the socket's host).
    pub(super) fn duplex_credentials(&self) -> Option<(String, String)> {
        let token = self.bearer.to_str().ok()?.strip_prefix("Bearer ")?.to_string();
        let nonce = self.nonce.to_str().ok()?.to_string();
        Some((token, nonce))
    }
}

/// An HTTP client for one account: `browser` is the one web.snapchat.com runs in for it, and
/// the connection is made as that Chrome makes it (chrome_net.rs: TLS, HTTP/2, header order).
pub(super) fn client(browser: crate::client_id::Browser) -> Result<Client, Error> {
    crate::chrome_net::client(browser)
        .redirect(wreq::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| Error::Offline)
}

/// The client of `key` (an account, or Bolt media fetched as one browser), kept so that its
/// connections are reused as a browser reuses them, rather than a new TLS connection per
/// picture; made again when the account's browser changes.
pub(super) fn kept_client(key: &str, browser: crate::client_id::Browser) -> Result<Client, Error> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static KEPT: OnceLock<Mutex<HashMap<String, (crate::client_id::Browser, Client)>>> = OnceLock::new();
    let mut kept = KEPT.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    if let Some((b, c)) = kept.get(key)
        && *b == browser
    {
        return Ok(c.clone());
    }
    let c = client(browser)?;
    kept.insert(key.to_string(), (browser, c.clone()));
    Ok(c)
}

pub(super) fn account_cookies(input: &str) -> Result<String, Error> {
    let invalid = Error::Protocol("Enter the cookies of your own signed-in Snapchat account.");
    if input.len() > 32_768 || input.bytes().any(|c| c.is_ascii_control()) {
        return Err(invalid);
    }
    let input = input.trim();
    let raw = input
        .strip_prefix("Cookie:")
        .or_else(|| input.strip_prefix("cookie:"))
        .unwrap_or(input);
    let mut kept = std::collections::BTreeMap::new();
    for pair in raw.split(';') {
        let Some((name, value)) = pair.trim().split_once('=') else {
            continue;
        };
        if !matches!(
            name,
            "__Host-sc-a-auth-session" | "__Host-sc-a-session" | "__Host-sc-a-nonce" | "__Host-X-Snap-Client-Cookie"
        ) {
            continue;
        }
        if value.is_empty()
            || !value
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b',' | b'\\'))
            || kept.insert(name, value).is_some()
        {
            return Err(invalid);
        }
    }
    if !kept.contains_key("__Host-sc-a-auth-session") && !kept.contains_key("__Host-sc-a-session")
        || !kept.contains_key("__Host-sc-a-nonce")
    {
        return Err(invalid);
    }
    Ok(kept
        .into_iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; "))
}

fn uuid(raw: &str) -> bool {
    raw.len() == 36
        && raw.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

async fn bounded(response: Response, limit: usize) -> Result<Vec<u8>, Error> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(Error::TooLarge);
    }
    let mut body = Vec::new();
    let mut stream = std::pin::pin!(response.bytes_stream());
    while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
        let chunk = chunk.map_err(|_| Error::Offline)?;
        if chunk.len() > limit - body.len() {
            return Err(Error::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn status(response: &Response) -> Result<(), Error> {
    match response.status() {
        StatusCode::UNAUTHORIZED => Err(Error::Auth),
        StatusCode::FORBIDDEN => Err(Error::Verify),
        StatusCode::TOO_MANY_REQUESTS => {
            let wait = crate::client_id::retry_after(response.headers())
                .map_or(crate::client_id::RATE_LIMIT_WAIT.as_secs(), |d| d.as_secs_f64().ceil() as u64);
            Err(Error::Limited(wait))
        }
        s if s.is_redirection() => Err(Error::Verify),
        s if s.is_server_error() => Err(Error::Offline),
        s if s.is_success() => Ok(()),
        _ => Err(Error::Protocol("Snapchat refused the request.")),
    }
}

/// A 403 to a request sent with a bearer: that request is refused, the session may be fine.
fn refused(e: Error) -> Error {
    match e {
        Error::Verify => Error::Refused,
        e => e,
    }
}

/// The account's bearer from its session `cookies`; its requests then name `browser` (the one
/// `http` was made with).
pub(super) async fn authorize(http: &Client, cookies: &str, browser: crate::client_id::Browser) -> Result<Access, Error> {
    let nonce = cookies
        .split("; ")
        .find_map(|c| c.strip_prefix("__Host-sc-a-nonce="))
        .ok_or(Error::Auth)?;
    let gate = gate_of(nonce);
    limit_left(gate)?;
    noted(gate, authorize_now(http, cookies, nonce, browser).await)
}

async fn authorize_now(http: &Client, cookies: &str, nonce: &str, browser: crate::client_id::Browser) -> Result<Access, Error> {
    let gate = gate_of(nonce);
    let mut nonce = header::HeaderValue::from_str(&format!("sc-a-nonce={nonce}")).map_err(|_| Error::Auth)?;
    nonce.set_sensitive(true);
    let mut cookie = header::HeaderValue::from_str(cookies).map_err(|_| Error::Auth)?;
    cookie.set_sensitive(true);
    // A fetch of the web client's page to the accounts service (same site, with its cookies).
    let rb = crate::chrome_net::in_order(http.post(SSO), crate::chrome_net::Order::SnapSso);
    let response = crate::chrome_net::fetch(rb, &http::Method::POST, SSO, PAGE, None)
        .header(header::COOKIE, cookie)
        .header("scuid", "1")
        .header(header::CONTENT_LENGTH, 0)
        .send()
        .await
        .map_err(|_| Error::Offline)?;
    status(&response)?;
    let me = response
        .headers()
        .get("scuid")
        .and_then(|v| v.to_str().ok())
        .filter(|s| uuid(s))
        .ok_or(Error::Auth)?
        .to_ascii_lowercase();
    let bytes = bounded(response, 16_384).await?;
    let token = std::str::from_utf8(&bytes).map_err(|_| Error::Auth)?.trim();
    if token.is_empty()
        || !token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-._~+/=".contains(&c))
    {
        return Err(Error::Auth);
    }
    let mut bearer = header::HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| Error::Auth)?;
    bearer.set_sensitive(true);
    Ok(Access { me, bearer, nonce, client_ua: crate::client_id::snapchat_client_ua(browser), gate })
}

pub(super) async fn rpc(http: &Client, access: &Access, method: Endpoint, body: Vec<u8>) -> Result<Vec<u8>, Error> {
    // A key registered can push another device of the account out of its list: never in a test.
    if cfg!(test) && matches!(method, Endpoint::InitializeWebKey) {
        return Err(Error::Protocol("No key is registered from a test."));
    }
    limit_left(access.gate)?;
    noted(access.gate, rpc_now(http, access, method, body).await)
}

async fn rpc_now(http: &Client, access: &Access, method: Endpoint, body: Vec<u8>) -> Result<Vec<u8>, Error> {
    // The web client's gRPC-Web call: a fetch of its page to web.snapchat.com (same site).
    let core_data = matches!(method, Endpoint::CoreData);
    let url = method.url();
    let mut rb = crate::chrome_net::in_order(http.post(url), crate::chrome_net::Order::SnapRpc);
    if core_data {
        rb = rb.header("caller-source", "WEB-ACCOUNTS");
    }
    let response = crate::chrome_net::fetch(rb, &http::Method::POST, url, PAGE, Some("application/grpc-web+proto"))
        .header(header::AUTHORIZATION, access.bearer.clone())
        .header(header::COOKIE, access.nonce.clone())
        .header("x-snap-client-user-agent", access.client_ua.as_str())
        .header("x-user-agent", "grpc-web-javascript/0.1")
        .header(header::CONTENT_TYPE, "application/grpc-web+proto")
        .header("x-grpc-web", "1")
        .body(body)
        .send()
        .await
        .map_err(|_| Error::Offline)?;
    status(&response).map_err(refused)?;
    if let Some(status) = response.headers().get("grpc-status") {
        match status.as_bytes() {
            b"0" => (),
            b"16" => return Err(Error::Auth),
            b"7" => return Err(Error::Refused),
            b"8" => return Err(Error::Limited(60)),
            _ => return Err(Error::Protocol("Snapchat refused the messaging request.")),
        }
    }
    let ty = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim();
    if !matches!(ty, "application/grpc-web+proto" | "application/grpc-web") {
        return Err(Error::Protocol("Snapchat did not return a messaging response."));
    }
    let body = bounded(response, MAX_FRAME).await?;
    // Some gateways put status in the final trailer rather than an HTTP header.
    let mut remaining = body.as_slice();
    while let Some(header) = remaining.get(..5) {
        let n = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
        let Some(payload) = remaining.get(5..).and_then(|body| body.get(..n)) else {
            break;
        };
        if header[0] == 0x80 {
            for line in std::str::from_utf8(payload).unwrap_or("").lines() {
                if let Some((name, val)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("grpc-status") {
                        match val.trim() {
                            "16" => return Err(Error::Auth),
                            "7" => return Err(Error::Refused),
                            "8" => return Err(Error::Limited(60)),
                            _ => (),
                        }
                    }
            }
        }
        remaining = &remaining[5 + n..];
    }
    Ok(body)
}

/// A story service call (plain protobuf, no gRPC-Web frame), to one of the story paths only.
pub(super) async fn story_call(http: &Client, access: &Access, path: &str, body: Vec<u8>) -> Result<Vec<u8>, Error> {
    use super::story::{FEED_PATH, READ_RECEIPTS_PATH, VIEW_HISTORY_PATH};
    if ![FEED_PATH, VIEW_HISTORY_PATH, READ_RECEIPTS_PATH].contains(&path) {
        return Err(Error::Protocol("Snapchat story request not allowed."));
    }
    limit_left(access.gate)?;
    noted(access.gate, story_now(http, access, path, body).await)
}

async fn story_now(http: &Client, access: &Access, path: &str, body: Vec<u8>) -> Result<Vec<u8>, Error> {
    let url = format!("https://web.snapchat.com{path}");
    let rb = crate::chrome_net::in_order(http.post(&url), crate::chrome_net::Order::SnapStory);
    let response = crate::chrome_net::fetch(rb, &http::Method::POST, &url, PAGE, None)
        .header(header::AUTHORIZATION, access.bearer.clone())
        .header(header::COOKIE, access.nonce.clone())
        .header("x-snap-client-user-agent", access.client_ua.as_str())
        .body(body)
        .send()
        .await
        .map_err(|_| Error::Offline)?;
    status(&response).map_err(refused)?;
    bounded(response, MAX_FRAME).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wait Snapchat asked for holds for the session's every request, and only for its own.
    #[test]
    fn a_rate_limit_holds_for_the_whole_session() {
        let (a, b) = (gate_of("one"), gate_of("two"));
        assert!(limit_left(a).is_ok());
        assert!(noted::<()>(a, Err(Error::Limited(600))).is_err());
        assert!(noted::<()>(a, Err(Error::Limited(5))).is_err());
        assert!(matches!(limit_left(a), Err(Error::Limited(s)) if (590..=600).contains(&s)));
        assert!(limit_left(b).is_ok());
        assert!(matches!(refused(Error::Verify), Error::Refused));
    }

    /// A server that gives `chunks` pieces of a body, one every 100 ms.
    async fn slow_server(chunks: usize) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let _ = s.read(&mut [0u8; 4096]).await;
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n").await;
                    for _ in 0..chunks {
                        if s.write_all(&[7u8; 100]).await.is_err() {
                            return;
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                });
            }
        });
        url
    }

    /// A video still coming is not cut at the client's own time; it is at the size limit.
    #[tokio::test]
    async fn a_slow_video_comes_whole_and_a_huge_one_is_refused() {
        let url = slow_server(10).await;
        let http = Client::builder().no_proxy().timeout(Duration::from_millis(400)).build().unwrap();
        let cut = bounded(http.get(&url).send().await.unwrap(), 5_000).await;
        assert!(matches!(cut, Err(Error::Offline)));
        let whole = bounded(patient(http.get(&url)).send().await.unwrap(), 5_000).await.unwrap();
        assert_eq!(whole.len(), 1_000);
        let huge = bounded(patient(http.get(&url)).send().await.unwrap(), 250).await;
        assert!(matches!(huge, Err(Error::TooLarge)));
    }

    #[test]
    fn an_upload_has_the_time_its_size_needs() {
        assert_eq!(upload_time(300_000), Duration::from_secs(34));
        assert_eq!(upload_time(20 << 20), Duration::from_secs(350));
        assert_eq!(upload_time(MAX_MEDIA), MEDIA_TIME);
    }

    #[test]
    fn scopes_credentials_and_rejects_ambiguous_headers() {
        assert_eq!(
            account_cookies("Cookie: unrelated=secret; __Host-sc-a-auth-session=a=b; __Host-sc-a-nonce=n").unwrap(),
            "__Host-sc-a-auth-session=a=b; __Host-sc-a-nonce=n"
        );
        for bad in [
            "",
            "name=a",
            "__Host-sc-a-auth-session=a",
            "__Host-sc-a-session=x; __Host-sc-a-session=y",
            "__Host-sc-a-session=a\r\nx:x",
        ] {
            assert!(account_cookies(bad).is_err());
        }
    }
}
