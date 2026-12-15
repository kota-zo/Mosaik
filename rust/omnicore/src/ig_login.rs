//! Instagram's web login, typed in Mosaik's own screens: the username and the password
//! (encrypted as instagram.com's page does, `#PWD_INSTAGRAM_BROWSER:10`), then the
//! two-factor code. Checkpoints ("we noticed unusual activity", e-mail or text codes,
//! captchas) and any answer this module does not know go on in Instagram's own page, which
//! receives this login's cookies so the user carries on where the server stopped.
//!
//! Endpoints (instagram.com's web client, checked 26 Nov. 2026 with a made-up account):
//! `GET /accounts/login/` (csrftoken cookie, `InstagramPasswordEncryption` key in the page),
//! `POST /api/v1/web/accounts/login/ajax/` and `.../login/ajax/two_factor/`.

use std::sync::{Arc, Mutex};

use wreq::cookie::Jar;
use serde_json::Value;

const BASE: &str = "https://www.instagram.com";
pub const LOGIN_PAGE: &str = "https://www.instagram.com/accounts/login/";

/// Where a login stands after an answer of Instagram.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Logged in: the session's cookies as a Cookie header (sessionid, csrftoken, ds_user_id…).
    Done(String),
    /// A code is needed: `totp` from an authenticator app, else a text (or WhatsApp) message.
    TwoFactor { totp: bool, sms: bool, whatsapp: bool, phone: String },
    /// Only Instagram's page can go on: open `url` with these instagram.com cookies.
    Web { url: String, cookies: Vec<(String, String)>, reason: String },
}

/// What one answer of the login endpoints says.
#[derive(Debug, PartialEq)]
pub enum Answer {
    Authenticated,
    /// Wrong username or password (`user` false: no such account).
    BadCredentials { user: bool },
    TwoFactor(TwoFactorInfo),
    Checkpoint(String),
    /// A message to show as is (wrong code, wait a few minutes…).
    Message(String),
    Unknown,
}

#[derive(Debug, PartialEq, Clone, Default)]
pub struct TwoFactorInfo {
    pub identifier: String,
    pub username: String,
    pub totp: bool,
    pub sms: bool,
    pub whatsapp: bool,
    pub phone: String,
}

/// The page's password key: (key_id, public key in hex, version).
pub fn parse_key(html: &str) -> Option<(u8, String, String)> {
    let at = html.find("\"InstagramPasswordEncryption\"").map(|i| &html[i..]).unwrap_or(html);
    let field = |name: &str| {
        let k = format!("\"{name}\":\"");
        let i = at.find(&k)? + k.len();
        Some(at[i..].split('"').next()?.to_string())
    };
    let key_id = field("key_id")?.parse().ok()?;
    let pk = field("public_key").filter(|p| p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit()))?;
    Some((key_id, pk, field("version").unwrap_or_else(|| "10".into())))
}

/// The answer of `login/ajax/` or `login/ajax/two_factor/`.
pub fn parse_answer(v: &Value) -> Answer {
    if v["authenticated"].as_bool() == Some(true) {
        return Answer::Authenticated;
    }
    if v["two_factor_required"].as_bool() == Some(true) {
        let i = &v["two_factor_info"];
        let s = |k: &str| i[k].as_str().unwrap_or_default().to_string();
        let info = TwoFactorInfo {
            identifier: s("two_factor_identifier"),
            username: s("username"),
            totp: i["totp_two_factor_on"].as_bool().unwrap_or(false),
            sms: i["sms_two_factor_on"].as_bool().unwrap_or(false),
            whatsapp: i["whatsapp_two_factor_on"].as_bool().unwrap_or(false),
            phone: s("obfuscated_phone_number"),
        };
        return if info.identifier.is_empty() { Answer::Unknown } else { Answer::TwoFactor(info) };
    }
    if let Some(url) = v["checkpoint_url"].as_str().filter(|u| !u.is_empty()) {
        return Answer::Checkpoint(url.to_string());
    }
    if v["message"].as_str() == Some("checkpoint_required") {
        return Answer::Checkpoint("/challenge/".into());
    }
    if v["status"].as_str() == Some("ok") && v["authenticated"].as_bool() == Some(false) {
        return Answer::BadCredentials { user: v["user"].as_bool().unwrap_or(true) };
    }
    match v["error_type"].as_str() {
        Some("invalid_verification_code" | "sms_code_validation_code_invalid") => {
            return Answer::Message("This code isn't right. Check it and try again.".into());
        }
        Some("rate_limit_error") => return Answer::Message("Instagram asks to wait a few minutes before trying again.".into()),
        _ => {}
    }
    match v["message"].as_str() {
        // Instagram's own sentence ("Please wait a few minutes before you try again.").
        Some(m) if v["status"].as_str() == Some("fail") && !m.is_empty() && !m.contains('_') && m.contains(' ') => Answer::Message(m.to_string()),
        _ => Answer::Unknown,
    }
}

