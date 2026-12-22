//! Slack's web API as its web client calls it: a form POST carrying the workspace's token,
//! with the session's cookie. What its answers mean (session over, limits, refusals).

use std::time::Duration;

use serde_json::Value;

use crate::client_id::Browser;

/// The servers spoken to (a test gives its own).
#[derive(Debug, Clone)]
pub struct Hosts {
    /// `https://slack.com/api`
    pub api: String,
    /// `https://app.slack.com`
    pub app: String,
    /// `https://edgeapi.slack.com`
    pub edge: String,
    /// `wss://wss-primary.slack.com`
    pub socket: String,
}

impl Default for Hosts {
    fn default() -> Self {
        Self {
            api: "https://slack.com/api".into(),
            app: "https://app.slack.com".into(),
            edge: "https://edgeapi.slack.com".into(),
            socket: "wss://wss-primary.slack.com".into(),
        }
    }
}

impl Hosts {
    /// A file's address the session's token may go to.
    pub fn files(&self, url: &str) -> bool {
        is_files(url) || (cfg!(test) && url.starts_with("http://127.0.0.1:"))
    }
}

/// Why a call to Slack failed.
#[derive(Debug, Clone, PartialEq)]
pub enum SlackError {
    /// The session (or this workspace's part of it) is over, with Slack's code.
    LoggedOut(String),
    /// Slack refused, with its code ("channel_not_found").
    Refused(String),
    RateLimited(Option<Duration>),
    Server(u16),
    Network(String),
    Decode(String),
}

impl std::fmt::Display for SlackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SlackError::LoggedOut(_) => write!(f, "Slack asked to log in again"),
            SlackError::Refused(c) => match said(c) {
                Some(s) => write!(f, "{s}"),
                None => write!(f, "Slack refused ({c})"),
            },
            SlackError::RateLimited(_) => write!(f, "Slack is limiting requests: try again in a minute"),
            SlackError::Server(s) => write!(f, "Slack answered {s}"),
            SlackError::Network(e) => write!(f, "Slack can't be reached: {e}"),
            SlackError::Decode(e) => write!(f, "Slack's answer can't be read: {e}"),
        }
    }
}

impl From<SlackError> for crate::engine::EngineError {
    fn from(e: SlackError) -> Self {
        crate::engine::EngineError::msg(e.to_string())
    }
}

pub type R<T> = Result<T, SlackError>;

/// The largest answer read from the web API (a big workspace's chats take a few megabytes).
const MAX_JSON: usize = 48 << 20;
/// The longest wait before a write Slack put off is sent again: someone is waiting for it.
const MAX_WRITE_WAIT: Duration = Duration::from_secs(30);

/// Slack's refusals in plain words.
fn said(code: &str) -> Option<&'static str> {
    Some(match code {
        "channel_not_found" | "thread_not_found" => "This chat isn't on Slack any more.",
        "not_in_channel" => "You aren't in this channel any more.",
        "is_archived" => "This channel is archived.",
        "msg_too_long" => "This message is too long for Slack.",
        "message_not_found" => "This message isn't on Slack any more.",
        "cant_delete_message" => "Slack doesn't let you delete this message.",
        "cant_update_message" | "edit_window_closed" => "Slack doesn't let you change this message any more.",
        "restricted_action" | "restricted_action_read_only_channel" | "restricted_action_thread_only_channel" | "restricted_action_non_threadable_channel" | "not_allowed" | "access_denied" | "no_permission" => {
            "This workspace doesn't allow this."
        }
        "file_upload_size_restricted" | "file_uploads_disabled" | "file_uploads_except_images_disabled" => "This workspace doesn't accept this file.",
        "storage_limit_reached" => "This workspace has no room left for files.",
        "cannot_dm_bot" | "user_not_found" | "user_not_visible" | "user_disabled" => "This person can't be written to on Slack.",
        "invalid_name" | "bad_reaction" => "Slack doesn't know this emoji.",
        "too_many_reactions" | "too_many_emoji" => "This message has too many reactions.",
        "name_taken" => "A channel already has this name.",
        "invalid_name_required" | "invalid_name_punctuation" | "invalid_name_specials" | "invalid_name_maxlength" => "Slack doesn't accept this channel name.",
        "method_not_supported_for_channel_type" | "enterprise_is_restricted" | "team_access_not_granted" => "This workspace doesn't allow this.",
        "too_long" => "This text is too long for Slack.",
        "cant_leave_general" | "last_member" => "Slack doesn't let you leave this channel.",
        _ => return None,
    })
}

