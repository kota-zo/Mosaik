//! The connections of the web clients (Instagram, Messenger, Discord, LinkedIn): made the way the
//! Chrome named by `client_id::Browser` makes them, so the TLS handshake and the HTTP/2 settings
//! tell the same story as the User-Agent and the client hints.
//!
//! - TLS (BoringSSL, the library Chrome uses): Chrome's cipher suites, groups (X25519MLKEM768
//!   first), signature algorithms, GREASE, extension order shuffled per connection, ECH GREASE,
//!   ALPS (new codepoint) for h2, brotli certificate compression, OCSP and SCT requests, session
//!   resumption with a pre-shared key.
//! - HTTP/2: Chrome's SETTINGS (values and order), connection window, the priority of the
//!   HEADERS frame and the pseudo-header order (`:method :authority :scheme :path`).
//! - Headers: client hints, User-Agent, Accept-Encoding and Accept-Language on every request,
//!   in the order Chrome writes them.
//! - WebSockets: their own HTTP/1.1 connection (ALPN `http/1.1` only, no ALPS), the upgrade's
//!   headers in Chrome's order and case.
//!
//! The Chrome version itself is `chrome_major!` in client_id.rs. When it moves, compare this
//! profile with a capture of that Chrome (docs/dev/client-identity.md, "Checking the
//! fingerprint") and then set `CHECKED_WITH_CHROME`: `profile_checked_for_current_chrome`
//! fails until then.
//!
//! What BoringSSL cannot do here yet (Chrome 158, December 2026): the `trust_anchors`
//! extension (0xca34), and GREASE plus the ML-DSA entries (0x0904-0x0906) at the head of
//! `signature_algorithms`. The ClientHello is otherwise Chrome's: same ciphers, groups,
//! extensions and ALPS, the one Chrome sent before those additions.
use std::time::Duration;

use http::header::{HeaderMap, HeaderValue};
use wreq::header::OrigHeaderMap;
use wreq::http2::{Http2Options, PseudoId, PseudoOrder, SettingId, SettingsOrder, StreamDependency, StreamId};
use wreq::tls::compress::{CertificateCompressionAlgorithm, CertificateCompressor, Codec};
use wreq::tls::{AlpnProtocol, AlpsProtocol, TlsOptions, TlsVersion};

use crate::client_id::Browser;

/// The Chrome whose connection this profile was last compared with.
#[cfg_attr(not(test), allow(dead_code))]
pub const CHECKED_WITH_CHROME: u32 = 158;

const CIPHERS: &str = "TLS_AES_128_GCM_SHA256:TLS_AES_256_GCM_SHA384:TLS_CHACHA20_POLY1305_SHA256:\
TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256:TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256:\
TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384:TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384:\
TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256:TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256:\
TLS_ECDHE_RSA_WITH_AES_128_CBC_SHA:TLS_ECDHE_RSA_WITH_AES_256_CBC_SHA:\
TLS_RSA_WITH_AES_128_GCM_SHA256:TLS_RSA_WITH_AES_256_GCM_SHA384:\
TLS_RSA_WITH_AES_128_CBC_SHA:TLS_RSA_WITH_AES_256_CBC_SHA";

const GROUPS: &str = "X25519MLKEM768:X25519:P-256:P-384";

const SIGALGS: &str = "ecdsa_secp256r1_sha256:rsa_pss_rsae_sha256:rsa_pkcs1_sha256:\
ecdsa_secp384r1_sha384:rsa_pss_rsae_sha384:rsa_pkcs1_sha384:rsa_pss_rsae_sha512:rsa_pkcs1_sha512";

/// What Chrome accepts as content encodings.
pub const ACCEPT_ENCODING: &str = "gzip, deflate, br, zstd";

/// Chrome's brotli certificate compression (only decompression is ever used by a client).
#[derive(Debug)]
struct Brotli;

impl CertificateCompressor for Brotli {
    fn compress(&self) -> Codec {
        Codec::Pointer(|input, output| {
            let mut w = brotli::CompressorWriter::new(output, input.len().max(1), 11, 22);
            std::io::Write::write_all(&mut w, input)?;
            std::io::Write::flush(&mut w)
        })
    }

    fn decompress(&self) -> Codec {
        Codec::Pointer(|input, output| {
            let mut r = brotli::Decompressor::new(input, 4096);
            std::io::copy(&mut r, output).map(|_| ())
        })
    }

    fn algorithm(&self) -> CertificateCompressionAlgorithm {
        CertificateCompressionAlgorithm::BROTLI
    }
}

