//! What linkedin.com's answers mean (dead session, checkpoint, blocked, limits) and how long
//! to wait before trying again; the session's cookie jar, kept up to date from `Set-Cookie`.

use std::collections::BTreeMap;
use std::time::Duration;

/// Why a call to LinkedIn failed.
#[derive(Debug, Clone, PartialEq)]
pub enum LiError {
    /// The session is gone (401 on an API call, `li_at` deleted, sent to the login page).
    LoggedOut,
    /// LinkedIn wants the user to pass a check in a real browser.
    Checkpoint,
    /// No permission for this action (403), with LinkedIn's code when it gave one.
    Forbidden(String),
    /// Too many requests (429), with the wait LinkedIn asked for.
    RateLimited(Option<Duration>),
    /// HTTP 999: the client looks automated. Stop and wait.
    Blocked,
    BadRequest(String),
    /// 404/410: the thing is gone (or a media link expired).
    NotFound,
    /// A 5xx, or another status this client doesn't expect.
    Server(u16),
    /// GraphQL answered 200 without its data: the per-minute budget is spent.
    SoftLimit,
    /// No answer (no network, timeout).
    Network(String),
    /// An answer that can't be read.
    Decode(String),
}

impl std::fmt::Display for LiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LiError::LoggedOut => write!(f, "LinkedIn asked to log in again"),
            LiError::Checkpoint => write!(f, "LinkedIn wants a security check: open linkedin.com in a browser, then log in again here"),
            LiError::Forbidden(c) if c.is_empty() => write!(f, "LinkedIn refused this action (403)"),
            LiError::Forbidden(c) => write!(f, "LinkedIn refused this action (403 {c})"),
            LiError::RateLimited(_) => write!(f, "LinkedIn is limiting requests (429): try again in a minute"),
            LiError::Blocked => write!(f, "LinkedIn blocked the request (999): wait a while before trying again"),
            LiError::BadRequest(c) => write!(f, "LinkedIn refused the request (400 {c})"),
            LiError::NotFound => write!(f, "not found on LinkedIn (404)"),
            LiError::Server(s) => write!(f, "LinkedIn answered {s}"),
            LiError::SoftLimit => write!(f, "LinkedIn is limiting requests (rate limit): try again in a minute"),
            LiError::Network(e) => write!(f, "LinkedIn can't be reached: {e}"),
            LiError::Decode(e) => write!(f, "LinkedIn's answer can't be read: {e}"),
        }
    }
}

impl From<LiError> for crate::engine::EngineError {
    fn from(e: LiError) -> Self {
        crate::engine::EngineError::msg(e.to_string())
    }
}

/// Whether `Set-Cookie` headers end the session (`li_at=delete me`, or `li_at` expired in 1970).
pub fn kills_session(set_cookies: &[String]) -> bool {
    set_cookies.iter().any(|c| {
        let Some(rest) = c.trim_start().strip_prefix("li_at=") else { return false };
        let value = rest.split(';').next().unwrap_or("").trim().trim_matches('"');
        let lower = rest.to_ascii_lowercase();
        value.is_empty() || value == "delete me" || lower.contains("01 jan 1970") || lower.contains("01-jan-1970") || lower.contains("max-age=0")
    })
}

/// LinkedIn's error code in a 4xx body (`code`, or `data.code`, or `serviceErrorCode`).
pub fn error_code(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else { return String::new() };
    let o = if v.get("data").is_some_and(|d| d.is_object()) { &v["data"] } else { &v };
    if let Some(c) = o.get("code").and_then(|c| c.as_str()) {
        return c.to_string();
    }
    o.get("serviceErrorCode").map(|c| c.to_string()).filter(|c| c != "null").unwrap_or_default()
}

