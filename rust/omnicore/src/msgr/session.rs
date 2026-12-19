//! A Messenger web session from messenger.com cookies: the page and what is read from it.
//!
//! `GET https://www.messenger.com/` with the browser's navigation headers gives a page (~1.3 MB)
//! holding everything the web client starts with:
//!
//! - `fb_dtsg` (`"DTSGInitialData",[],{"token":…}`) and `lsd` (`"LSD",[],{"token":…}`), the
//!   form tokens of POSTs (`jazoest` is derived from fb_dtsg);
//! - the revision (`"client_revision":…`), the Lightspeed schema version (`"version":…` of the
//!   preloaded requests, sent back in every sync request and task);
//! - the CAT for the encrypted half (`"encrypted_serialized_cat":…`);
//! - the answers of the first Lightspeed requests, preloaded (`"lightspeed_web_request":
//!   {"payload":…}`): thread list, contacts, cursors; the WebSocket then resumes from there.

use std::time::Duration;

use serde_json::Value as Json;

/// messenger.com's app ID (the `x-dgw-appid` of the gateway).
pub const APP_ID: &str = crate::client_id::MESSENGER_APP_ID;
/// A desktop Chrome, as messenger.com expects one.
pub const UA: &str = crate::client_id::CHROME_LINUX_UA;
/// The schema version seen in Nov 2026, used if the page doesn't give one.
const FALLBACK_VERSION: i64 = 29285230477763024;

/// What the page gave.
#[derive(Clone)]
pub struct Session {
    /// The Cookie header (never logged).
    pub cookies: String,
    pub user_agent: String,
    /// The account's Facebook ID (`c_user`).
    pub fbid: i64,
    pub fb_dtsg: String,
    pub lsd: String,
    pub jazoest: String,
    pub revision: Option<i64>,
    /// Lightspeed schema version.
    pub version: i64,
    /// The encrypted chats' auth token (for `fb_register_v2` and the ClientPayload's fbCat).
    pub cat: Option<String>,
    /// The page's preloaded Lightspeed answers (payload objects with `step`).
    pub preloaded: Vec<Json>,
    /// `x-dgw-regionhint` if the page's answers gave one.
    pub region_hint: Option<String>,
    /// The page's `MessengerWebInitData.sessionId` (the encrypted backup's registration ID).
    pub web_session_id: Option<String>,
    /// Meta's "open write" experiment is on for this account: the mailbox's new messages are
    /// then left out of the socket's pushes, which only bump the sequence ID (gating flags
    /// gkx 9575, qex 2933, 2960 and 848 of the page's `HasteSupportData`).
    pub open_write: bool,
    /// The page's sync parameters of the mailbox (`LSPlatformMessengerSyncParams.mailbox`), sent
    /// with a snapshot of it.
    pub mailbox_sync_params: Option<String>,
    /// When the page was read (ms since 1970, wall clock: a phone's sleep counts).
    pub read_at_ms: i64,
}

impl Session {
    /// How long ago the page was read.
    pub fn age(&self) -> Duration {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
        Duration::from_millis(now.saturating_sub(self.read_at_ms).max(0) as u64)
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Tokens and cookies stay out of logs: lengths only.
        f.debug_struct("Session")
            .field("fbid", &self.fbid)
            .field("fb_dtsg", &self.fb_dtsg.len())
            .field("lsd", &self.lsd.len())
            .field("revision", &self.revision)
            .field("version", &self.version)
            .field("cat", &self.cat.as_ref().map(String::len))
            .field("preloaded", &self.preloaded.len())
            .field("open_write", &self.open_write)
            .finish()
    }
}

/// A Cookie header from either a header string (`a=1; b=2`) or a JSON object of names to values.
pub fn cookie_header(input: &str) -> String {
    let t = input.trim();
    if t.starts_with('{')
        && let Ok(Json::Object(m)) = serde_json::from_str::<Json>(t)
    {
        return m.iter().filter_map(|(k, v)| v.as_str().map(|v| format!("{k}={v}"))).collect::<Vec<_>>().join("; ");
    }
    t.trim_start_matches("Cookie:").trim().to_string()
}

pub fn cookie<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header.split(';').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v)
}

/// The JSON string that starts right after `prefix` (the opening quote included in the text).
fn json_string_after(text: &str, prefix: &str) -> Option<String> {
    let at = text.find(prefix)? + prefix.len();
    let mut it = serde_json::Deserializer::from_str(&text[at..]).into_iter::<String>();
    it.next()?.ok()
}

