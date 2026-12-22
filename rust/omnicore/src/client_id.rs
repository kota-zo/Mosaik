//! What Mosaik tells each network about the client it is, in one place.
//!
//! Instagram, Messenger, TikTok, Discord and Snapchat are reached through their web clients,
//! so every request names a browser. Each account keeps one desktop Chrome (`Browser`), saved
//! with the account: the same in the User-Agent, the client hints, the build fields that carry
//! a browser version (Discord's super properties, Snapchat's client name, TikTok's IM
//! envelope) and the login web view. It does not change per request or per restart. Its
//! platform never changes; its Chrome version moves forward (never back) when Mosaik is
//! updated, the way a browser updates itself.
//!
//! The app and build IDs the web clients send (X-IG-App-ID, Messenger's gateway app ID,
//! Discord's build number, TikTok's IM SDK, Snapchat's web version), Telegram's app version and
//! device, Signal's agent and WhatsApp's device name are here too.
//!
//! The phone's language (Engine::set_locale) gives Accept-Language and Discord's locale; the
//! phone's time zone gives Discord's x-discord-timezone.
//!
//! Polling and reconnecting share `Backoff` and `jitter`: no fixed beat, longer waits after
//! errors and rate limits, and the server's Retry-After when it sends one.
//!
//! How the connections of that browser are made (TLS, HTTP/2, header order, WebSockets) is in
//! chrome_net.rs, for Instagram, Messenger, Discord and LinkedIn.
//!
//! Not here, on purpose: request signatures (TikTok's X-Bogus and the like), captcha or
//! challenge answers, and any change of identity to get around a limit or a ban. Refreshing the versions: `chrome_major!` follows the current stable Chrome
//! (`brand_lists_match_chrome` holds the known `sec-ch-ua` lists); the web clients' versions and
//! app IDs set by hand here follow what the official pages send.
use std::collections::HashMap;
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

/// The current stable Chrome major version (Chrome's reduced User-Agent keeps only it).
macro_rules! chrome_major {
    () => {
        "158"
    };
}

pub const CHROME_MAJOR: u32 = {
    // Parsed from the macro so the number exists once.
    let b = chrome_major!().as_bytes();
    let mut n = 0u32;
    let mut i = 0;
    while i < b.len() {
        n = n * 10 + (b[i] - b'0') as u32;
        i += 1;
    }
    n
};

/// "158.0.0.0": the full version Chrome reports once its User-Agent is reduced.
#[cfg(test)]
pub const CHROME_VERSION: &str = concat!(chrome_major!(), ".0.0.0");

/// Today's Chrome on Linux: the login web views of Instagram, Messenger, TikTok and Snapchat.
pub const CHROME_LINUX_UA: &str = concat!(
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/",
    chrome_major!(),
    ".0.0.0 Safari/537.36"
);

/// Today's Chrome on Windows: Discord's (its super properties say Windows 10).
#[cfg(test)]
pub const CHROME_WINDOWS_UA: &str = concat!(
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/",
    chrome_major!(),
    ".0.0.0 Safari/537.36"
);

/// Chrome on an Android phone, as its reduced User-Agent reads ("Android 10; K" for all): a
/// phone's browser, which gets no desktop hints.
#[cfg(test)]
pub const CHROME_ANDROID_UA: &str = concat!(
    "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/",
    chrome_major!(),
    ".0.0.0 Mobile Safari/537.36"
);

// ---- The IDs and versions each network's client sends ----

/// instagram.com's web app (X-IG-App-ID), also the realtime gateway's app ID.
pub const IG_WEB_APP_ID: &str = "936619743392459";
/// instagram.com's X-ASBD-ID.
pub const IG_ASBD_ID: &str = "359341";
/// messenger.com's app ID (the gateway's x-dgw-appid).
pub const MESSENGER_APP_ID: &str = "772021112871879";
/// The same, as the encrypted chats' ClientPayload (fbAppId) writes it.
pub const MESSENGER_APP_ID_NUM: u64 = 772021112871879;
/// Discord's web client build number when discord.com could not be read (dc::build_number
/// reads the current one from the page once a day).
pub const DISCORD_BUILD_FALLBACK: i64 = 684317;
/// TikTok's web IM SDK version and build, in every IM envelope.
pub const TIKTOK_IM_SDK: &str = "1.8.5";
pub const TIKTOK_IM_BUILD: &str = "feffaa1:master";

/// Snapchat's web client version, in the name it gives itself (x-snap-client-user-agent).
pub const SNAPCHAT_WEB_VERSION: &str = "14.33.0";

/// The name WhatsApp's Linked devices list shows. whatsapp-rust reads WhatsApp Web's current
/// version (web.whatsapp.com/sw.js) itself.
pub const WHATSAPP_DEVICE_NAME: &str = "Mosaik";

/// What a new WhatsApp pairing says of this device: the name the Linked devices list shows
/// ("Mosaik", so the user knows it) with the logo of the kind of client it is. Mosaik speaks
/// WhatsApp Web's protocol and its connection already says "web browser"
/// (`ClientPayload.WebInfo`), so it pairs as a web client in Chrome (pairing type 1, as
/// web.whatsapp.com) rather than an unknown kind of device. A device paired before keeps what
/// it was paired with.
pub fn whatsapp_device_props() -> wacore::store::DevicePropsOverride {
    wacore::store::DevicePropsOverride::new()
        .with_os(WHATSAPP_DEVICE_NAME)
        .with_platform_type(whatsapp_rust::waproto::whatsapp::device_props::PlatformType::CHROME)
}

/// WhatsApp Web's connection profile with the phone's language and region, which the web client
/// takes from its browser (the library's default is en/US for everyone).
pub fn whatsapp_profile() -> whatsapp_rust::ClientProfile {
    let mut p = whatsapp_rust::ClientProfile::web();
    let (lang, region) = language_region(&locale());
    p.locale_language = lang;
    if let Some(r) = region {
        p.locale_country = r;
    }
    p
}