/// What an answer means. `authed`: the call carried the CSRF token (a 401 on a signed media
/// link is only an expired link, not a logout). None: success.
pub fn classify(status: u16, location: Option<&str>, set_cookies: &[String], body: &str, retry_after: Option<Duration>, authed: bool) -> Option<LiError> {
    if kills_session(set_cookies) {
        return Some(LiError::LoggedOut);
    }
    match status {
        200..=299 => None,
        300..=399 => {
            let to = location.unwrap_or("");
            Some(if to.contains("/checkpoint") || to.contains("/authwall") {
                LiError::Checkpoint
            } else if to.contains("/login") || to.contains("/uas/") || to.contains("/signup") {
                LiError::LoggedOut
            } else {
                LiError::Server(status)
            })
        }
        401 if authed => Some(LiError::LoggedOut),
        401 | 404 | 410 => Some(LiError::NotFound),
        403 if authed && body.contains("CSRF check failed") => Some(LiError::LoggedOut),
        403 => Some(LiError::Forbidden(error_code(body))),
        429 => Some(LiError::RateLimited(retry_after)),
        999 => Some(LiError::Blocked),
        400 => Some(LiError::BadRequest(error_code(body))),
        s => Some(LiError::Server(s)),
    }
}

/// The wait until the next wall-clock minute starts, plus one second (GraphQL's budget is
/// per minute).
pub fn until_next_minute(now_ms: i64) -> Duration {
    let into = now_ms.rem_euclid(60_000);
    Duration::from_millis((60_000 - into + 1_000) as u64)
}

/// How long to wait before try number `attempt + 1` of a read (attempt counts from 0), or
/// None to give up. Writes are never retried this way (they may have been applied).
pub fn retry_wait(e: &LiError, attempt: u32, now_ms: i64) -> Option<Duration> {
    match e {
        LiError::SoftLimit if attempt < 3 => Some(until_next_minute(now_ms)),
        LiError::RateLimited(asked) if attempt < 4 => Some((Duration::from_secs(60) * 2u32.pow(attempt)).max(asked.unwrap_or_default())),
        LiError::Server(502..=504) | LiError::Network(_) if attempt < 4 => Some(Duration::from_secs(2u64 << attempt)),
        _ => None,
    }
}

/// How long to wait before try number `attempt + 1` of a chat deletion (attempt counts from
/// 0), or None to give up. Deleting is idempotent, so unlike other writes it is tried again:
/// LinkedIn answers a burst of deletes with 429, or even 500, rather than doing them. Five more
/// tries at most, the wait doubling from 2 s (or the wait LinkedIn asked for, if longer).
pub fn delete_retry_wait(e: &LiError, attempt: u32) -> Option<Duration> {
    if attempt >= 5 {
        return None;
    }
    let base = Duration::from_secs(2u64 << attempt);
    match e {
        LiError::RateLimited(asked) => Some(base.max(asked.unwrap_or_default())),
        LiError::Server(500 | 502..=504) | LiError::Network(_) => Some(base),
        _ => None,
    }
}

/// Whether the error ends the account's session (the user must log in again).
pub fn is_fatal(e: &LiError) -> bool {
    matches!(e, LiError::LoggedOut | LiError::Checkpoint)
}

/// The session's cookies by name, in the order the browser gave them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Jar {
    order: Vec<String>,
    values: BTreeMap<String, String>,
}

impl Jar {
    /// From a `Cookie` header ("a=1; b=2").
    pub fn parse(header: &str) -> Self {
        let mut j = Jar::default();
        for part in header.split(';') {
            if let Some((k, v)) = part.split_once('=') {
                let k = k.trim();
                if !k.is_empty() {
                    j.set(k, v.trim());
                }
            }
        }
        j
    }

    fn set(&mut self, k: &str, v: &str) {
        if !self.values.contains_key(k) {
            self.order.push(k.to_string());
        }
        self.values.insert(k.to_string(), v.to_string());
    }

    fn remove(&mut self, k: &str) {
        self.values.remove(k);
        self.order.retain(|o| o != k);
    }

    pub fn get(&self, k: &str) -> Option<&str> {
        self.values.get(k).map(String::as_str)
    }

    pub fn header(&self) -> String {
        self.order.iter().filter_map(|k| self.values.get(k).map(|v| format!("{k}={v}"))).collect::<Vec<_>>().join("; ")
    }