fn digits_after(text: &str, prefix: &str) -> Option<i64> {
    let at = text.find(prefix)? + prefix.len();
    let d: String = text[at..].chars().take_while(|c| c.is_ascii_digit()).collect();
    d.parse().ok()
}

/// The schema version: the `"version"` of a preloaded request's payload (escaped in the page),
/// a long number (other `"version":` keys of the page are small).
fn schema_version(html: &str) -> Option<i64> {
    let key = "\\\"version\\\":";
    let mut from = 0;
    while let Some(i) = html[from..].find(key) {
        let at = from + i + key.len();
        let d: String = html[at..].chars().take_while(|c| c.is_ascii_digit()).collect();
        if d.len() >= 12 {
            return d.parse().ok();
        }
        from = at;
    }
    None
}

/// The JSON objects that follow `key` in the page (each place it appears).
fn objects_after<'a>(html: &'a str, key: &'a str) -> impl Iterator<Item = Json> + 'a {
    html.match_indices(key).filter_map(move |(i, _)| {
        let rest = html[i + key.len()..].trim_start();
        serde_json::Deserializer::from_str(rest).into_iter::<Json>().next()?.ok().filter(Json::is_object)
    })
}

/// Whether the "open write" experiment is on: one of its gating flags is true in the page's
/// `gkxData` (field `result`) or `qexData` (field `r`).
fn open_write(html: &str) -> bool {
    let gkx = objects_after(html, "\"gkxData\":").any(|o| o["9575"]["result"] == Json::Bool(true));
    gkx || objects_after(html, "\"qexData\":").any(|o| ["2933", "2960", "848"].iter().any(|k| o[*k]["r"] == Json::Bool(true)))
}

/// `jazoest`: "2" followed by the sum of fb_dtsg's character codes.
pub fn jazoest(fb_dtsg: &str) -> String {
    format!("2{}", fb_dtsg.chars().map(|c| c as u32 as u64).sum::<u64>())
}