/// "fr-CH" → ("fr", Some("CH")); "zh-Hans-CN" → ("zh", Some("CN")); "de" → ("de", None).
pub fn language_region(tag: &str) -> (String, Option<String>) {
    let tag = clean_tag(tag);
    let mut parts = tag.split('-');
    let lang = parts.next().filter(|l| !l.is_empty()).unwrap_or("en").to_string();
    let region = parts.find(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_uppercase())).map(str::to_string);
    (lang, region)
}

/// Signal's X-Signal-Agent: Mosaik says it is Mosaik.
pub const SIGNAL_AGENT: &str = "Mosaik";

static APP_VERSION: RwLock<String> = RwLock::new(String::new());

/// Mosaik's version ("1.0.0-beta.2"), given by the app before the engine opens.
pub fn set_app_version(v: &str) {
    let v: String = v.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')).take(32).collect();
    if let Ok(mut a) = APP_VERSION.write() {
        *a = v;
    }
}

/// Mosaik's version, "1.0" until the app told it.
pub fn app_version() -> String {
    APP_VERSION.read().ok().map(|v| v.clone()).filter(|v| !v.is_empty()).unwrap_or_else(|| "1.0".into())
}

/// Signal's User-Agent: "Mosaik/1.0.0-beta.2 (Android)", the system it runs on.
pub fn signal_user_agent() -> String {
    format!("Mosaik/{} ({})", app_version(), system_name())
}

/// The system Mosaik runs on, as a User-Agent names it.
pub fn system_name() -> &'static str {
    if cfg!(target_os = "android") {
        "Android"
    } else if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    }
}

/// Snapchat web's own name for itself, with the browser it runs in.
pub fn snapchat_client_ua(b: Browser) -> String {
    format!("SnapchatWeb/{SNAPCHAT_WEB_VERSION} PROD ({} 0.0.0; chrome {})", b.platform.name(), b.version())
}

// ---- The browser ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Windows,
}

impl Platform {
    /// How it is saved, and how TikTok's envelope and Snapchat's client name write it.
    pub fn name(self) -> &'static str {
        match self {
            Platform::Linux => "linux",
            Platform::Windows => "windows",
        }
    }

    fn from_name(s: &str) -> Option<Self> {
        match s {
            "linux" => Some(Platform::Linux),
            "windows" => Some(Platform::Windows),
            _ => None,
        }
    }

    /// The User-Agent's system part.
    fn ua_system(self) -> &'static str {
        match self {
            Platform::Linux => "X11; Linux x86_64",
            Platform::Windows => "Windows NT 10.0; Win64; x64",
        }
    }

    /// The `sec-ch-ua-platform` value, quotes included.
    pub fn ch_platform(self) -> &'static str {
        match self {
            Platform::Linux => "\"Linux\"",
            Platform::Windows => "\"Windows\"",
        }
    }

    /// What `navigator.platform` says.
    pub fn navigator_platform(self) -> &'static str {
        match self {
            Platform::Linux => "Linux x86_64",
            Platform::Windows => "Win32",
        }
    }

    /// The system's name and version as Discord's super properties write them.
    pub fn discord_os(self) -> (&'static str, &'static str) {
        match self {
            Platform::Linux => ("Linux", ""),
            Platform::Windows => ("Windows", "10"),
        }
    }
}

/// One desktop Chrome: everything an account's requests say about the browser follows from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Browser {
    pub platform: Platform,
    pub major: u32,
}

impl Browser {
    /// Today's Chrome on that platform.
    pub const fn current(platform: Platform) -> Self {
        Self { platform, major: CHROME_MAJOR }
    }

    /// "158.0.0.0".
    pub fn version(self) -> String {
        format!("{}.0.0.0", self.major)
    }

    pub fn user_agent(self) -> String {
        format!(
            "Mozilla/5.0 ({}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{}.0.0.0 Safari/537.36",
            self.platform.ua_system(),
            self.major
        )
    }

    /// The client hints Chrome sends to every https request of a desktop browser, in its order.
    pub fn client_hints(self) -> [(&'static str, String); 3] {
        [
            ("sec-ch-ua", sec_ch_ua(self.major)),
            ("sec-ch-ua-mobile", "?0".to_string()),
            ("sec-ch-ua-platform", self.platform.ch_platform().to_string()),
        ]
    }

    /// The hints a site asks for with Accept-CH, as Chrome sends them to it once asked
    /// (instagram.com asks): the three of every request, the full version list, the model,
    /// the system's version and the colour scheme.
    pub fn site_hint_headers(self) -> HeaderMap {
        let mut h = self.hint_headers();
        let mut add = |k: &'static str, v: String| {
            if let Ok(v) = HeaderValue::from_str(&v) {
                h.insert(HeaderName::from_static(k), v);
            }
        };
        if let Some(full) = sec_ch_ua_full(self.major) {
            add("sec-ch-ua-full-version-list", full);
        }
        add("sec-ch-ua-model", "\"\"".into());
        add("sec-ch-ua-platform-version", match self.platform {
            Platform::Linux => "\"\"".into(),
            Platform::Windows => "\"10.0.0\"".into(),
        });
        add("sec-ch-prefers-color-scheme", "light".into());
        h
    }