static COMPRESSORS: &[&'static dyn CertificateCompressor] = &[&Brotli];

/// Chrome's TLS for a page's connections (h2 and http/1.1 offered, ALPS for h2), or for a
/// WebSocket (http/1.1 only, so no ALPS).
fn tls(websocket: bool) -> TlsOptions {
    let b = TlsOptions::builder()
        .grease_enabled(true)
        .permute_extensions(true)
        .enable_ech_grease(true)
        .enable_ocsp_stapling(true)
        .enable_signed_cert_timestamps(true)
        .pre_shared_key(true)
        .curves_list(GROUPS)
        .cipher_list(CIPHERS)
        .sigalgs_list(SIGALGS)
        .min_tls_version(TlsVersion::TLS_1_2)
        .max_tls_version(TlsVersion::TLS_1_3)
        // The cipher order of a computer with AES instructions, whatever the phone has.
        .aes_hw_override(true)
        .certificate_compressors(COMPRESSORS);
    if websocket {
        b.alpn_protocols([AlpnProtocol::HTTP1]).build()
    } else {
        b.alpn_protocols([AlpnProtocol::HTTP2, AlpnProtocol::HTTP1])
            .alps_protocols([AlpsProtocol::HTTP2])
            .alps_use_new_codepoint(true)
            .build()
    }
}

/// Chrome's HTTP/2: SETTINGS 1:65536, 2:0, 4:6291456, 6:262144 in that order, a connection
/// window of 15 MB (WINDOW_UPDATE 15663105), `m,a,s,p`, and the HEADERS priority of a fetch.
fn http2() -> Http2Options {
    Http2Options::builder()
        .header_table_size(65536)
        .enable_push(false)
        .initial_window_size(6291456)
        .max_header_list_size(262144)
        .initial_connection_window_size(15728640)
        .headers_stream_dependency(StreamDependency::new(StreamId::zero(), 219, true))
        .headers_pseudo_order(
            PseudoOrder::builder().extend([PseudoId::Method, PseudoId::Authority, PseudoId::Scheme, PseudoId::Path]).build(),
        )
        .settings_order(
            SettingsOrder::builder()
                .extend([
                    SettingId::HeaderTableSize,
                    SettingId::EnablePush,
                    SettingId::MaxConcurrentStreams,
                    SettingId::InitialWindowSize,
                    SettingId::MaxFrameSize,
                    SettingId::MaxHeaderListSize,
                    SettingId::EnableConnectProtocol,
                    SettingId::NoRfc7540Priorities,
                ])
                .build(),
        )
        .build()
}

/// The order of a fetch's headers in Chrome: the page's own headers (Authorization, X-…) come
/// after `sec-ch-ua-platform`, the browser's after them. Chrome's real order mixes the page's
/// headers with the client hints in an order that depends on which headers the request has (a
/// hash table in Blink); the requests whose set is known have their captured order ([Order]).
const FETCH_ORDER: &[&str] = &[
    "content-length",
    "sec-ch-ua-full-version-list",
    "sec-ch-ua-platform",
    "authorization",
    "x-super-properties",
    "x-discord-locale",
    "x-discord-timezone",
    "x-debug-options",
    "x-fingerprint",
    "x-captcha-key",
    "x-captcha-rqtoken",
    "x-ig-app-id",
    "x-ig-www-claim",
    "x-ig-d",
    "ig-u-ds-user-id",
    "x-instagram-ajax",
    "x-csrftoken",
    "csrf-token",
    "x-requested-with",
    "x-asbd-id",
    "x-fb-friendly-name",
    "x-fb-lsd",
    "x-ig-max-touch-points",
    "x-restli-protocol-version",
    "x-li-lang",
    "x-li-track",
    "x-li-page-instance",
    "x-li-accept",
    "x-li-query-accept",
    "x-li-query-map",
    "x-li-recipe-accept",
    "x-li-recipe-map",
    "x-li-realtime-session",
    "x-entity-type",
    "x-entity-name",
    "x-entity-length",
    "x-instagram-rupload-params",
    "offset",
    "user-agent",
    "sec-ch-ua",
    "sec-ch-ua-model",
    "content-type",
    "sec-ch-ua-mobile",
    "sec-ch-prefers-color-scheme",
    "sec-ch-ua-platform-version",
    "accept",
    "origin",
    "sec-fetch-site",
    "sec-fetch-mode",
    "sec-fetch-user",
    "sec-fetch-dest",
    "sec-fetch-storage-access",
    "referer",
    "accept-encoding",
    "accept-language",
    "cookie",
    "priority",
];

/// The order of a picture's headers in Chrome 158 (an `<img>`: only the three client hints every
/// request has, its own Accept, no Origin).
const IMAGE_ORDER: &[&str] = &[
    "sec-ch-ua-platform",
    "user-agent",
    "sec-ch-ua",
    "sec-ch-ua-mobile",
    "accept",
    "sec-fetch-site",
    "sec-fetch-mode",
    "sec-fetch-dest",
    "sec-fetch-storage-access",
    "referer",
    "accept-encoding",
    "accept-language",
    "cookie",
    "priority",
];

/// The order of a video's or a sound's headers in Chrome 158 (a `<video>` or `<audio>`: a range
/// from the start, no compression).
const MEDIA_ORDER: &[&str] = &[
    "sec-ch-ua-platform",
    "user-agent",
    "sec-ch-ua",
    "sec-ch-ua-mobile",
    "accept",
    "sec-fetch-site",
    "sec-fetch-mode",
    "sec-fetch-dest",
    "sec-fetch-storage-access",
    "referer",
    "accept-encoding",
    "accept-language",
    "range",
    "cookie",
    "priority",
];

/// What every fetch ends with, in Chrome's order (the network stack adds them after the page's).
const FETCH_TAIL: &[&str] = &[
    "origin",
    "sec-fetch-site",
    "sec-fetch-mode",
    "sec-fetch-dest",
    "sec-fetch-storage-access",
    "referer",
    "accept-encoding",
    "accept-language",
    "cookie",
    "priority",
];

/// The order Chrome 158 gives the headers of one kind of request of a web client, as a local
/// capture of Chrome sending that request's header set from a page showed it (Blink orders a
/// script's headers and the client hints by a hash of their names, so each set has its own).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// discord.com's API (`Authorization` when logged in, the super properties, locale, time zone).
    DiscordApi,
    /// tiktok.com's IM SDK posting protobuf to im-api.
    TikTokIm,
    /// Snapchat web's gRPC-Web calls.
    SnapRpc,
    /// Snapchat web's story calls (protobuf, no gRPC frame).
    SnapStory,
    /// Snapchat web's bearer from the accounts service.
    SnapSso,
    /// instagram.com's REST API (GET and form POST), with the site's client hints.
    InstagramApi,
    /// instagram.com's GraphQL (form POST), with the site's client hints.
    InstagramGraphql,
}