/// Reads the page. Errors when it isn't the logged-in Messenger page.
pub fn parse_page(html: &str, cookies: String, user_agent: String) -> Result<Session, String> {
    let fbid = cookie(&cookies, "c_user").and_then(|v| v.parse::<i64>().ok()).ok_or("no c_user cookie")?;
    let fb_dtsg = json_string_after(html, "\"DTSGInitialData\",[],{\"token\":")
        .filter(|t| !t.is_empty())
        .ok_or("no fb_dtsg in the page (logged out, or a checkpoint)")?;
    let lsd = json_string_after(html, "\"LSD\",[],{\"token\":").unwrap_or_default();
    let revision = digits_after(html, "\"client_revision\":").or_else(|| digits_after(html, "\"__spin_r\":"));
    let version = schema_version(html).unwrap_or(FALLBACK_VERSION);
    let cat = json_string_after(html, "\"encrypted_serialized_cat\":").filter(|c| !c.is_empty());
    let mut preloaded = Vec::new();
    let key = "\"lightspeed_web_request\":{\"payload\":";
    let mut from = 0;
    while let Some(i) = html[from..].find(key) {
        let at = from + i + key.len();
        let mut it = serde_json::Deserializer::from_str(&html[at..]).into_iter::<String>();
        if let Some(Ok(s)) = it.next()
            && let Ok(v) = serde_json::from_str::<Json>(&s)
        {
            preloaded.push(v);
        }
        from = at;
    }
    let region_hint = {
        let k = "[5,\\\"setRegionHint\\\",[19,\\\"1\\\"],\\\"";
        html.find(k).map(|i| html[i + k.len()..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>()).filter(|s| !s.is_empty())
    };
    let web_session_id = html
        .find("\"MessengerWebInitData\"")
        .and_then(|i| {
            let mut end = html.len().min(i + 4000);
            while !html.is_char_boundary(end) {
                end -= 1;
            }
            json_string_after(&html[i..end], "\"sessionId\":")
        })
        .filter(|s| !s.is_empty());
    let mailbox_sync_params = objects_after(html, "\"LSPlatformMessengerSyncParams\",[],")
        .find_map(|o| o["mailbox"].as_str().map(str::to_string))
        .filter(|s| !s.is_empty());
    let open_write = open_write(html);
    let read_at_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    Ok(Session { jazoest: jazoest(&fb_dtsg), cookies, user_agent, fbid, fb_dtsg, lsd, revision, version, cat, preloaded, region_hint, web_session_id, open_write, mailbox_sync_params, read_at_ms })
}

/// Fetches messenger.com with the cookies, as a browser tab opened by hand.
pub async fn fetch(http: &wreq::Client, cookies: &str, user_agent: &str) -> Result<Session, String> {
    let cookies = cookie_header(cookies);
    if cookie(&cookies, "c_user").is_none() || cookie(&cookies, "xs").is_none() {
        return Err("the c_user and xs cookies are needed".into());
    }
    let resp = crate::chrome_net::navigate(http.get("https://www.messenger.com/"), "none")
        .header("User-Agent", user_agent)
        .headers(crate::client_id::hints_for(user_agent))
        .header("Accept-Language", crate::client_id::accept_language())
        .header("Cookie", &cookies)
        .timeout(Duration::from_secs(40))
        .send()
        .await
        .map_err(|e| format!("messenger.com: {e}"))?;
    let status = resp.status();
    let url = resp.uri().path().to_string();
    let html = resp.text().await.map_err(|e| format!("messenger.com: {e}"))?;
    if !status.is_success() {
        return Err(format!("messenger.com answered {status}"));
    }
    if url.contains("login") || url.contains("checkpoint") {
        return Err(format!("messenger.com sent the session to {url} (logged out or checkpoint)"));
    }
    parse_page(&html, cookies, user_agent.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_fields() {
        let html = concat!(
            r#"x["DTSGInitialData",[],{"token":"AbC:12"},1]"#,
            r#"["LSD",[],{"token":"lsdtok"},2]"client_revision":1056340093,"#,
            r#""cryptoAuthToken":{"encrypted_serialized_cat":"Q0FU\/x"}"#,
            r#""x":"{\"version\":1}","requestPayload":"{\"database\":1,\"epoch_id\":0,\"version\":29285230477763024}""#,
            r#""lightspeed_web_request":{"payload":"{\"name\":null,\"step\":[1,[5,\"setRegionHint\",[19,\"1\"],\"ODN\"]]}"}"#,
            r#"["MessengerWebInitData",[],{"accountKey":"k","sessionId":"0123-abcd","appId":1},3]"#,
        );
        let s = parse_page(html, "c_user=42; xs=1".into(), UA.into()).unwrap();
        assert_eq!((s.fbid, s.fb_dtsg.as_str(), s.lsd.as_str()), (42, "AbC:12", "lsdtok"));
        assert_eq!(s.revision, Some(1056340093));
        assert_eq!(s.version, 29285230477763024);
        assert_eq!(s.cat.as_deref(), Some("Q0FU/x"));
        assert_eq!(s.preloaded.len(), 1);
        assert_eq!(s.region_hint.as_deref(), Some("ODN"));
        assert_eq!(s.web_session_id.as_deref(), Some("0123-abcd"));
        assert_eq!(s.jazoest, jazoest("AbC:12"));
        assert!(!format!("{s:?}").contains("AbC"));
        assert!(parse_page("<html>login</html>", "c_user=42".into(), UA.into()).is_err());
        assert!(!s.open_write);
        assert_eq!(s.mailbox_sync_params, None);
    }

    #[test]
    fn open_write_flags_and_sync_params() {
        let base = r#"["DTSGInitialData",[],{"token":"t"},1]"#;
        let page = |extra: &str| parse_page(&format!("{base}{extra}"), "c_user=42; xs=1".into(), UA.into()).unwrap();
        // Shaped like the page's HasteSupportData: gating results by ID.
        assert!(page(r#"["HasteSupportData",[],{"gkxData":{"1":{"result":false,"hash":null},"9575":{"result":true,"hash":null}}},2]"#).open_write);
        assert!(page(r#"{"qexData":{"848":{"r":true,"l":null}}}"#).open_write);
        assert!(page(r#"{"qexData":{"2960":{"r":true}}}"#).open_write);
        assert!(!page(r#"{"gkxData":{"9575":{"result":false}}},{"qexData":{"2933":{"r":false},"9999":{"r":true}}}"#).open_write);
        let s = page(r#"["LSPlatformMessengerSyncParams",[],{"contact":"{\"locale\":\"en_US\"}","mailbox":"{\"locale\":\"fr_FR\"}"},5]"#);
        assert_eq!(s.mailbox_sync_params.as_deref(), Some(r#"{"locale":"fr_FR"}"#));
    }

    #[test]
    fn cookie_inputs() {
        assert_eq!(cookie_header("Cookie: a=1; b=2"), "a=1; b=2");
        let h = cookie_header(r#"{"c_user":"5","xs":"x%3A1"}"#);
        assert_eq!(cookie(&h, "c_user"), Some("5"));
        assert_eq!(cookie(&h, "xs"), Some("x%3A1"));
        assert_eq!(jazoest("ab"), "2195");
    }
}