    pub fn hint_headers(self) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in self.client_hints() {
            if let Ok(v) = HeaderValue::from_str(&v) {
                h.insert(HeaderName::from_static(k), v);
            }
        }
        h
    }

    /// What the browser adds to every request it makes: client hints, User-Agent and
    /// Accept-Language (Chrome's order).
    pub fn headers(self) -> HeaderMap {
        let mut h = self.hint_headers();
        if let Ok(v) = HeaderValue::from_str(&self.user_agent()) {
            h.insert(reqwest::header::USER_AGENT, v);
        }
        if let Ok(v) = HeaderValue::from_str(&accept_language()) {
            h.insert(reqwest::header::ACCEPT_LANGUAGE, v);
        }
        h
    }

    /// How it is saved with the account: "linux/158".
    pub fn encode(self) -> String {
        format!("{}/{}", self.platform.name(), self.major)
    }

    pub fn decode(s: &str) -> Option<Self> {
        let (p, m) = s.trim().split_once('/')?;
        let major: u32 = m.parse().ok()?;
        (100..1000).contains(&major).then_some(Self { platform: Platform::from_name(p)?, major })
    }

    /// The desktop Chrome a User-Agent names, if it names one.
    pub fn from_user_agent(ua: &str) -> Option<Self> {
        let platform = if ua.contains("(X11; Linux x86_64)") {
            Platform::Linux
        } else if ua.contains("(Windows NT 10.0; Win64; x64)") {
            Platform::Windows
        } else {
            return None;
        };
        if ua.contains("Mobile") || ua.contains(" Edg/") || ua.contains(" OPR/") {
            return None;
        }
        let v = ua.split("Chrome/").nth(1)?;
        let major: u32 = v.split('.').next()?.parse().ok()?;
        Some(Self { platform, major })
    }

    /// The browser an account keeps from what was saved: its platform (a new account gets the
    /// network's), its Chrome moved forward to Mosaik's and never back.
    pub fn settle(saved: Option<&str>, platform: Platform) -> Self {
        match saved.and_then(Self::decode) {
            Some(b) => Self { platform: b.platform, major: b.major.max(CHROME_MAJOR) },
            None => Self::current(platform),
        }
    }
}

/// [crate::browser_profile]: what a web view and a video player must send for the desktop
/// Chrome `ua` names (client hints, a video's headers), as JSON; "" for any other User-Agent.
pub fn browser_profile(ua: &str) -> String {
    let Some(b) = Browser::from_user_agent(ua) else { return String::new() };
    let full = CHROME_FULL.iter().find(|(m, _)| *m == b.major).map(|(_, f)| f.to_string()).unwrap_or_else(|| b.version());
    let brands: Vec<serde_json::Value> = brands(b.major)
        .into_iter()
        .map(|(brand, major)| {
            let f = if brand.starts_with("Not") { format!("{major}.0.0.0") } else { full.clone() };
            serde_json::json!({ "brand": brand, "major": major, "full": f })
        })
        .collect();
    let mut video = serde_json::Map::new();
    for (k, v) in b.client_hints() {
        video.insert(k.into(), v.into());
    }
    video.insert("User-Agent".into(), b.user_agent().into());
    video.insert("Accept".into(), "*/*".into());
    video.insert("Sec-Fetch-Mode".into(), "no-cors".into());
    video.insert("Sec-Fetch-Dest".into(), "video".into());
    video.insert("Accept-Language".into(), accept_language().into());
    serde_json::json!({
        "user_agent": b.user_agent(),
        "brands": brands,
        "full_version": full,
        "platform": b.platform.ch_platform().trim_matches('"'),
        "platform_version": match b.platform { Platform::Linux => "", Platform::Windows => "10.0.0" },
        "architecture": "x86",
        "bitness": 64,
        "model": "",
        "mobile": false,
        "video_headers": video,
    })
    .to_string()
}

/// The client hints that go with a User-Agent: Chrome's for a desktop Chrome, none otherwise
/// (requests that are handed a User-Agent string stay consistent with it).
pub fn hints_for(ua: &str) -> HeaderMap {
    Browser::from_user_agent(ua).map(Browser::hint_headers).unwrap_or_default()
}

/// [Browser::site_hint_headers] for a User-Agent of ours (none for another).
pub fn site_hints_for(ua: &str) -> HeaderMap {
    Browser::from_user_agent(ua).map(Browser::site_hint_headers).unwrap_or_default()
}

/// Chrome's `sec-ch-ua` brand list for a major version. Chrome adds a made-up brand and
/// orders the three brands from the major version, so a given version always sends the
/// same list.
pub fn sec_ch_ua(major: u32) -> String {
    brands(major).iter().map(|(b, v)| format!("\"{b}\";v=\"{v}\"")).collect::<Vec<_>>().join(", ")
}

/// When each Chrome major reached the stable channel (chromiumdash.appspot.com's schedule), as
/// (major, year, month, day). Since Chrome 153 (September 2026) a new major ships every two
/// weeks, with a longer gap over the new year; past the table the next ones are counted two
/// weeks apart. Only the tests read it (`chrome_is_current`): a build made long after the
/// pinned Chrome was replaced fails there instead of shipping an outdated browser.
#[cfg_attr(not(test), allow(dead_code))]
const CHROME_STABLE: &[(u32, i32, u32, u32)] = &[
    (150, 2026, 6, 30),
    (151, 2026, 7, 28),
    (152, 2026, 8, 25),
    (153, 2026, 9, 8),
    (154, 2026, 9, 22),
    (155, 2026, 10, 6),
    (156, 2026, 10, 20),
    (157, 2026, 11, 3),
    (158, 2026, 11, 17),
    (159, 2026, 12, 8),
    (160, 2027, 1, 5),
    (161, 2027, 1, 19),
    (162, 2027, 2, 2),
];

/// Days since 1970-01-01 of a date (proleptic Gregorian).
#[cfg_attr(not(test), allow(dead_code))]
const fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// The newest Chrome major on the stable channel on a day (days since 1970).
#[cfg_attr(not(test), allow(dead_code))]
fn stable_major_on(day: i64) -> u32 {
    let mut major = 0;
    for &(m, y, mo, d) in CHROME_STABLE {
        if days_from_civil(y, mo, d) <= day {
            major = m;
        }
    }
    let &(last, y, mo, d) = CHROME_STABLE.last().expect("schedule");
    let last_day = days_from_civil(y, mo, d);
    if day > last_day {
        major = last + ((day - last_day) / 14) as u32;
    }
    major
}

/// Chrome's full stable versions, by major: what `sec-ch-ua-full-version-list` names. A major
/// without one here sends no full list (a made-up build would stand out more than none);
/// refreshed with `chrome_major!`.
const CHROME_FULL: &[(u32, &str)] = &[(158, "158.0.8127.107")];

/// `sec-ch-ua-full-version-list`: the brands of [sec_ch_ua] with full versions.
pub fn sec_ch_ua_full(major: u32) -> Option<String> {
    let full = CHROME_FULL.iter().find(|(m, _)| *m == major)?.1;
    Some(
        brands(major)
            .iter()
            .map(|(b, v)| if b.starts_with("Not") { format!("\"{b}\";v=\"{v}.0.0.0\"") } else { format!("\"{b}\";v=\"{full}\"") })
            .collect::<Vec<_>>()
            .join(", "),
    )
}