    /// The CSRF token: `JSESSIONID` without its quotes.
    pub fn csrf(&self) -> Option<String> {
        self.get("JSESSIONID").map(|v| v.trim_matches('"').to_string()).filter(|v| !v.is_empty())
    }

    /// Both cookies a session needs.
    pub fn complete(&self) -> bool {
        self.get("li_at").is_some_and(|v| !v.is_empty()) && self.csrf().is_some()
    }

    /// Applies `Set-Cookie` headers (new values, deletions); true when something changed.
    pub fn update(&mut self, set_cookies: &[String]) -> bool {
        let before = self.clone();
        for c in set_cookies {
            let mut parts = c.split(';');
            let Some((k, v)) = parts.next().and_then(|p| p.split_once('=')) else { continue };
            let (k, v) = (k.trim(), v.trim());
            let attrs = parts.map(|a| a.trim().to_ascii_lowercase()).collect::<Vec<_>>();
            let expired = attrs.iter().any(|a| a == "max-age=0" || a.starts_with("max-age=-") || a.contains("1970"));
            if k.is_empty() {
                continue;
            }
            if expired || v.is_empty() || v == "delete me" {
                self.remove(k);
            } else {
                self.set(k, v);
            }
        }
        *self != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn statuses_are_classified() {
        assert_eq!(classify(200, None, &[], "", None, true), None);
        assert_eq!(classify(401, None, &[], "", None, true), Some(LiError::LoggedOut));
        assert_eq!(classify(401, None, &[], "", None, false), Some(LiError::NotFound), "an expired media link is no logout");
        assert_eq!(classify(403, None, &[], r#"{"data":{"code":"NO_PERMISSION","serviceErrorCode":100}}"#, None, true), Some(LiError::Forbidden("NO_PERMISSION".into())));
        assert_eq!(classify(403, None, &[], r#"{"serviceErrorCode":65}"#, None, true), Some(LiError::Forbidden("65".into())));
        assert_eq!(classify(429, None, &[], "", Some(Duration::from_secs(9)), true), Some(LiError::RateLimited(Some(Duration::from_secs(9)))));
        assert_eq!(classify(999, None, &[], "", None, true), Some(LiError::Blocked));
        assert_eq!(classify(400, None, &[], r#"{"code":"BAD"}"#, None, true), Some(LiError::BadRequest("BAD".into())));
        assert_eq!(classify(404, None, &[], "", None, true), Some(LiError::NotFound));
        assert_eq!(classify(503, None, &[], "", None, true), Some(LiError::Server(503)));
        assert_eq!(classify(302, Some("https://www.linkedin.com/checkpoint/challenge/x"), &[], "", None, true), Some(LiError::Checkpoint));
        assert_eq!(classify(302, Some("https://www.linkedin.com/authwall?x"), &[], "", None, true), Some(LiError::Checkpoint));
        assert_eq!(classify(302, Some("/login?session_redirect=x"), &[], "", None, true), Some(LiError::LoggedOut));
        assert_eq!(classify(303, Some("/elsewhere"), &[], "", None, true), Some(LiError::Server(303)));
    }

    #[test]
    fn a_deleted_li_at_ends_the_session_whatever_the_status() {
        let kill = s(&["li_at=delete me; Domain=.www.linkedin.com; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT"]);
        assert_eq!(classify(302, Some("/feed"), &kill, "", None, true), Some(LiError::LoggedOut));
        assert_eq!(classify(200, None, &kill, "", None, true), Some(LiError::LoggedOut));
        assert!(kills_session(&s(&["li_at=\"AQED\"; Expires=Thu, 01-Jan-1970 00:00:10 GMT"])));
        assert!(!kills_session(&s(&["li_at=AQEDnew; Expires=Thu, 01 Jan 2027 00:00:00 GMT", "lidc=\"b=1\"; Max-Age=0"])));
    }

    #[test]
    fn waits_follow_the_kind_of_failure() {
        // 10:00:42.500 → next minute + 1 s.
        assert_eq!(until_next_minute(42_500), Duration::from_millis(18_500));
        assert_eq!(until_next_minute(120_000), Duration::from_millis(61_000));
        assert_eq!(retry_wait(&LiError::SoftLimit, 0, 59_000), Some(Duration::from_millis(2_000)));
        assert_eq!(retry_wait(&LiError::SoftLimit, 3, 0), None);
        assert_eq!(retry_wait(&LiError::RateLimited(None), 0, 0), Some(Duration::from_secs(60)));
        assert_eq!(retry_wait(&LiError::RateLimited(None), 2, 0), Some(Duration::from_secs(240)));
        assert_eq!(retry_wait(&LiError::RateLimited(Some(Duration::from_secs(600))), 0, 0), Some(Duration::from_secs(600)));
        assert_eq!(retry_wait(&LiError::Server(503), 0, 0), Some(Duration::from_secs(2)));
        assert_eq!(retry_wait(&LiError::Server(503), 3, 0), Some(Duration::from_secs(16)));
        assert_eq!(retry_wait(&LiError::Server(503), 4, 0), None);
        assert_eq!(retry_wait(&LiError::Server(500), 0, 0), None);
        for fatal in [LiError::LoggedOut, LiError::Checkpoint, LiError::Blocked, LiError::Forbidden(String::new())] {
            assert_eq!(retry_wait(&fatal, 0, 0), None, "{fatal:?}");
        }
        assert!(is_fatal(&LiError::Checkpoint) && !is_fatal(&LiError::Blocked));
    }

    #[test]
    fn throttled_chat_deletes_are_tried_again() {
        assert_eq!(delete_retry_wait(&LiError::Server(500), 0), Some(Duration::from_secs(2)), "a burst of deletes is answered with 500");
        assert_eq!(delete_retry_wait(&LiError::RateLimited(None), 1), Some(Duration::from_secs(4)));
        assert_eq!(delete_retry_wait(&LiError::RateLimited(Some(Duration::from_secs(30))), 0), Some(Duration::from_secs(30)));
        assert_eq!(delete_retry_wait(&LiError::Server(503), 4), Some(Duration::from_secs(32)));
        assert_eq!(delete_retry_wait(&LiError::Server(500), 5), None, "five more tries at most");
        assert_eq!(delete_retry_wait(&LiError::Network("reset".into()), 0), Some(Duration::from_secs(2)));
        for other in [LiError::NotFound, LiError::Forbidden(String::new()), LiError::LoggedOut, LiError::Blocked, LiError::BadRequest(String::new())] {
            assert_eq!(delete_retry_wait(&other, 0), None, "{other:?}");
        }
    }

    #[test]
    fn the_jar_follows_set_cookie() {
        let mut j = Jar::parse("li_at=AQE1; JSESSIONID=\"ajax:123\"; bcookie=\"v=2&x\"; lang=v=2&lang=en-us");
        assert!(j.complete());
        assert_eq!(j.csrf().as_deref(), Some("ajax:123"));
        assert_eq!(j.get("lang"), Some("v=2&lang=en-us"), "only the first = splits");
        assert!(j.update(&s(&["lidc=\"b=VB1\"; Expires=Sat, 06 Dec 2026 10:00:00 GMT; domain=.linkedin.com; Path=/; SameSite=None; Secure"])));
        assert!(!j.update(&s(&["lidc=\"b=VB1\"; Path=/"])), "same value: no change");
        assert!(j.update(&s(&["bcookie=; Max-Age=0"])));
        assert_eq!(j.get("bcookie"), None);
        assert_eq!(j.header(), "li_at=AQE1; JSESSIONID=\"ajax:123\"; lang=v=2&lang=en-us; lidc=\"b=VB1\"");
        assert!(j.update(&s(&["li_at=delete me; Expires=Thu, 01 Jan 1970 00:00:00 GMT"])));
        assert!(!j.complete());
        assert!(!Jar::parse("JSESSIONID=\"\"; li_at=x").complete());
    }
}