impl Order {
    fn head(self) -> &'static [&'static str] {
        match self {
            Order::DiscordApi => &[
                "content-length", "sec-ch-ua-platform", "authorization", "x-debug-options", "sec-ch-ua", "sec-ch-ua-mobile",
                "x-discord-timezone", "x-super-properties", "x-discord-locale", "user-agent", "content-type", "accept",
            ],
            Order::TikTokIm => &["content-length", "sec-ch-ua-platform", "user-agent", "accept", "sec-ch-ua", "content-type", "sec-ch-ua-mobile"],
            Order::SnapRpc => &[
                "content-length", "sec-ch-ua-platform", "authorization", "x-user-agent", "sec-ch-ua", "sec-ch-ua-mobile",
                "x-snap-client-user-agent", "accept", "content-type", "x-grpc-web", "user-agent",
            ],
            Order::SnapStory => &[
                "content-length", "sec-ch-ua-platform", "authorization", "x-snap-client-user-agent", "sec-ch-ua", "user-agent",
                "sec-ch-ua-mobile", "accept",
            ],
            Order::SnapSso => &["content-length", "sec-ch-ua-platform", "scuid", "sec-ch-ua", "user-agent", "sec-ch-ua-mobile", "accept"],
            Order::InstagramApi => &[
                "content-length", "x-instagram-ajax", "sec-ch-ua-platform", "x-csrftoken", "sec-ch-ua-full-version-list", "sec-ch-ua",
                "x-ig-max-touch-points", "sec-ch-ua-model", "sec-ch-ua-mobile", "x-ig-app-id", "x-asbd-id", "x-requested-with",
                "sec-ch-prefers-color-scheme", "user-agent", "content-type", "sec-ch-ua-platform-version", "accept",
            ],
            Order::InstagramGraphql => &[
                "content-length", "sec-ch-ua-full-version-list", "sec-ch-ua-platform", "x-csrftoken", "sec-ch-ua", "x-ig-max-touch-points",
                "x-fb-friendly-name", "sec-ch-ua-mobile", "x-ig-app-id", "sec-ch-ua-model", "x-asbd-id", "x-fb-lsd",
                "sec-ch-prefers-color-scheme", "user-agent", "content-type", "sec-ch-ua-platform-version", "accept",
            ],
        }
    }

    /// The captured order; a header of the request that the capture did not have (an upload's
    /// `x-entity-*`…) goes before the fetch's tail, as in [FETCH_ORDER], never after it.
    fn names(self) -> Vec<&'static str> {
        let head = self.head();
        let rest = FETCH_ORDER.iter().filter(|n| !head.contains(n) && !FETCH_TAIL.contains(n) && **n != "sec-fetch-user");
        head.iter().chain(rest).chain(FETCH_TAIL).copied().collect()
    }
}

/// Sends a request's headers in the order Chrome gives that kind of request.
pub fn in_order(rb: wreq::RequestBuilder, kind: Order) -> wreq::RequestBuilder {
    rb.orig_headers(order(&kind.names()))
}

/// The order of a page load's headers in Chrome (a navigation).
const NAVIGATION_ORDER: &[&str] = &[
    "sec-ch-ua",
    "sec-ch-ua-mobile",
    "sec-ch-ua-platform",
    "sec-ch-ua-full-version-list",
    "sec-ch-ua-model",
    "sec-ch-ua-platform-version",
    "sec-ch-prefers-color-scheme",
    "upgrade-insecure-requests",
    "user-agent",
    "accept",
    "sec-fetch-site",
    "sec-fetch-mode",
    "sec-fetch-user",
    "sec-fetch-dest",
    "referer",
    "accept-encoding",
    "accept-language",
    "cookie",
    "priority",
];

/// A WebSocket upgrade's headers, in Chrome's order and case (Discord refuses a lower-case
/// "origin").
const WEBSOCKET_ORDER: &[&str] = &[
    "Host",
    "Connection",
    "Pragma",
    "Cache-Control",
    "User-Agent",
    "Upgrade",
    "Origin",
    "Sec-WebSocket-Version",
    "Accept-Encoding",
    "Accept-Language",
    "Cookie",
    "Sec-WebSocket-Key",
];

/// The same with the subprotocols a page asked for (`new WebSocket(url, protocols)`): Chrome
/// sends them last.
const WEBSOCKET_PROTOCOL_ORDER: &[&str] = &[
    "Host",
    "Connection",
    "Pragma",
    "Cache-Control",
    "User-Agent",
    "Upgrade",
    "Origin",
    "Sec-WebSocket-Version",
    "Accept-Encoding",
    "Accept-Language",
    "Cookie",
    "Sec-WebSocket-Key",
    "Sec-WebSocket-Protocol",
];

fn order(names: &[&'static str]) -> OrigHeaderMap {
    let mut o = OrigHeaderMap::with_capacity(names.len());
    for n in names {
        o.insert(*n);
    }
    o
}

/// What Chrome accepts when it loads a page.
pub const NAVIGATE_ACCEPT: &str =
    "text/html,application/xhtml+xml,application/xml;q=0.9,image/jxl,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7";

/// A request that loads a page, as a tab does: Chrome's Accept, fetch metadata and priority,
/// headers in a navigation's order. `site` is the Sec-Fetch-Site ("none" for a page opened
/// by hand, "same-origin", "cross-site").
pub fn navigate(rb: wreq::RequestBuilder, site: &str) -> wreq::RequestBuilder {
    rb.orig_headers(order(NAVIGATION_ORDER))
        .header("upgrade-insecure-requests", "1")
        .header("accept", NAVIGATE_ACCEPT)
        .header("sec-fetch-site", site)
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-user", "?1")
        .header("sec-fetch-dest", "document")
        .header("priority", "u=0, i")
}

/// A multipart body's boundary as Chrome writes it: "----WebKitFormBoundary" and 16 random
/// letters and digits.
pub fn form_boundary() -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut r = [0u8; 16];
    let _ = getrandom::getrandom(&mut r);
    let tail: String = r.iter().map(|b| CHARS[*b as usize % CHARS.len()] as char).collect();
    format!("----WebKitFormBoundary{tail}")
}

/// What Chrome 158 accepts for a picture.
pub const IMAGE_ACCEPT: &str = "image/jxl,image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8";

/// Where a request goes, seen from the page that makes it (`Sec-Fetch-Site`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    SameOrigin,
    SameSite,
    CrossSite,
}

impl Site {
    fn as_str(self) -> &'static str {
        match self {
            Site::SameOrigin => "same-origin",
            Site::SameSite => "same-site",
            Site::CrossSite => "cross-site",
        }
    }

    /// Where `url` is from a page at `page` (both https URLs). A site is the host's last two
    /// labels, which is right for every network's hosts here (instagram.com, fbcdn.net,
    /// discordapp.com, licdn.com, tiktokcdn.com, sc-cdn.net…).
    pub fn of(url: &str, page: &str) -> Site {
        let (Some(a), Some(b)) = (crate::cdn::https_host(url), crate::cdn::https_host(page)) else { return Site::CrossSite };
        if a == b {
            return Site::SameOrigin;
        }
        let site = |h: &str| h.rsplitn(3, '.').take(2).collect::<Vec<_>>().join(".");
        if site(&a) == site(&b) { Site::SameSite } else { Site::CrossSite }
    }
}