/// Chrome's three brands for a major version, in its order (brand, major).
fn brands(major: u32) -> Vec<(String, String)> {
    const CHARS: [char; 11] = [' ', '(', ':', '-', '.', '/', ')', ';', '=', '?', '_'];
    const VERSIONS: [&str; 3] = ["8", "99", "24"];
    const ORDERS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
    let seed = major as usize;
    let grease = format!("Not{}A{}Brand", CHARS[seed % CHARS.len()], CHARS[(seed + 1) % CHARS.len()]);
    let brands = [
        (grease, VERSIONS[seed % VERSIONS.len()].to_string()),
        ("Chromium".to_string(), major.to_string()),
        ("Google Chrome".to_string(), major.to_string()),
    ];
    let order = ORDERS[seed % ORDERS.len()];
    let mut out: [Option<&(String, String)>; 3] = [None; 3];
    for (i, b) in brands.iter().enumerate() {
        out[order[i]] = Some(b);
    }
    out.iter().flatten().map(|b| (*b).clone()).collect()
}

/// The platform each network's web client is used on (Discord's sessions were made on
/// Windows, the others on Linux).
pub fn network_platform(network: &str) -> Platform {
    match network {
        "discord" => Platform::Windows,
        _ => Platform::Linux,
    }
}

/// The browser the app's web views open a network's pages as: its (first) account's once
/// the engine has read it, else a new account's.
pub fn web_user_agent(network: &str) -> String {
    let key = match network {
        "instagram" => "ig.browser",
        "discord" => "dc.browser",
        "tiktok" => "tt.browser",
        "messenger" => "msgr.browser",
        "snapchat" => "snap.browser",
        "linkedin" => "li.browser",
        "slack" => "slack.browser",
        _ => "",
    };
    known_browser(key, network_platform(network)).user_agent()
}

/// The browser kept under `key` once `account_browser` has read it, else a new account's.
pub fn known_browser(key: &str, platform: Platform) -> Browser {
    let cache = ACCOUNTS.lock().unwrap_or_else(|e| e.into_inner());
    cache.as_ref().and_then(|c| c.get(key).copied()).unwrap_or_else(|| Browser::current(platform))
}

static ACCOUNTS: Mutex<Option<HashMap<String, Browser>>> = Mutex::new(None);

/// The browser of one account, saved in its settings under `key` ("ig#2.browser"): made on
/// first use with the network's platform, then the same at every start; moved forward when
/// Mosaik's Chrome is newer.
/// The browser of an account as `account_browser` gives it, without saving anything: for the
/// HTTP clients made when an account's slot opens, before it may even be connected.
pub fn peek_browser(inbox: &crate::inbox::Inbox, key: &str, platform: Platform) -> Browser {
    if let Some(b) = ACCOUNTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|c| c.get(key).copied()) {
        return b;
    }
    Browser::settle(inbox.setting(key).as_deref(), platform)
}

pub fn account_browser(inbox: &crate::inbox::Inbox, key: &str, platform: Platform) -> Browser {
    let mut cache = ACCOUNTS.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(b) = cache.get(key) {
        return *b;
    }
    let saved = inbox.setting(key);
    let b = Browser::settle(saved.as_deref(), platform);
    if saved.as_deref() != Some(b.encode().as_str()) {
        inbox.set_setting(key, &b.encode());
    }
    cache.insert(key.to_string(), b);
    b
}

// ---- The phone's language and time zone ----

static LOCALES: RwLock<Vec<String>> = RwLock::new(Vec::new());

/// The phone's languages, BCP 47, the app's first ("fr-CH", or "fr-CH,de-CH,en-US" with the
/// phone's other languages); Engine::set_locale and the engine's start call it.
pub fn set_locale(tags: &str) {
    let mut list: Vec<String> = Vec::new();
    for t in tags.split(',').map(clean_tag).filter(|t| !t.is_empty()).take(8) {
        if !list.contains(&t) {
            list.push(t);
        }
    }
    if let Ok(mut l) = LOCALES.write() {
        *l = list;
    }
}

/// The phone's languages, in its order ("en-US" alone until the app told them).
pub fn languages() -> Vec<String> {
    LOCALES.read().ok().map(|l| l.clone()).filter(|l| !l.is_empty()).unwrap_or_else(|| vec!["en-US".into()])
}

/// The phone's (the app's) language, "en-US" until the app told it.
pub fn locale() -> String {
    languages().into_iter().next().unwrap_or_else(|| "en-US".into())
}

/// The phone's language without its region ("fr").
pub fn language() -> String {
    locale().split('-').next().unwrap_or("en").to_string()
}

fn clean_tag(tag: &str) -> String {
    // "fr_CH" (Java) and "fr-CH" (BCP 47) alike; only letters, digits and dashes.
    let t: String = tag.trim().replace('_', "-").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    let mut parts = t.split('-').filter(|p| !p.is_empty());
    let Some(lang) = parts.next() else { return String::new() };
    let mut out = lang.to_ascii_lowercase();
    // Language and region only, as browsers send it ("zh-Hans-CN" keeps its script).
    for p in parts.take(2) {
        out.push('-');
        if p.len() == 2 {
            out.push_str(&p.to_ascii_uppercase())
        } else if p.len() == 4 {
            let mut c = p.chars();
            out.extend(c.next().map(|c| c.to_ascii_uppercase()));
            out.push_str(&c.as_str().to_ascii_lowercase());
        } else {
            out.push_str(p);
        }
    }
    out
}

/// Accept-Language as Chrome sends it for the phone's languages.
pub fn accept_language() -> String {
    accept_language_for(&languages().join(","))
}

