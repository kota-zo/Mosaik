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
    Send,
    UpdateMessage,
    BatchUpdateMessages,
    UpdateConversation,
    SendTyping,
    QueryMessageWindow,
    InitializeWebKey,
    GetUploadLocations,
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
            Self::Send => "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/CreateContentMessage",
            Self::UpdateMessage => {
                "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/UpdateContentMessage"
            }
            Self::BatchUpdateMessages => {
                "https://web.snapchat.com/messagingcoreservice.MessagingCoreService/BatchUpdateContentMessages"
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
        crate::chrome_net::fetch_without_cookies(http.get(url), &http::Method::GET, url, PAGE)
    } else {
        crate::chrome_net::subresource(http.get(url), url, PAGE, crate::chrome_net::Media::of(url))
    };
    let response = rb
        .send()
        .await
        .map_err(|_| Error::Offline)?;
    status(&response)?;
    bounded(response, MAX_FRAME).await
}

/// Fetches and caches Snapchat's public Bolt `network_mapping.bin` (mapping numeric `location_id`
/// -> short CDN bucket like `92 -> "bg"`, `4 -> "d"`, `8 -> "h"`, etc.).
pub(super) async fn bolt_bucket(http: &Client, location_id: u64) -> String {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static MAP: OnceLock<Mutex<HashMap<u64, String>>> = OnceLock::new();
    let cache = MAP.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&location_id).cloned() {
        return hit;
    }
    if cache.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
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

#[derive(Debug, thiserror::Error)]
pub(super) enum Error {
    #[error("Reconnect your Snapchat session.")]
    Auth,
    #[error("Snapchat requires verification in your browser.")]
    Verify,
    #[error("Snapchat is temporarily rate limiting requests.")]
    Limited(u64),
    #[error("Could not reach Snapchat.")]
    Offline,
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
    let mut body = Vec::new();
    let mut stream = std::pin::pin!(response.bytes_stream());
    while let Some(chunk) = futures_util::StreamExt::next(&mut stream).await {
        let chunk = chunk.map_err(|_| Error::Offline)?;
        if chunk.len() > limit - body.len() {
            return Err(Error::Protocol("Snapchat response exceeds the size limit."));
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

/// The account's bearer from its session `cookies`; its requests then name `browser` (the one
/// `http` was made with).
pub(super) async fn authorize(http: &Client, cookies: &str, browser: crate::client_id::Browser) -> Result<Access, Error> {
    let nonce = cookies
        .split("; ")
        .find_map(|c| c.strip_prefix("__Host-sc-a-nonce="))
        .ok_or(Error::Auth)?;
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
    Ok(Access { me, bearer, nonce, client_ua: crate::client_id::snapchat_client_ua(browser) })
}

pub(super) async fn rpc(http: &Client, access: &Access, method: Endpoint, body: Vec<u8>) -> Result<Vec<u8>, Error> {
    // The web client's gRPC-Web call: a fetch of its page to web.snapchat.com (same site).
    let url = method.url();
    let rb = crate::chrome_net::in_order(http.post(url), crate::chrome_net::Order::SnapRpc);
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
    status(&response)?;
    if let Some(status) = response.headers().get("grpc-status") {
        match status.as_bytes() {
            b"0" => (),
            b"16" => return Err(Error::Auth),
            b"7" => return Err(Error::Verify),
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
                            "7" => return Err(Error::Verify),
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
    status(&response)?;
    bounded(response, MAX_FRAME).await
}

#[cfg(test)]
mod tests {
    use super::*;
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