/// The codes that end the session of a workspace.
fn ends_session(code: &str) -> bool {
    matches!(
        code,
        "invalid_auth" | "not_authed" | "token_revoked" | "token_expired" | "account_inactive" | "team_disabled" | "user_removed_from_team" | "not_an_enterprise"
    )
}

/// What an answer's `error` means.
pub fn refusal(code: &str) -> SlackError {
    match code {
        c if ends_session(c) => SlackError::LoggedOut(c.to_string()),
        "ratelimited" | "rate_limited" => SlackError::RateLimited(None),
        "internal_error" | "fatal_error" | "service_unavailable" | "request_timeout" => SlackError::Server(503),
        c => SlackError::Refused(c.to_string()),
    }
}

/// How long to wait before trying a read again (attempts counted from 0); None to give up.
/// Writes are not tried again: they may have been done.
pub fn retry_wait(e: &SlackError, attempt: u32) -> Option<Duration> {
    match e {
        SlackError::RateLimited(asked) if attempt < 4 => Some(asked.unwrap_or(Duration::from_secs(10 << attempt)).clamp(Duration::from_secs(1), Duration::from_secs(300))),
        SlackError::Server(_) | SlackError::Network(_) if attempt < 3 => Some(Duration::from_secs(2 << attempt)),
        _ => None,
    }
}

/// How long to wait before sending again a write Slack put off for its rate (it did nothing of
/// it); None for any other failure, or when the wait is too long.
pub fn write_wait(e: &SlackError, attempt: u32) -> Option<Duration> {
    match e {
        SlackError::RateLimited(asked) if attempt < 2 => Some(asked.unwrap_or(Duration::from_secs(3))).filter(|w| *w <= MAX_WRITE_WAIT),
        _ => None,
    }
}

/// A socket's error without the address asked: it holds the workspace's token.
pub fn without_address(e: &str) -> String {
    if e.contains("://") || e.contains("token=") || e.contains("xox") { "the connection failed".into() } else { e.to_string() }
}

/// The session's cookie as sent: Slack gives `d` already URL-encoded, a copy of it may not be.
pub fn cookie_value(d: &str) -> String {
    let d = d.trim().trim_start_matches("d=").trim_matches('"');
    if d.contains('%') || !d.contains(['+', '/', '=']) {
        return d.to_string();
    }
    d.replace('+', "%2B").replace('/', "%2F").replace('=', "%3D")
}

/// Sends a request and reads its JSON.
pub async fn json(rb: wreq::RequestBuilder) -> R<Value> {
    let resp = rb.send().await.map_err(|e| SlackError::Network(without_url(e)))?;
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let body = crate::chrome_net::body_capped(resp, MAX_JSON).await.map_err(SlackError::Network)?;
    if status == 429 {
        return Err(SlackError::RateLimited(crate::client_id::retry_after(&headers)));
    }
    let v: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) if status >= 400 => return Err(SlackError::Server(status)),
        Err(e) => return Err(SlackError::Decode(e.to_string())),
    };
    match v["error"].as_str().filter(|_| v["ok"].as_bool() != Some(true)) {
        Some(code) => match refusal(code) {
            SlackError::RateLimited(None) => Err(SlackError::RateLimited(crate::client_id::retry_after(&headers))),
            e => Err(e),
        },
        None if status >= 400 => Err(SlackError::Server(status)),
        None if v["ok"].as_bool() == Some(false) => Err(SlackError::Refused("unknown".into())),
        None => Ok(v),
    }
}

/// A network error's words without the address asked (it can hold a token).
pub fn without_url(e: wreq::Error) -> String {
    e.without_uri().to_string()
}

/// Calls a method of the web API with a workspace's token.
pub async fn call(http: &wreq::Client, hosts: &Hosts, cookie: &str, token: &str, method: &str, args: &[(&str, String)]) -> R<Value> {
    let url = format!("{}/{method}", hosts.api);
    let mut form: Vec<(&str, String)> = vec![];
    if !token.is_empty() {
        form.push(("token", token.to_string()));
    }
    form.extend(args.iter().cloned());
    // What the web client adds to each of its calls.
    form.extend([("_x_mode", "online".to_string()), ("_x_sonic", "true".into()), ("_x_app_name", "client".into())]);
    let rb = crate::chrome_net::fetch(http.post(&url), &http::Method::POST, &url, "https://app.slack.com/", None).header("cookie", format!("d={cookie}")).form(&form);
    json(rb).await
}