/// "https://www.tiktok.com" for "https://www.tiktok.com/messages?x=1".
fn origin_of(page: &str) -> String {
    match page.find("://") {
        Some(i) => {
            let rest = &page[i + 3..];
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            format!("{}://{}", &page[..i], &rest[..end])
        }
        None => page.to_string(),
    }
}

/// The Referer Chrome sends from `page` (its default policy, strict-origin-when-cross-origin,
/// which these sites keep): the whole page address to its own origin, only the origin elsewhere.
fn referer_from(page: &str, site: Site) -> String {
    if site == Site::SameOrigin { page.split('#').next().unwrap_or(page).to_string() } else { format!("{}/", origin_of(page)) }
}

fn put(h: &mut HeaderMap, k: &'static str, v: &str) {
    if let Ok(v) = HeaderValue::from_str(v) {
        h.insert(http::header::HeaderName::from_static(k), v);
    }
}

/// A request a page's script makes (fetch or XMLHttpRequest, with the page's cookies), as
/// Chrome 158 sends it from `page` (the address of the page making it): `Accept: */*` unless
/// the script asks for something else, Origin when the method is not GET/HEAD or the request
/// leaves the page's origin, the fetch metadata of a CORS request (and the storage access a
/// cross-site one carries), the Referer and the priority of a fetch.
pub fn fetch(rb: wreq::RequestBuilder, method: &http::Method, url: &str, page: &str, accept: Option<&str>) -> wreq::RequestBuilder {
    rb.headers(fetch_headers(method, url, page, accept))
}

/// The same for a request the script sends without cookies to another site (an upload to a
/// storage service): no storage access is claimed.
pub fn fetch_without_cookies(rb: wreq::RequestBuilder, method: &http::Method, url: &str, page: &str) -> wreq::RequestBuilder {
    let mut h = fetch_headers(method, url, page, None);
    h.remove("sec-fetch-storage-access");
    rb.headers(h)
}

fn fetch_headers(method: &http::Method, url: &str, page: &str, accept: Option<&str>) -> HeaderMap {
    let site = Site::of(url, page);
    let mut h = HeaderMap::new();
    put(&mut h, "accept", accept.unwrap_or("*/*"));
    if site != Site::SameOrigin || !matches!(*method, http::Method::GET | http::Method::HEAD) {
        put(&mut h, "origin", &origin_of(page));
    }
    put(&mut h, "sec-fetch-site", site.as_str());
    put(&mut h, "sec-fetch-mode", "cors");
    put(&mut h, "sec-fetch-dest", "empty");
    if site == Site::CrossSite {
        put(&mut h, "sec-fetch-storage-access", "active");
    }
    put(&mut h, "referer", &referer_from(page, site));
    put(&mut h, "priority", "u=1, i");
    h
}

/// What a picture, video or sound of a page is: by the file's extension, a picture otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Media {
    Image,
    Video,
    Audio,
}

impl Media {
    pub fn of(url: &str) -> Media {
        let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
        let ext = path.rsplit('/').next().and_then(|f| f.rsplit_once('.')).map(|(_, e)| e.to_string()).unwrap_or_default();
        match ext.as_str() {
            "mp4" | "m4v" | "mov" | "webm" | "m3u8" | "ts" => Media::Video,
            "m4a" | "mp3" | "aac" | "ogg" | "oga" | "opus" | "wav" => Media::Audio,
            _ => Media::Image,
        }
    }
}

/// A picture, video or sound shown in `page`, as Chrome 158 loads it: an `<img>` (its Accept,
/// no-cors, the low priority of an image) or a `<video>`/`<audio>` (a range from the start,
/// uncompressed), headers in Chrome's order. The answer to a video may be 206 (partial
/// content: the whole file from byte 0).
pub fn subresource(rb: wreq::RequestBuilder, url: &str, page: &str, kind: Media) -> wreq::RequestBuilder {
    let (h, o) = subresource_headers(url, page, kind);
    rb.headers(h).orig_headers(o)
}

fn subresource_headers(url: &str, page: &str, kind: Media) -> (HeaderMap, OrigHeaderMap) {
    let site = Site::of(url, page);
    let mut h = HeaderMap::new();
    let (accept, dest) = match kind {
        Media::Image => (IMAGE_ACCEPT, "image"),
        Media::Video => ("*/*", "video"),
        Media::Audio => ("*/*", "audio"),
    };
    put(&mut h, "accept", accept);
    put(&mut h, "sec-fetch-site", site.as_str());
    put(&mut h, "sec-fetch-mode", "no-cors");
    put(&mut h, "sec-fetch-dest", dest);
    if site == Site::CrossSite {
        put(&mut h, "sec-fetch-storage-access", "active");
    }
    put(&mut h, "referer", &referer_from(page, site));
    put(&mut h, "priority", "i");
    if kind == Media::Image {
        (h, order(IMAGE_ORDER))
    } else {
        put(&mut h, "accept-encoding", "identity");
        put(&mut h, "range", "bytes=0-");
        (h, order(MEDIA_ORDER))
    }
}

/// The headers the browser adds to each of its requests.
fn default_headers(b: Browser) -> HeaderMap {
    let mut h = b.headers();
    h.insert(http::header::ACCEPT_ENCODING, HeaderValue::from_static(ACCEPT_ENCODING));
    h
}

fn emulation(b: Browser, websocket: bool) -> wreq::Emulation {
    let mut e = wreq::Emulation::builder().tls_options(tls(websocket));
    if !websocket {
        e = e.http2_options(http2()).headers(default_headers(b)).orig_headers(order(FETCH_ORDER));
    }
    e.build(wreq::Group::new(if websocket { "chrome-ws" } else { "chrome" }))
}