/// Chrome's Accept-Language for a list of languages ("fr-CH,de-CH"): Chrome's own default list
/// for a language ends with English ("fr-FR,fr,en-US,en"), so en-US is added when the list has
/// none; each run of tags of one language is followed by that bare language; then the q-values
/// Chrome writes, down by 0.1 each ("fr-CH,fr;q=0.9,en-US;q=0.8,en;q=0.7").
pub fn accept_language_for(list: &str) -> String {
    let mut tags: Vec<String> = Vec::new();
    for t in list.split(',').map(clean_tag).filter(|t| !t.is_empty()) {
        if !tags.contains(&t) {
            tags.push(t);
        }
    }
    if !tags.iter().any(|t| t == "en-US") {
        tags.push("en-US".into());
    }
    let base = |t: &str| t.split('-').next().unwrap_or(t).to_string();
    let mut out: Vec<String> = Vec::new();
    let add = |t: String, out: &mut Vec<String>| {
        if !out.contains(&t) {
            out.push(t);
        }
    };
    let mut i = 0;
    while i < tags.len() {
        let b = base(&tags[i]);
        while i < tags.len() && base(&tags[i]) == b {
            add(tags[i].clone(), &mut out);
            i += 1;
        }
        add(b, &mut out);
    }
    let mut q = 10;
    out.iter()
        .map(|t| {
            let s = if q == 10 { t.clone() } else { format!("{t};q=0.{q}") };
            q = (q - 1).max(1);
            s
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The phone's language as Meta's pages write it ("fr_CH").
pub fn meta_locale() -> String {
    let tag = locale();
    let mut parts = tag.split('-');
    let lang = parts.next().unwrap_or("en");
    match parts.find(|p| p.len() == 2) {
        Some(region) => format!("{lang}_{region}"),
        None => format!("{lang}_{}", lang.to_ascii_uppercase()),
    }
}

/// Discord's locale for the phone's language (the web client picks it from the browser's).
pub fn discord_locale() -> String {
    discord_locale_for(&locale())
}

pub fn discord_locale_for(tag: &str) -> String {
    let tag = clean_tag(tag);
    let mut parts = tag.split('-');
    let lang = parts.next().unwrap_or("en");
    let script = parts.clone().find(|p| p.len() == 4).unwrap_or("");
    let region = parts.find(|p| p.len() == 2).unwrap_or("");
    match lang {
        // The script says it when given, whatever the region.
        "zh" if script == "Hant" => "zh-TW".into(),
        "zh" if script == "Hans" => "zh-CN".into(),
        "en" if region == "GB" => "en-GB".into(),
        "es" if region == "ES" => "es-ES".into(),
        "es" => "es-419".into(),
        "pt" => "pt-BR".into(),
        "sv" => "sv-SE".into(),
        "nb" | "nn" | "no" => "no".into(),
        "zh" if matches!(region, "TW" | "HK" | "MO") => "zh-TW".into(),
        "zh" => "zh-CN".into(),
        "id" | "da" | "de" | "fr" | "hr" | "it" | "lt" | "hu" | "nl" | "pl" | "ro" | "fi" | "vi" | "tr" | "cs" | "el" | "bg"
        | "ru" | "uk" | "hi" | "th" | "ja" | "ko" => lang.into(),
        _ => "en-US".into(),
    }
}

/// The phone's time zone ("Europe/Zurich"), UTC when it cannot be read.
pub fn time_zone() -> String {
    iana_time_zone::get_timezone().ok().filter(|z| z.contains('/') || z == "UTC").unwrap_or_else(|| "UTC".into())
}

// ---- Telegram ----

/// Telegram's initConnection for this phone: Mosaik's own API ID (it is not a web client) and
/// version, the phone's real model and Android version (what the account's session list
/// shows) and its language.
pub fn telegram_params() -> grammers_mtsender::ConnectionParams {
    let lang = language();
    let mut p = grammers_mtsender::ConnectionParams {
        system_lang_code: lang.clone(),
        lang_code: lang,
        app_version: app_version(),
        ..Default::default()
    };
    if let Some((model, system)) = phone() {
        p.device_model = model;
        p.system_version = system;
    }
    p
}

/// The phone's maker and model ("samsung SM-S921B") and Android version ("Android 14").
#[cfg(target_os = "android")]
fn phone() -> Option<(String, String)> {
    let props = android_system_properties::AndroidSystemProperties::new();
    let model = props.get("ro.product.model").filter(|m| !m.is_empty())?;
    let maker = props.get("ro.product.manufacturer").unwrap_or_default();
    let model = if maker.is_empty() || model.to_ascii_lowercase().starts_with(&maker.to_ascii_lowercase()) {
        model
    } else {
        format!("{maker} {model}")
    };
    let release = props.get("ro.build.version.release").unwrap_or_default();
    Some((model, if release.is_empty() { "Android".into() } else { format!("Android {release}") }))
}

#[cfg(not(target_os = "android"))]
fn phone() -> Option<(String, String)> {
    None
}

// ---- Cadence ----

fn random_unit() -> f64 {
    let mut b = [0u8; 4];
    if getrandom::getrandom(&mut b).is_err() {
        return 0.5;
    }
    u32::from_le_bytes(b) as f64 / u32::MAX as f64
}

/// At most the first [max] bytes of [s], cut back to a character boundary (slicing a page
/// at a fixed byte count would panic inside a multi-byte character).
pub(crate) fn head(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// `d` give or take `spread` (0.2 = ±20 %), so loops do not beat on a fixed period.
pub fn jitter(d: Duration, spread: f64) -> Duration {
    let f = 1.0 + spread.clamp(0.0, 1.0) * (2.0 * random_unit() - 1.0);
    d.mul_f64(f.max(0.0))
}

/// The shortest wait after a rate limit (HTTP 429) without a Retry-After.
pub const RATE_LIMIT_WAIT: Duration = Duration::from_secs(60);

/// Whether an error says the server is limiting the rate (HTTP 429, "rate limit").
pub fn is_rate_limit(error: &str) -> bool {
    let e = error.to_ascii_lowercase();
    e.contains("429") || e.contains("too many requests") || e.contains("rate limit") || e.contains("rate-limit") || e.contains("please wait a few minutes")
}

/// Exponential backoff with jitter: `fail` gives the next wait (doubling up to `max`, or the
/// server's Retry-After when longer), `ok` starts over.
#[derive(Clone, Debug)]
pub struct Backoff {
    base: Duration,
    max: Duration,
    cur: Duration,
}

impl Backoff {
    pub fn new(base: Duration, max: Duration) -> Self {
        let max = max.max(base);
        Self { base, max, cur: base }
    }

    pub fn ok(&mut self) {
        self.cur = self.base;
    }

    /// The wait after one more failure.
    pub fn fail(&mut self) -> Duration {
        self.fail_after(None)
    }

    /// The wait after one more failure, at least what the server asked for.
    pub fn fail_after(&mut self, retry_after: Option<Duration>) -> Duration {
        let asked = retry_after.unwrap_or_default();
        let wait = jitter(self.cur, 0.25).min(self.max).max(asked);
        self.cur = (self.cur * 2).min(self.max);
        wait
    }

    /// The wait after a failed request with this error: a rate limit waits at least
    /// `RATE_LIMIT_WAIT` and goes straight to the longer waits.
    pub fn fail_for(&mut self, error: &str) -> Duration {
        if is_rate_limit(error) {
            self.cur = (self.cur * 4).min(self.max);
            return self.fail_after(Some(RATE_LIMIT_WAIT.min(self.max.max(self.base))));
        }
        self.fail()
    }

    /// Whether the waits already reached the ceiling.
    #[cfg(test)]
    pub fn at_max(&self) -> bool {
        self.cur >= self.max
    }
}

/// A Retry-After header in seconds (dates are rare on these services and read as absent).
pub fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let v = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim();
    let secs: f64 = v.parse().ok()?;
    (secs.is_finite() && secs >= 0.0).then(|| Duration::from_secs_f64(secs.min(3600.0)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_head_never_cuts_a_character() {
        let s = format!("{}é", "a".repeat(3999));
        assert_eq!(super::head(&s, 4000), "a".repeat(3999));
        assert_eq!(super::head("abc", 4000), "abc");
        assert_eq!(super::head("", 10), "");
    }

    use super::*;

    fn hint(h: &HeaderMap, k: &str) -> String {
        h.get(k).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default()
    }

    #[test]
    fn user_agent_and_client_hints_agree() {
        assert_eq!(CHROME_VERSION, format!("{CHROME_MAJOR}.0.0.0"));
        for p in [Platform::Linux, Platform::Windows] {
            for major in [120, 142, CHROME_MAJOR, 175] {
                let b = Browser { platform: p, major };
                let h = b.headers();
                let ua = hint(&h, "user-agent");
                assert!(ua.starts_with("Mozilla/5.0 (") && ua.ends_with(&format!("Chrome/{major}.0.0.0 Safari/537.36")), "{ua}");
                // The User-Agent names the browser the hints name, and back.
                assert_eq!(Browser::from_user_agent(&ua), Some(b));
                let brands = hint(&h, "sec-ch-ua");
                assert!(brands.contains(&format!("\"Google Chrome\";v=\"{major}\"")), "{brands}");
                assert!(brands.contains(&format!("\"Chromium\";v=\"{major}\"")), "{brands}");
                assert_eq!(hint(&h, "sec-ch-ua-mobile"), "?0");
                assert_eq!(hint(&h, "sec-ch-ua-platform"), p.ch_platform());
                assert_eq!(hints_for(&ua), b.hint_headers());
                assert!(!hint(&h, "accept-language").is_empty());
            }
        }
        assert!(ua_is(CHROME_LINUX_UA, Platform::Linux) && ua_is(CHROME_WINDOWS_UA, Platform::Windows));
        assert_eq!(Browser::current(Platform::Linux).user_agent(), CHROME_LINUX_UA);
        assert_eq!(Browser::current(Platform::Windows).user_agent(), CHROME_WINDOWS_UA);
        assert_eq!(web_user_agent("tiktok"), CHROME_LINUX_UA);
        assert_eq!(web_user_agent("discord"), CHROME_WINDOWS_UA);
        assert!(CHROME_ANDROID_UA.contains(&format!("Chrome/{CHROME_MAJOR}.0.0.0 Mobile")));
        // A phone's browser, or anything not a desktop Chrome, gets no desktop hints.
        assert!(hints_for(CHROME_ANDROID_UA).is_empty());
        assert!(hints_for("Instagram 385.0 Android").is_empty());
        assert_eq!(MESSENGER_APP_ID.parse::<u64>().ok(), Some(MESSENGER_APP_ID_NUM));
        let snap = snapchat_client_ua(Browser::current(Platform::Linux));
        assert_eq!(snap, format!("SnapchatWeb/{SNAPCHAT_WEB_VERSION} PROD (linux 0.0.0; chrome {CHROME_VERSION})"));
    }

    fn ua_is(ua: &str, p: Platform) -> bool {
        Browser::from_user_agent(ua) == Some(Browser::current(p))
    }

    #[test]
    fn brand_lists_match_chrome() {
        // As those Chrome versions sent them (158: a lab capture of Chrome on Linux).
        assert_eq!(sec_ch_ua(120), "\"Not_A Brand\";v=\"8\", \"Chromium\";v=\"120\", \"Google Chrome\";v=\"120\"");
        assert_eq!(sec_ch_ua(124), "\"Chromium\";v=\"124\", \"Google Chrome\";v=\"124\", \"Not-A.Brand\";v=\"99\"");
        assert_eq!(sec_ch_ua(131), "\"Google Chrome\";v=\"131\", \"Chromium\";v=\"131\", \"Not_A Brand\";v=\"24\"");
        assert_eq!(sec_ch_ua(142), "\"Chromium\";v=\"142\", \"Google Chrome\";v=\"142\", \"Not_A Brand\";v=\"99\"");
        assert_eq!(sec_ch_ua(158), "\"Chromium\";v=\"158\", \"Not.A/Brand\";v=\"24\", \"Google Chrome\";v=\"158\"");
        // As Chrome 158.0.8127.107 on Linux sent it to instagram.com.
        assert_eq!(
            sec_ch_ua_full(158).as_deref(),
            Some("\"Chromium\";v=\"158.0.8127.107\", \"Not.A/Brand\";v=\"24.0.0.0\", \"Google Chrome\";v=\"158.0.8127.107\"")
        );
        assert_eq!(sec_ch_ua_full(157), None);
        assert_eq!(sec_ch_ua(CHROME_MAJOR), sec_ch_ua(CHROME_MAJOR));
    }

    /// A build made long after the pinned Chrome was replaced fails here, so a release never
    /// names a browser most people left weeks ago (nor one that does not exist yet). Chrome now
    /// ships a major every two weeks and rolls it out over about a week: one behind is common,
    /// two behind is stale. Update `chrome_major!` (and `CHROME_FULL`, the brand-list test and
    /// chrome_net's `CHECKED_WITH_CHROME` after a capture), or `CHROME_STABLE` if Google moved
    /// its dates.
    #[test]
    fn chrome_is_current() {
        let today = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() / 86400) as i64;
        // What most desktop Chromes run: the newest major out for a week.
        let widespread = stable_major_on(today - 7);
        assert!(
            CHROME_MAJOR + 1 >= widespread,
            "Chrome {CHROME_MAJOR} is out of date: Chrome {widespread} is the stable most people run now. Update chrome_major! in client_id.rs."
        );
        // Not ahead of Chrome itself (the next major may be pinned in its last beta week).
        let shipped = stable_major_on(today + 7);
        assert!(CHROME_MAJOR <= shipped, "Chrome {CHROME_MAJOR} is not out yet (stable is {shipped}).");
        // The schedule itself.
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2026, 12, 7) - days_from_civil(2026, 11, 17), 20);
        assert_eq!(stable_major_on(days_from_civil(2026, 11, 16)), 157);
        assert_eq!(stable_major_on(days_from_civil(2026, 11, 17)), 158);
        assert_eq!(stable_major_on(days_from_civil(2026, 12, 7)), 158);
        assert_eq!(stable_major_on(days_from_civil(2026, 12, 8)), 159);
        // Past the table: two weeks a major.
        assert_eq!(stable_major_on(days_from_civil(2027, 2, 16)), 163);
        assert!(CHROME_STABLE.windows(2).all(|w| w[1].0 == w[0].0 + 1));
        assert!(CHROME_FULL.iter().any(|(m, _)| *m == CHROME_MAJOR), "add Chrome {CHROME_MAJOR}'s full version to CHROME_FULL");
    }

    #[test]
    fn the_web_view_gets_the_same_browser() {
        let b = Browser::current(Platform::Linux);
        let v: serde_json::Value = serde_json::from_str(&browser_profile(&b.user_agent())).unwrap();
        assert_eq!(v["user_agent"], b.user_agent());
        assert_eq!((v["platform"].as_str(), v["mobile"].as_bool(), v["bitness"].as_i64()), (Some("Linux"), Some(false), Some(64)));
        // The same brands, in the same order, as the engine's sec-ch-ua.
        let list: Vec<String> = v["brands"].as_array().unwrap().iter().map(|x| format!("\"{}\";v=\"{}\"", x["brand"].as_str().unwrap(), x["major"].as_str().unwrap())).collect();
        assert_eq!(list.join(", "), sec_ch_ua(CHROME_MAJOR));
        assert_eq!(v["video_headers"]["sec-ch-ua"], sec_ch_ua(CHROME_MAJOR));
        assert_eq!(v["video_headers"]["User-Agent"], b.user_agent());
        assert_eq!(browser_profile("Mozilla/5.0 (Linux; Android 14) Mobile"), "");
    }

    #[test]
    fn whatsapp_says_web_client_in_the_phone_s_language() {
        let p = whatsapp_device_props();
        assert_eq!(p.os.as_deref(), Some(WHATSAPP_DEVICE_NAME));
        assert_eq!(p.platform_type, Some(whatsapp_rust::waproto::whatsapp::device_props::PlatformType::CHROME));
    }

    #[test]
    fn an_account_keeps_its_browser() {
        // A new account: the network's platform, today's Chrome.
        let fresh = Browser::settle(None, Platform::Windows);
        assert_eq!(fresh, Browser::current(Platform::Windows));
        // Saved and read again (a restart): the same.
        assert_eq!(Browser::settle(Some(&fresh.encode()), Platform::Windows), fresh);
        assert_eq!(Browser::decode(&fresh.encode()), Some(fresh));
        // The platform stays the account's even if the network's default were another.
        assert_eq!(Browser::settle(Some("windows/150"), Platform::Linux).platform, Platform::Windows);
        // An older Chrome moves forward to Mosaik's; a newer one (Mosaik downgraded) stays.
        assert_eq!(Browser::settle(Some("linux/142"), Platform::Linux).major, CHROME_MAJOR);
        assert_eq!(Browser::settle(Some(&format!("linux/{}", CHROME_MAJOR + 2)), Platform::Linux).major, CHROME_MAJOR + 2);
        // Garbage is a new account's browser, not a crash.
        for bad in ["", "linux", "mac/158", "linux/abc", "linux/9", "linux/99999"] {
            assert_eq!(Browser::settle(Some(bad), Platform::Linux), Browser::current(Platform::Linux), "{bad}");
        }
        // Stored with the account: the same browser every time it is asked.
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let dir = std::env::temp_dir().join(format!("mosaik-cid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = crate::inbox::Inbox::open(&dir, std::sync::Arc::new(Quiet)).unwrap();
        inbox.set_setting("test#7.browser", "linux/140");
        let a = account_browser(&inbox, "test#7.browser", Platform::Windows);
        assert_eq!(a, Browser { platform: Platform::Linux, major: CHROME_MAJOR });
        assert_eq!(inbox.setting("test#7.browser").as_deref(), Some(a.encode().as_str()));
        for _ in 0..3 {
            assert_eq!(account_browser(&inbox, "test#7.browser", Platform::Windows), a);
        }
        let b = account_browser(&inbox, "test#8.browser", Platform::Windows);
        assert_eq!(b, Browser::current(Platform::Windows));
        assert_eq!(inbox.setting("test#8.browser").as_deref(), Some(b.encode().as_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn languages() {
        // As Chrome 158 sends them: its list for a language ends with English, each run of
        // regional tags is followed by the bare language, q-values down by 0.1.
        assert_eq!(accept_language_for("fr-FR"), "fr-FR,fr;q=0.9,en-US;q=0.8,en;q=0.7");
        assert_eq!(accept_language_for("fr-CH"), "fr-CH,fr;q=0.9,en-US;q=0.8,en;q=0.7");
        assert_eq!(accept_language_for("fr_ch"), "fr-CH,fr;q=0.9,en-US;q=0.8,en;q=0.7");
        assert_eq!(accept_language_for("en-US"), "en-US,en;q=0.9");
        assert_eq!(accept_language_for("en-GB"), "en-GB,en-US;q=0.9,en;q=0.8");
        assert_eq!(accept_language_for("de"), "de,en-US;q=0.9,en;q=0.8");
        assert_eq!(accept_language_for(""), "en-US,en;q=0.9");
        assert_eq!(accept_language_for("zh-hans-cn"), "zh-Hans-CN,zh;q=0.9,en-US;q=0.8,en;q=0.7");
        // The phone's other languages, in its order, duplicates once.
        assert_eq!(accept_language_for("fr-CH,de-CH,fr-CH"), "fr-CH,fr;q=0.9,de-CH;q=0.8,de;q=0.7,en-US;q=0.6,en;q=0.5");
        assert_eq!(accept_language_for("de-CH,en-US"), "de-CH,de;q=0.9,en-US;q=0.8,en;q=0.7");
        assert_eq!(accept_language_for("fr-CH,fr-FR"), "fr-CH,fr-FR;q=0.9,fr;q=0.8,en-US;q=0.7,en;q=0.6");
        // Never below 0.1.
        let many = accept_language_for("a1-AA,b1-BB,c1-CC,d1-DD,e1-EE,f1-FF,g1-GG");
        assert!(many.ends_with("en;q=0.1") && many.matches(";q=0.1").count() >= 2, "{many}");
        assert_eq!(language_region("fr-CH"), ("fr".to_string(), Some("CH".to_string())));
        assert_eq!(language_region("zh-hans-cn"), ("zh".to_string(), Some("CN".to_string())));
        assert_eq!(language_region("de"), ("de".to_string(), None));
        let odd = accept_language_for("fr-CH\r\nX: y");
        assert!(!odd.contains(['\r', '\n', ':', ' ']), "{odd}");
        assert_eq!(discord_locale_for("fr-CH"), "fr");
        assert_eq!(discord_locale_for("en-GB"), "en-GB");
        assert_eq!(discord_locale_for("en-CH"), "en-US");
        assert_eq!(discord_locale_for("es-MX"), "es-419");
        assert_eq!(discord_locale_for("pt-PT"), "pt-BR");
        assert_eq!(discord_locale_for("xx"), "en-US");
        assert_eq!(discord_locale_for("zh-Hant"), "zh-TW");
        assert_eq!(discord_locale_for("zh-Hans"), "zh-CN");
        assert_eq!(discord_locale_for("zh-HK"), "zh-TW");
        assert_eq!(discord_locale_for("zh"), "zh-CN");
    }

    #[test]
    fn app_version_is_clean() {
        set_app_version("1.0.0-beta.2\r\nX: y");
        assert_eq!(app_version(), "1.0.0-beta.2Xy");
        set_app_version("1.0.0-beta.2");
        assert_eq!(signal_user_agent(), format!("Mosaik/1.0.0-beta.2 ({})", system_name()));
        assert_eq!(system_name(), if cfg!(target_os = "linux") { "Linux" } else { system_name() });
        assert_eq!(telegram_params().app_version, "1.0.0-beta.2");
    }

    #[test]
    fn backoff_bounds() {
        let (base, max) = (Duration::from_secs(4), Duration::from_secs(60));
        let mut b = Backoff::new(base, max);
        let first = b.fail();
        assert!(first >= Duration::from_secs(3) && first <= Duration::from_secs(5), "{first:?}");
        let second = b.fail();
        assert!(second >= Duration::from_secs(6) && second <= Duration::from_secs(10), "{second:?}");
        // Never past the ceiling, never shorter than three quarters of the base.
        for _ in 0..50 {
            let w = b.fail();
            assert!(w <= max && w >= base * 3 / 4, "{w:?}");
        }
        assert!(b.at_max());
        // The server's Retry-After always wins, even past the ceiling.
        assert!(b.fail_after(Some(Duration::from_secs(120))) >= Duration::from_secs(120));
        b.ok();
        assert!(b.fail() <= Duration::from_secs(5));
        // A rate limit waits at least a minute and jumps ahead.
        b.ok();
        let limited = b.fail_for("TikTok answered 429 Too Many Requests");
        assert!(limited >= RATE_LIMIT_WAIT, "{limited:?}");
        b.ok();
        assert!(b.fail_for("connection reset") <= Duration::from_secs(5));
        // A ceiling below the base is the base.
        let mut tiny = Backoff::new(Duration::from_secs(10), Duration::from_secs(1));
        assert!(tiny.fail() <= Duration::from_secs(10));
        for _ in 0..100 {
            let j = jitter(Duration::from_secs(10), 0.2);
            assert!(j >= Duration::from_secs(8) && j <= Duration::from_secs(12));
        }
        assert!(is_rate_limit("Instagram answered 429") && !is_rate_limit("Instagram answered 500"));
        let mut h = HeaderMap::new();
        h.insert(reqwest::header::RETRY_AFTER, "2.5".parse().unwrap());
        assert_eq!(retry_after(&h), Some(Duration::from_millis(2500)));
        h.insert(reqwest::header::RETRY_AFTER, "Wed, 21 Oct 2015 07:28:00 GMT".parse().unwrap());
        assert_eq!(retry_after(&h), None);
    }
}

/// Sleeps `wait`, or less if the phone changes networks meanwhile (true then).
pub async fn wait_or_network(net: &mut tokio::sync::watch::Receiver<u64>, wait: std::time::Duration) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(wait) => false,
        r = net.changed() => {
            if r.is_err() {
                tokio::time::sleep(wait).await;
            }
            r.is_ok()
        }
    }
}