/// The form of the first request.
pub fn login_form(username: &str, enc_password: &str) -> Vec<(&'static str, String)> {
    vec![
        ("enc_password", enc_password.to_string()),
        ("username", username.to_string()),
        ("queryParams", "{}".into()),
        ("optIntoOneTap", "false".into()),
        ("trustedDeviceRecords", "{}".into()),
    ]
}

/// The form of the code request; the method is the one the code comes from.
pub fn two_factor_form(info: &TwoFactorInfo, code: &str) -> Vec<(&'static str, String)> {
    let method = if info.totp { "3" } else if info.whatsapp && !info.sms { "6" } else { "1" };
    vec![
        ("identifier", info.identifier.clone()),
        ("username", info.username.clone()),
        ("verificationCode", code.chars().filter(|c| !c.is_whitespace()).collect()),
        ("verification_method", method.into()),
        ("queryParams", r#"{"next":"/"}"#.into()),
        ("trust_signal", "true".into()),
    ]
}

/// `a=b; c=d` → pairs.
pub fn cookie_pairs(header: &str) -> Vec<(String, String)> {
    header
        .split(';')
        .filter_map(|p| p.trim().split_once('='))
        .filter(|(k, _)| !k.is_empty())
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// One login attempt, from the username to the session; it keeps its own cookies.
pub struct IgLogin {
    http: wreq::Client,
    jar: Arc<Jar>,
    pending: Mutex<Option<TwoFactorInfo>>,
}

impl Default for IgLogin {
    fn default() -> Self {
        Self::new()
    }
}

impl IgLogin {
    pub fn new() -> Self {
        Self::new_as(crate::client_id::Browser::current(crate::client_id::network_platform(crate::ig::NET)))
    }

    /// A login made by this browser (the account's, which then uses the session).
    pub fn new_as(browser: crate::client_id::Browser) -> Self {
        let jar = Arc::new(Jar::default());
        let http = crate::chrome_net::client(browser)
            .cookie_provider(jar.clone())
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap_or_default();
        Self { http, jar, pending: Mutex::new(None) }
    }

    /// Starts the login from the device this phone's browser already is to instagram.com
    /// (ig/device.rs): `mid`, `ig_did` and `datr`, which the login page then keeps.
    pub fn seed(&self, device: &[(String, String)]) {
        let url = url::Url::parse(BASE).expect("base url");
        for (k, v) in device {
            if crate::ig::device::DEVICE_COOKIES.contains(&k.as_str()) && !v.contains([';', '\r', '\n']) {
                self.jar.add(format!("{k}={v}; Domain=.instagram.com; Path=/; Secure").as_str(), url.as_str());
            }
        }
    }

    fn cookie_header(&self) -> String {
        let url = url::Url::parse(BASE).expect("base url");
        crate::chrome_net::cookie_header(&self.jar, url.as_str())
    }

    fn csrf(&self) -> String {
        cookie_pairs(&self.cookie_header()).into_iter().find(|(k, _)| k == "csrftoken").map(|(_, v)| v).unwrap_or_default()
    }

    /// Instagram's page, carrying on with this login's cookies.
    fn web(&self, path: &str, reason: &str) -> Step {
        let url = if path.starts_with("https://") { path.to_string() } else { format!("{BASE}{path}") };
        // instagram.com itself, by its parsed host (a text prefix would let
        // "www.instagram.com.example" or "www.instagram.com@example" through with the cookies).
        let ok = url::Url::parse(&url).is_ok_and(|u| {
            u.scheme() == "https" && u.host_str() == Some("www.instagram.com") && u.username().is_empty() && u.password().is_none() && u.port().is_none()
        });
        let url = if ok { url } else { LOGIN_PAGE.to_string() };
        Step::Web { url, cookies: cookie_pairs(&self.cookie_header()), reason: reason.into() }
    }

    async fn post(&self, path: &str, form: &[(&str, String)]) -> Result<Option<Value>, String> {
        let r = self
            .http
            .post(format!("{BASE}{path}"))
            .header("x-csrftoken", self.csrf())
            .header("x-ig-app-id", crate::client_id::IG_WEB_APP_ID)
            .header("x-asbd-id", crate::client_id::IG_ASBD_ID)
            .header("x-requested-with", "XMLHttpRequest")
            .header("origin", BASE)
            .header("referer", LOGIN_PAGE)
            .header("accept-language", crate::client_id::accept_language())
            .header("sec-fetch-site", "same-origin")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-dest", "empty")
            .form(form)
            .send()
            .await
            .map_err(|e| format!("Instagram can't be reached ({e})."))?;
        if r.status().as_u16() == 429 {
            return Err("Instagram asks to wait a few minutes before trying again.".into());
        }
        // A JSON body even on 400 (checkpoints, two-factor); anything else is Unknown.
        Ok(r.json::<Value>().await.ok())
    }

    fn step(&self, a: Answer) -> Result<Step, String> {
        match a {
            Answer::Authenticated => {
                let h = self.cookie_header();
                if cookie_pairs(&h).iter().any(|(k, v)| k == "sessionid" && !v.is_empty()) {
                    Ok(Step::Done(h))
                } else {
                    Ok(self.web("/", "no session cookie"))
                }
            }
            Answer::BadCredentials { user: false } => Err("This username isn't on Instagram. Check it and try again.".into()),
            Answer::BadCredentials { .. } => Err("The username or password is incorrect.".into()),
            Answer::TwoFactor(info) => {
                let step = Step::TwoFactor { totp: info.totp, sms: info.sms, whatsapp: info.whatsapp, phone: info.phone.clone() };
                *self.pending.lock().unwrap() = Some(info);
                Ok(step)
            }
            Answer::Checkpoint(url) => Ok(self.web(&url, "checkpoint")),
            Answer::Message(m) => Err(m),
            Answer::Unknown => Ok(self.web("/accounts/login/", "unknown answer")),
        }
    }

    /// The username and password; the password only leaves encrypted with the page's key.
    pub async fn start(&self, username: &str, password: &str) -> Result<Step, String> {
        let username = username.trim().trim_start_matches('@');
        if username.is_empty() || password.is_empty() {
            return Err("Enter your username and password.".into());
        }
        let page = crate::chrome_net::navigate(self.http.get(LOGIN_PAGE), "none")
            .header("accept-language", crate::client_id::accept_language())
            .send()
            .await
            .map_err(|e| format!("Instagram can't be reached ({e})."))?
            .text()
            .await
            .map_err(|e| e.to_string())?;
        let Some((key_id, pk, version)) = parse_key(&page) else { return Ok(self.web("/accounts/login/", "no password key")) };
        if self.csrf().is_empty() {
            return Ok(self.web("/accounts/login/", "no csrftoken"));
        }
        let enc = crate::pwenc::encrypt_password("#PWD_INSTAGRAM_BROWSER", &version, key_id, &pk, password, crate::pwenc::now())?;
        match self.post("/api/v1/web/accounts/login/ajax/", &login_form(username, &enc)).await? {
            Some(v) => self.step(parse_answer(&v)),
            None => Ok(self.web("/accounts/login/", "not json")),
        }
    }

    /// The two-factor code (or a backup code).
    pub async fn two_factor(&self, code: &str) -> Result<Step, String> {
        let Some(info) = self.pending.lock().unwrap().clone() else { return Ok(self.web("/accounts/login/", "no two-factor login")) };
        if code.trim().is_empty() {
            return Err("Enter the code.".into());
        }
        match self.post("/api/v1/web/accounts/login/ajax/two_factor/", &two_factor_form(&info, code)).await? {
            // A wrong code keeps the same login: the user types it again.
            Some(v) => match parse_answer(&v) {
                Answer::BadCredentials { .. } => Err("This code isn't right. Check it and try again.".into()),
                Answer::TwoFactor(_) => Err("This code isn't right. Check it and try again.".into()),
                a => self.step(a),
            },
            None => Ok(self.web("/accounts/login/", "not json")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn key_from_page() {
        let pk = "ab".repeat(32);
        let html = format!(r#"x,["InstagramSEO",[],{{"key_id":"9"}}],["InstagramPasswordEncryption",[],{{"key_id":"3","public_key":"{pk}","version":"10"}},7339],"#);
        assert_eq!(parse_key(&html), Some((3, pk.clone(), "10".into())));
        assert_eq!(parse_key("<html>nothing</html>"), None);
        assert_eq!(parse_key(r#"["InstagramPasswordEncryption",[],{"key_id":"3","public_key":"short","version":"10"}"#), None);
    }

    #[test]
    fn answers() {
        assert_eq!(parse_answer(&json!({"user": true, "userId": "1", "authenticated": true, "status": "ok"})), Answer::Authenticated);
        // What a made-up account got on 26 Nov. 2026.
        assert_eq!(parse_answer(&json!({"user": true, "authenticated": false, "status": "ok"})), Answer::BadCredentials { user: true });
        assert_eq!(parse_answer(&json!({"user": false, "authenticated": false, "status": "ok"})), Answer::BadCredentials { user: false });
        let tf = json!({"two_factor_required": true, "two_factor_info": {"two_factor_identifier": "abc", "username": "u",
            "sms_two_factor_on": true, "totp_two_factor_on": false, "obfuscated_phone_number": "12"}, "status": "fail"});
        assert_eq!(
            parse_answer(&tf),
            Answer::TwoFactor(TwoFactorInfo { identifier: "abc".into(), username: "u".into(), sms: true, phone: "12".into(), ..Default::default() })
        );
        assert_eq!(
            parse_answer(&json!({"message": "checkpoint_required", "checkpoint_url": "/challenge/action/AX1/", "lock": false, "status": "fail"})),
            Answer::Checkpoint("/challenge/action/AX1/".into())
        );
        assert_eq!(
            parse_answer(&json!({"message": "Please wait a few minutes before you try again.", "status": "fail"})),
            Answer::Message("Please wait a few minutes before you try again.".into())
        );
        assert!(matches!(parse_answer(&json!({"message": "", "status": "fail", "error_type": "invalid_verification_code"})), Answer::Message(_)));
        assert_eq!(parse_answer(&json!({"message": "some_new_thing", "status": "fail"})), Answer::Unknown);
        assert_eq!(parse_answer(&json!({"spam": true})), Answer::Unknown);
    }

    #[test]
    fn forms() {
        let f = login_form("me", "#PWD_INSTAGRAM_BROWSER:10:1:x");
        assert_eq!(f[0], ("enc_password", "#PWD_INSTAGRAM_BROWSER:10:1:x".to_string()));
        assert!(f.contains(&("username", "me".to_string())));
        let mut info = TwoFactorInfo { identifier: "id".into(), username: "me".into(), totp: true, sms: true, ..Default::default() };
        let f = two_factor_form(&info, "123 456");
        assert!(f.contains(&("verificationCode", "123456".to_string())));
        assert!(f.contains(&("verification_method", "3".to_string())));
        info.totp = false;
        assert!(two_factor_form(&info, "1").contains(&("verification_method", "1".to_string())));
    }

    #[test]
    fn a_login_starts_from_the_kept_device() {
        let l = IgLogin::new();
        l.seed(&[("mid".into(), "M1".into()), ("ig_did".into(), "D1".into()), ("sessionid".into(), "never".into())]);
        let pairs = cookie_pairs(&l.cookie_header());
        assert!(pairs.contains(&("mid".into(), "M1".into())) && pairs.contains(&("ig_did".into(), "D1".into())));
        // Only device cookies are seeded, never a session.
        assert!(!pairs.iter().any(|(k, _)| k == "sessionid"));
    }

    #[test]
    fn web_fallback_keeps_cookies() {
        let l = IgLogin::new();
        let url = url::Url::parse(BASE).unwrap();
        l.jar.add("csrftoken=abc; Domain=.instagram.com; Path=/", url.as_str());
        let Step::Web { url, cookies, .. } = l.web("/challenge/action/AX1/", "checkpoint") else { panic!() };
        assert_eq!(url, "https://www.instagram.com/challenge/action/AX1/");
        assert_eq!(cookies, vec![("csrftoken".to_string(), "abc".to_string())]);
        // Never somewhere else than instagram.com.
        for bad in ["https://evil.example/x", "https://www.instagram.com.evil.example/x", "https://www.instagram.com@evil.example/x", "https://www.instagram.com:8443/x"] {
            let Step::Web { url, .. } = l.web(bad, "x") else { panic!() };
            assert_eq!(url, LOGIN_PAGE, "{bad}");
        }
        assert_eq!(cookie_pairs("a=1; b=2=3; ;c"), vec![("a".into(), "1".into()), ("b".into(), "2=3".into())]);
    }

    /// Against instagram.com with a made-up account (no real credentials): the encrypted
    /// password is accepted and refused as wrong. `cargo test --lib live_ -- --ignored`.
    #[test]
    #[ignore]
    fn live_made_up_account_is_refused() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let r = rt.block_on(IgLogin::new().start("mosaik_probe_zz9q8x7w", "not-a-real-password-1"));
        assert!(matches!(&r, Err(m) if m.contains("incorrect") || m.contains("isn't on Instagram")), "{r:?}");
    }
}