/// The client's requests: no redirect followed (they are looked at), a limit in time.
pub fn client(browser: Browser) -> wreq::Client {
    crate::chrome_net::client(browser).redirect(wreq::redirect::Policy::none()).timeout(Duration::from_secs(40)).build().expect("http client")
}

/// A Slack time ("1700000000.000100"), also its messages' ID, in milliseconds.
pub fn ms(ts: &str) -> i64 {
    let (s, f) = ts.split_once('.').unwrap_or((ts, ""));
    let frac: i64 = f.chars().chain("000".chars()).take(3).collect::<String>().parse().unwrap_or(0);
    s.parse::<i64>().unwrap_or(0) * 1000 + frac
}

/// Whether `ts` is a message's time as Slack writes it.
pub fn is_ts(ts: &str) -> bool {
    ts.split_once('.').is_some_and(|(a, b)| a.len() >= 10 && b.len() == 6 && a.bytes().chain(b.bytes()).all(|c| c.is_ascii_digit()))
}

/// Pictures anyone can read (faces, emoji, workspace icons).
pub fn is_cdn(url: &str) -> bool {
    crate::cdn::on(url, &["slack-edge.com"])
}

/// Files of a workspace: read with its token and the session's cookie.
pub fn is_files(url: &str) -> bool {
    crate::cdn::https_host(url).is_some_and(|h| h == "files.slack.com" || h == "files-origin.slack.com" || h == "slack-files.com")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_refusals() {
        assert_eq!(ms("1700000000.000100"), 1_700_000_000_000);
        assert_eq!(ms("1700000000.123400"), 1_700_000_000_123);
        assert_eq!(ms("0"), 0);
        assert!(is_ts("1700000000.000100") && !is_ts("pending-1") && !is_ts("1700000000.000100/1") && !is_ts("0"));
        assert_eq!(refusal("invalid_auth"), SlackError::LoggedOut("invalid_auth".into()));
        assert_eq!(refusal("ratelimited"), SlackError::RateLimited(None));
        assert_eq!(refusal("is_archived").to_string(), "This channel is archived.");
        assert_eq!(refusal("odd_code").to_string(), "Slack refused (odd_code)");
        assert_eq!(retry_wait(&SlackError::RateLimited(Some(Duration::from_secs(7))), 0), Some(Duration::from_secs(7)));
        assert_eq!(retry_wait(&refusal("is_archived"), 0), None);
        // A write is sent again only when Slack said it did nothing of it, and soon.
        let wait = |s| SlackError::RateLimited(Some(Duration::from_secs(s)));
        assert_eq!(write_wait(&wait(2), 0), Some(Duration::from_secs(2)));
        assert_eq!((write_wait(&wait(2), 2), write_wait(&wait(600), 0), write_wait(&SlackError::Server(503), 0), write_wait(&SlackError::Network("x".into()), 0)), (None, None, None, None));
    }

    #[test]
    fn a_socket_s_error_never_holds_the_token() {
        let e = "client error (Connect) for uri (https://wss-primary.slack.com/?token=xoxc-1-2)";
        assert_eq!(without_address(e), "the connection failed");
        assert_eq!(without_address("the server did not answer in time"), "the server did not answer in time");
    }

    #[test]
    fn the_cookie_is_sent_encoded_once() {
        assert_eq!(cookie_value("xoxd-a%2Bb%3D"), "xoxd-a%2Bb%3D");
        assert_eq!(cookie_value("xoxd-a+b/c="), "xoxd-a%2Bb%2Fc%3D");
        assert_eq!(cookie_value(" d=xoxd-abc "), "xoxd-abc");
    }

    #[test]
    fn only_slack_s_own_hosts() {
        assert!(is_files("https://files.slack.com/files-pri/T1-F1/a.png"));
        assert!(!is_files("https://files.slack.com.evil.example/a.png"));
        assert!(!is_files("https://evil.example/?files.slack.com"));
        assert!(is_cdn("https://avatars.slack-edge.com/a.png") && is_cdn("https://emoji.slack-edge.com/T1/x/1.png"));
        assert!(!is_cdn("https://files.slack.com/a.png") && !is_cdn("http://a.slack-edge.com/a.png"));
    }
}