/// An HTTP client that connects as `b`: Chrome's TLS and HTTP/2, its headers on every request.
/// Redirects, cookies and time limits are the caller's.
pub fn client(b: Browser) -> wreq::ClientBuilder {
    // Redirects followed as a browser does (wreq follows none unless told).
    wreq::Client::builder()
        .emulation(emulation(b, false))
        .redirect(wreq::redirect::Policy::default())
        .gzip(true)
        .brotli(true)
        .zstd(true)
        .deflate(true)
}

/// The same for a client handed a User-Agent string: the Chrome it names (today's Chrome on
/// Linux if it names none).
pub fn client_for(user_agent: &str) -> wreq::ClientBuilder {
    client(browser_for(user_agent))
}

/// The Chrome a User-Agent names, today's Chrome on Linux if it names none.
pub fn browser_for(user_agent: &str) -> Browser {
    Browser::from_user_agent(user_agent).unwrap_or(Browser::current(crate::client_id::Platform::Linux))
}

/// The Cookie header a browser would send to `url` from `jar` ("" when none).
pub fn cookie_header(jar: &wreq::cookie::Jar, url: &str) -> String {
    jar.matches(url).map(|c| format!("{}={}", c.name(), c.value())).collect::<Vec<_>>().join("; ")
}

/// A WebSocket over its own TLS connection, upgraded with Chrome's headers.
pub type Ws = tokio_websockets::WebSocketStream<wreq::Upgraded>;

/// Opens a WebSocket to `url` (wss://) as `b` would from a page of `origin`, with the
/// account's cookies when it has any. Within 30 s in all (TCP, TLS, upgrade): a server that
/// takes the connection and then says nothing must not hold a reconnect loop forever.
pub async fn websocket(b: Browser, url: &str, origin: &str, cookies: Option<&str>) -> Result<Ws, String> {
    websocket_with_protocols(b, url, origin, cookies, &[]).await
}

/// `websocket` for a page that names subprotocols. As Chrome, the socket fails when the server
/// does not choose one of them. The values may carry a credential: they never appear in errors.
pub async fn websocket_with_protocols(
    b: Browser,
    url: &str,
    origin: &str,
    cookies: Option<&str>,
    protocols: &[&str],
) -> Result<Ws, String> {
    tokio::time::timeout(Duration::from_secs(30), open_websocket(b, url, origin, cookies, protocols))
        .await
        .map_err(|_| "the server did not answer in time".to_string())?
}

/// The HTTP status of a refused upgrade, from `websocket`'s error.
pub fn refused_status(error: &str) -> Option<u16> {
    error.strip_prefix("the server refused the socket (HTTP ")?.strip_suffix(')')?.parse().ok()
}

async fn open_websocket(b: Browser, url: &str, origin: &str, cookies: Option<&str>, protocols: &[&str]) -> Result<Ws, String> {
    use base64::Engine as _;
    let http_url = if let Some(rest) = url.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = url.strip_prefix("ws://") {
        format!("http://{rest}")
    } else {
        return Err("bad socket address".into());
    };
    let client = wreq::Client::builder()
        .emulation(emulation(b, true))
        .http1_only()
        .redirect(wreq::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let mut key = [0u8; 16];
    getrandom::getrandom(&mut key).map_err(|e| e.to_string())?;
    let key = base64::engine::general_purpose::STANDARD.encode(key);
    let mut rb = client
        .get(&http_url)
        .version(http::Version::HTTP_11)
        .default_headers(false)
        .orig_headers(order(if protocols.is_empty() { WEBSOCKET_ORDER } else { WEBSOCKET_PROTOCOL_ORDER }))
        .header("connection", "Upgrade")
        .header("pragma", "no-cache")
        .header("cache-control", "no-cache")
        .header("user-agent", b.user_agent())
        .header("upgrade", "websocket")
        .header("origin", origin)
        .header("sec-websocket-version", "13")
        .header("accept-encoding", ACCEPT_ENCODING)
        .header("accept-language", crate::client_id::accept_language());
    if let Some(c) = cookies.filter(|c| !c.is_empty()) {
        rb = rb.header("cookie", c);
    }
    rb = rb.header("sec-websocket-key", &key);
    if !protocols.is_empty() {
        let mut v = HeaderValue::from_str(&protocols.join(", ")).map_err(|_| "bad socket protocol".to_string())?;
        v.set_sensitive(true);
        rb = rb.header("sec-websocket-protocol", v);
    }
    // No error below names the request: its subprotocols may carry a credential.
    let resp = rb.send().await.map_err(|e| if protocols.is_empty() { e.to_string() } else { "could not reach the server".to_string() })?;
    if resp.status() != http::StatusCode::SWITCHING_PROTOCOLS {
        return Err(format!("the server refused the socket (HTTP {})", resp.status().as_u16()));
    }
    let accept = resp.headers().get("sec-websocket-accept").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    if accept != accept_key(&key) {
        return Err("the server answered the socket wrongly".into());
    }
    if !protocols.is_empty() {
        let chosen = resp.headers().get("sec-websocket-protocol").and_then(|v| v.to_str().ok()).unwrap_or_default();
        if !protocols.contains(&chosen.trim()) {
            return Err("the server chose no socket protocol".into());
        }
    }
    let io = resp.upgrade().await.map_err(|e| e.to_string())?;
    Ok(tokio_websockets::ClientBuilder::new().take_over(io))
}

/// The Sec-WebSocket-Accept a server must answer for `key` (RFC 6455).
pub(crate) fn accept_key(key: &str) -> String {
    use base64::Engine as _;
    use sha1::Digest as _;
    let mut h = sha1::Sha1::new();
    h.update(key.as_bytes());
    h.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    base64::engine::general_purpose::STANDARD.encode(h.finalize())
}

#[cfg(test)]
fn ordered(names: &[&str], name: &str) -> Option<usize> {
    names.iter().position(|n| n.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client_id::{CHROME_MAJOR, Platform};
    use http::header::HeaderName;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn profile_checked_for_current_chrome() {
        // chrome_major! moved: capture that Chrome (docs/dev/client-identity.md), compare with
        // this file, then set CHECKED_WITH_CHROME.
        assert_eq!(CHECKED_WITH_CHROME, CHROME_MAJOR);
    }

    #[test]
    fn header_orders_are_chrome_s() {
        for list in [FETCH_ORDER, NAVIGATION_ORDER, WEBSOCKET_ORDER] {
            for n in list {
                assert!(HeaderName::from_bytes(n.as_bytes()).is_ok(), "{n}");
            }
        }
        // A fetch: the page's own headers, then the browser's, cookies near the end.
        let f = |n| ordered(FETCH_ORDER, n).unwrap();
        assert!(f("sec-ch-ua-platform") < f("x-csrftoken") && f("x-csrftoken") < f("user-agent"));
        assert!(f("user-agent") < f("sec-ch-ua") && f("sec-ch-ua") < f("accept") && f("referer") < f("cookie") && f("cookie") < f("priority"));
        let n = |x| ordered(NAVIGATION_ORDER, x).unwrap();
        assert!(n("sec-ch-ua") < n("user-agent") && n("user-agent") < n("accept") && n("accept-language") < n("cookie"));
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn clients_build() {
        for p in [Platform::Linux, Platform::Windows] {
            client(Browser::current(p)).timeout(Duration::from_secs(5)).build().expect("client");
        }
    }

    /// A local server reads the upgrade as Chrome writes it: Chrome's order and case.
    #[test]
    fn websocket_upgrade_is_chrome_s() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            let server = tokio::spawn(async move {
                let (mut s, _) = l.accept().await.unwrap();
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    s.read_exact(&mut b).await.unwrap();
                    head.push(b[0]);
                }
                let head = String::from_utf8(head).unwrap();
                let key = head.lines().find_map(|l| l.strip_prefix("Sec-WebSocket-Key: ")).unwrap().to_string();
                let answer = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                    accept_key(&key)
                );
                s.write_all(answer.as_bytes()).await.unwrap();
                head
            });
            let b = Browser::current(Platform::Windows);
            let ws = websocket(b, &format!("ws://127.0.0.1:{port}/gw?v=10"), "https://discord.com", Some("a=1")).await;
            let head = server.await.unwrap();
            assert!(ws.is_ok(), "{:?}", ws.err());
            let names: Vec<&str> = head.lines().skip(1).filter_map(|l| l.split_once(": ").map(|(n, _)| n)).collect();
            assert_eq!(head.lines().next().unwrap(), "GET /gw?v=10 HTTP/1.1");
            assert_eq!(names, WEBSOCKET_ORDER, "{head}");
            assert!(head.contains(&format!("User-Agent: {}\r\n", b.user_agent())));
            assert!(head.contains("Origin: https://discord.com\r\n") && head.contains("Cookie: a=1\r\n"));
        });
    }

    /// With subprotocols (Snapchat's duplex socket: its bearer rides there): sent last, as Chrome
    /// does, and the socket fails when the server chooses none of them, as in Chrome.
    #[test]
    fn websocket_subprotocols_are_sent_last_and_one_must_be_chosen() {
        async fn upgrade(chosen: Option<&'static str>) -> (Result<Ws, String>, String) {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            let server = tokio::spawn(async move {
                let (mut s, _) = l.accept().await.unwrap();
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    s.read_exact(&mut b).await.unwrap();
                    head.push(b[0]);
                }
                let head = String::from_utf8(head).unwrap();
                let key = head.lines().find_map(|l| l.strip_prefix("Sec-WebSocket-Key: ")).unwrap().to_string();
                let protocol = chosen.map(|p| format!("Sec-WebSocket-Protocol: {p}\r\n")).unwrap_or_default();
                let answer = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n{protocol}\r\n",
                    accept_key(&key)
                );
                s.write_all(answer.as_bytes()).await.unwrap();
                head
            });
            let b = Browser::current(Platform::Windows);
            let url = format!("ws://127.0.0.1:{port}/snapchat.gateway.Gateway/WebSocketConnect");
            let ws = websocket_with_protocols(b, &url, "https://www.snapchat.com", None, &["snap-ws-auth", "tok.en-1"]).await;
            (ws, server.await.unwrap())
        }
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let (ws, head) = upgrade(Some("snap-ws-auth")).await;
            assert!(ws.is_ok(), "{:?}", ws.err());
            let names: Vec<&str> = head.lines().skip(1).filter_map(|l| l.split_once(": ").map(|(n, _)| n)).collect();
            let expected: Vec<&str> = WEBSOCKET_PROTOCOL_ORDER.iter().copied().filter(|n| *n != "Cookie").collect();
            assert_eq!(names, expected, "{head}");
            assert!(head.contains("Sec-WebSocket-Protocol: snap-ws-auth, tok.en-1\r\n"));
            let (ws, _) = upgrade(None).await;
            let err = ws.err().expect("no protocol chosen");
            assert_eq!(err, "the server chose no socket protocol");
            assert!(!err.contains("tok.en-1"));
        });
        assert_eq!(refused_status("the server refused the socket (HTTP 401)"), Some(401));
        assert_eq!(refused_status("the server did not answer in time"), None);
    }

    /// The head of the one request a local server receives from `send` (sent to its address).
    fn received<F, Fut>(send: F) -> String
    where
        F: FnOnce(String) -> Fut,
        Fut: std::future::Future<Output = ()>,
    {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
            let server = tokio::spawn(async move {
                let (mut s, _) = l.accept().await.unwrap();
                let mut head = Vec::new();
                let mut b = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    s.read_exact(&mut b).await.unwrap();
                    head.push(b[0]);
                }
                s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n").await.unwrap();
                String::from_utf8(head).unwrap()
            });
            send(addr).await;
            server.await.unwrap()
        })
    }

    /// The header names of a request head, lower case, without those of HTTP/1.1 itself (an
    /// HTTP/2 request has none of them).
    fn names(head: &str) -> Vec<String> {
        head.lines()
            .skip(1)
            .filter_map(|l| l.split_once(": ").map(|(n, _)| n.to_ascii_lowercase()))
            .filter(|n| !matches!(n.as_str(), "host" | "connection" | "content-length"))
            .collect()
    }

    fn value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
        head.lines().find_map(|l| l.split_once(": ").filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v))
    }

    /// Chrome 158's requests as a local capture of that Chrome received them (HTTP/2, a page of
    /// one site loading from another): the same headers, in the same order, with the same values.
    #[test]
    fn subresources_and_fetches_are_chrome_s() {
        let b = Browser::current(Platform::Linux);
        let c = client(b).timeout(Duration::from_secs(5)).build().unwrap();
        let page = "https://www.instagram.com/direct/t/1/";
        // A picture of another site (<img>).
        let head = received(|a| {
            let c = c.clone();
            async move {
                let u = format!("{a}/v/t51/a.jpg");
                subresource(c.get(&u), &u, page, Media::Image).send().await.unwrap();
            }
        });
        let chrome_img = [
            "sec-ch-ua-platform", "user-agent", "sec-ch-ua", "sec-ch-ua-mobile", "accept", "sec-fetch-site", "sec-fetch-mode",
            "sec-fetch-dest", "sec-fetch-storage-access", "referer", "accept-encoding", "accept-language", "priority",
        ];
        assert_eq!(names(&head), chrome_img, "{head}");
        assert_eq!(value(&head, "accept"), Some(IMAGE_ACCEPT));
        assert_eq!(value(&head, "sec-fetch-mode"), Some("no-cors"));
        assert_eq!(value(&head, "sec-fetch-dest"), Some("image"));
        assert_eq!(value(&head, "sec-fetch-site"), Some("cross-site"));
        assert_eq!(value(&head, "referer"), Some("https://www.instagram.com/"));
        assert_eq!(value(&head, "priority"), Some("i"));
        assert_eq!(value(&head, "accept-encoding"), Some(ACCEPT_ENCODING));
        assert_eq!(value(&head, "user-agent").map(str::to_string), Some(b.user_agent()));
        // A video (<video>): a range from the start, uncompressed.
        let head = received(|a| {
            let c = c.clone();
            async move {
                let u = format!("{a}/o1/v/t2/a.mp4?efg=1");
                subresource(c.get(&u), &u, page, Media::of(&u)).send().await.unwrap();
            }
        });
        let mut chrome_video = chrome_img.to_vec();
        chrome_video.insert(12, "range");
        assert_eq!(names(&head), chrome_video, "{head}");
        assert_eq!((value(&head, "accept"), value(&head, "accept-encoding"), value(&head, "range")), (Some("*/*"), Some("identity"), Some("bytes=0-")));
        assert_eq!(value(&head, "sec-fetch-dest"), Some("video"));
        // A cross-site fetch() with the page's cookies (Chrome sends no Origin-less CORS).
        let head = received(|a| {
            let c = c.clone();
            async move {
                let u = format!("{a}/api");
                fetch(c.get(&u), &http::Method::GET, &u, page, None).send().await.unwrap();
            }
        });
        let chrome_fetch = [
            "sec-ch-ua-platform", "user-agent", "sec-ch-ua", "sec-ch-ua-mobile", "accept", "origin", "sec-fetch-site", "sec-fetch-mode",
            "sec-fetch-dest", "sec-fetch-storage-access", "referer", "accept-encoding", "accept-language", "priority",
        ];
        assert_eq!(names(&head), chrome_fetch, "{head}");
        assert_eq!((value(&head, "accept"), value(&head, "origin")), (Some("*/*"), Some("https://www.instagram.com")));
        assert_eq!((value(&head, "sec-fetch-mode"), value(&head, "sec-fetch-dest"), value(&head, "priority")), (Some("cors"), Some("empty"), Some("u=1, i")));
    }

    #[test]
    fn fetch_metadata_follows_the_page() {
        use http::Method;
        let h = |m: &Method, u: &str, p: &str| fetch_headers(m, u, p, None);
        let v = |h: &HeaderMap, k: &str| h.get(k).map(|v| v.to_str().unwrap().to_string());
        // The page's own API, read: no Origin, the whole page as referrer.
        let get = h(&Method::GET, "https://discord.com/api/v9/users/@me", "https://discord.com/channels/@me");
        assert_eq!(v(&get, "origin"), None);
        assert_eq!(v(&get, "sec-fetch-site").as_deref(), Some("same-origin"));
        assert_eq!(v(&get, "referer").as_deref(), Some("https://discord.com/channels/@me"));
        assert_eq!(v(&get, "sec-fetch-storage-access"), None);
        // Written: Origin.
        let post = h(&Method::POST, "https://discord.com/api/v9/channels/1/messages", "https://discord.com/channels/@me");
        assert_eq!(v(&post, "origin").as_deref(), Some("https://discord.com"));
        // Another host of the same site: Origin even for a read, the origin alone as referrer.
        let im = h(&Method::GET, "https://im-api.tiktok.com/v1/message/get_by_user", "https://www.tiktok.com/messages?lang=fr");
        assert_eq!(v(&im, "sec-fetch-site").as_deref(), Some("same-site"));
        assert_eq!(v(&im, "origin").as_deref(), Some("https://www.tiktok.com"));
        assert_eq!(v(&im, "referer").as_deref(), Some("https://www.tiktok.com/"));
        // The script's Accept stays.
        assert_eq!(v(&fetch_headers(&Method::POST, "https://web.snapchat.com/x", "https://www.snapchat.com/web", Some("application/x-protobuf")), "accept").as_deref(), Some("application/x-protobuf"));
        assert_eq!(Site::of("https://scontent-zrh1-1.cdninstagram.com/a.jpg", "https://www.instagram.com/"), Site::CrossSite);
        assert_eq!(Site::of("https://cdn.discordapp.com/a.png", "https://discord.com/channels/@me"), Site::CrossSite);
        assert_eq!(Site::of("https://p16-sign-va.tiktokcdn.com/a.jpeg", "https://www.tiktok.com/messages"), Site::CrossSite);
        assert_eq!(Site::of("https://www.tiktok.com/api/x", "https://www.tiktok.com/messages"), Site::SameOrigin);
        assert_eq!(Media::of("https://x.fbcdn.net/v/a.mp4?x=1.jpg"), Media::Video);
        assert_eq!(Media::of("https://x.fbcdn.net/v/a.jpg?x=1.mp4"), Media::Image);
        assert_eq!(Media::of("https://cdn.discordapp.com/attachments/1/2/voice-message.ogg"), Media::Audio);
        assert_eq!(Media::of("https://cdn.discordapp.com/avatars/1/abc"), Media::Image);
        let b = form_boundary();
        assert!(b.starts_with("----WebKitFormBoundary") && b.len() == 38 && b[22..].bytes().all(|c| c.is_ascii_alphanumeric()), "{b}");
        assert_ne!(b, form_boundary());
        // Every captured order is a header order wreq takes, without repeats, and ends as a fetch does.
        for o in [Order::DiscordApi, Order::TikTokIm, Order::SnapRpc, Order::SnapStory, Order::SnapSso, Order::InstagramApi, Order::InstagramGraphql] {
            let n = o.names();
            assert!(n.iter().all(|x| HeaderName::from_bytes(x.as_bytes()).is_ok()), "{o:?}");
            let mut sorted = n.clone();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), n.len(), "{o:?}");
            assert_eq!(n.last(), Some(&"priority"));
            assert!(ordered(&n, "user-agent") < ordered(&n, "origin") && ordered(&n, "accept-language") < ordered(&n, "cookie"));
        }
    }

    /// Discord's API request goes out in the order Chrome 158 gave that header set.
    #[test]
    fn a_captured_order_is_kept() {
        let b = Browser::current(Platform::Windows);
        let c = client(b).timeout(Duration::from_secs(5)).build().unwrap();
        let head = received(|a| {
            let c = c.clone();
            async move {
                let u = format!("{a}/api/v9/channels/1/messages");
                let rb = in_order(c.post(&u).headers(b.headers()), Order::DiscordApi);
                fetch(rb, &http::Method::POST, &u, "https://discord.com/channels/@me", None)
                    .header("x-super-properties", "e30=")
                    .header("x-discord-locale", "fr")
                    .header("x-discord-timezone", "Europe/Zurich")
                    .header("x-debug-options", "bugReporterEnabled")
                    .header("authorization", "t")
                    .header("content-type", "application/json")
                    .body("{}")
                    .send()
                    .await
                    .unwrap();
            }
        });
        // As Chrome 158 sent this set (local capture), with the cross-site storage access the
        // test's address adds and no content-length (HTTP/1.1's own).
        let chrome = [
            "sec-ch-ua-platform", "authorization", "x-debug-options", "sec-ch-ua", "sec-ch-ua-mobile", "x-discord-timezone",
            "x-super-properties", "x-discord-locale", "user-agent", "content-type", "accept", "origin", "sec-fetch-site",
            "sec-fetch-mode", "sec-fetch-dest", "sec-fetch-storage-access", "referer", "accept-encoding", "accept-language", "priority",
        ];
        assert_eq!(names(&head), chrome, "{head}");
    }

    /// A real WebSocket through Chrome's TLS: Discord's public gateway greets anyone with HELLO
    /// (nothing is sent). Reaches the internet, so only by hand, with `--ignored`.
    #[test]
    #[ignore]
    fn websocket_live() {
        use futures_util::StreamExt as _;
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let b = Browser::current(Platform::Windows);
            let mut ws = websocket(b, "wss://gateway.discord.gg/?v=10&encoding=json", "https://discord.com", None).await.unwrap();
            let m = tokio::time::timeout(Duration::from_secs(10), ws.next()).await.unwrap().unwrap().unwrap();
            let hello = m.as_text().unwrap_or_default().to_string();
            println!("{hello}");
            assert!(hello.contains("heartbeat_interval"));
        });
    }

    /// The networks' public pages load through this client (h2, compressed answers), without
    /// any account. Only by hand, with `--ignored`.
    #[test]
    #[ignore]
    fn web_pages_live() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let c = client(Browser::current(Platform::Linux)).timeout(Duration::from_secs(20)).build().unwrap();
            for url in ["https://www.instagram.com/accounts/login/", "https://www.messenger.com/", "https://discord.com/login", "https://www.linkedin.com/login"] {
                let r = navigate(c.get(url), "none").send().await.unwrap();
                let (status, version) = (r.status(), r.version());
                let html = r.text().await.unwrap();
                println!("{url}: {status} {version:?} {} bytes", html.len());
                assert!(html.contains("<html") || html.contains("<!DOCTYPE") || html.contains("<!doctype"), "{url}");
            }
        });
    }

    /// What tls.peet.ws sees of this client: compare with the same page opened in Chrome
    /// (docs/dev/client-identity.md). Reaches the internet and sends no account data, so it
    /// never runs by itself: `cargo test --lib chrome_net::tests::fingerprint -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn fingerprint() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let b = Browser::current(Platform::Linux);
            let c = client(b).timeout(Duration::from_secs(20)).build().unwrap();
            let v: serde_json::Value = c.get("https://tls.peet.ws/api/all").send().await.unwrap().json().await.unwrap();
            println!("http_version {}", v["http_version"]);
            for k in ["ja3", "ja3_hash", "ja4", "ja4_r", "peetprint_hash"] {
                println!("{k} {}", v["tls"][k]);
            }
            println!("akamai {}", v["http2"]["akamai_fingerprint"]);
            println!("akamai_hash {}", v["http2"]["akamai_fingerprint_hash"]);
            if let Some(frames) = v["http2"]["sent_frames"].as_array() {
                for f in frames {
                    println!("{f}");
                }
            }
        });
    }
}

/// The most a file from a message is read into memory (a peer picks its size).
pub(crate) const MAX_MEDIA: usize = 256 << 20;

/// A response's body, refused once past `max` bytes (announced or read): a link in a message
/// can point at a file of any size, and the whole body is held in memory.
pub(crate) async fn body_capped(resp: wreq::Response, max: usize) -> Result<Vec<u8>, String> {
    if resp.content_length().is_some_and(|n| n > max as u64) {
        return Err("this file is too large to download here".into());
    }
    let mut out = Vec::new();
    let mut body = std::pin::pin!(resp.bytes_stream());
    while let Some(chunk) = futures_util::StreamExt::next(&mut body).await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if out.len() + chunk.len() > max {
            return Err("this file is too large to download here".into());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}
