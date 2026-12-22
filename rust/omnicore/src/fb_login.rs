//! Messenger's login, typed in Mosaik's own screens: messenger.com's classic password form
//! (the password encrypted as its page does, `#PWD_BROWSER:5`), then, when the account asks
//! for it, the login code of the classic checkpoint form, and "save this browser". Anything
//! else (a review of the login, a captcha, a new Meta page) goes on in Meta's own page,
//! which receives this login's cookies.
//!
//! The result is the session's cookies (c_user, xs, datr…) for messenger.com, as the Messenger
//! client expects them; a checkpoint that ends on facebook.com gives facebook.com's.
//!
//! Observed 26 Nov. 2026 on messenger.com with a made-up account: `GET /` (a `login_form`
//! with jazoest, lsd, initial_request_id, timezone, lgndim, lgnrnd, lgnjs; the key in
//! `"keyId":19,"publicKey":"…"` handed to `MWLoginEncryptPasswordOnSubmit`), then
//! `POST /login/password/` with `pass` = the encrypted password; a refused login comes back
//! as the same page with the error in `._3403`. facebook.com's own login page is now a
//! Relay mutation (CAA), which this module does not drive.
//!
//! Self-contained: the Messenger integrator calls `FbLogin::start`, `FbLogin::code`, and
//! reads `Step::Done`.

use std::sync::{Arc, Mutex};

use wreq::cookie::Jar;
use url::Url;
use wreq::redirect;

pub const HOME: &str = "https://www.messenger.com/";
const UA: &str = crate::client_id::CHROME_LINUX_UA;
const HOPS: usize = 10;

#[derive(Debug, PartialEq)]
pub enum Step {
    /// Logged in: `cookies` is a Cookie header for `domain` (messenger.com or facebook.com).
    Done { domain: String, cookies: String },
    /// The account wants a login code (authenticator app, text message, or a backup code).
    Code,
    /// Only Meta's page can go on: open `url` with these cookies (name, value, domain).
    Web { url: String, cookies: Vec<(String, String, String)>, reason: String },
}

/// One HTML form: where it goes and what it sends.
#[derive(Debug, PartialEq, Clone, Default)]
pub struct Form {
    pub action: String,
    pub fields: Vec<(String, String)>,
    /// The names of the text inputs, in order (email, pass, approvals_code…).
    pub inputs: Vec<String>,
    pub id: String,
}

/// What a page of the login says.
#[derive(Debug, PartialEq)]
pub enum Page {
    /// The password form again, with Meta's error.
    Refused(String),
    /// The checkpoint form that asks for the login code.
    CodeForm(Form),
    /// "Save this browser?"
    SaveDevice(Form),
    Unknown,
}

/// The login form and the page's password key.
#[derive(Debug, PartialEq)]
pub struct LoginPage {
    pub form: Form,
    pub key_id: u8,
    pub public_key: String,
}

fn decode(s: &str) -> String {
    s.replace("&quot;", "\"").replace("&#039;", "'").replace("&#x27;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// The value of `name="…"` in one tag.
fn attr(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(i) = rest.find(name) {
        let before = rest[..i].chars().last();
        let after = &rest[i + name.len()..];
        if matches!(before, Some(' ' | '\n' | '\t')) && after.starts_with("=\"") {
            return Some(decode(after[2..].split('"').next()?));
        }
        rest = after;
    }
    None
}

/// Every `<tag …>` in `html`.
fn tags<'a>(html: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}");
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find(&open) {
        let t = &rest[i..];
        let Some(end) = t.find('>') else { break };
        if t[open.len()..].starts_with([' ', '>', '\n']) {
            out.push(&t[..=end]);
        }
        rest = &t[end..];
    }
    out
}

/// The forms of a page, with their hidden fields, named buttons and text inputs.
pub fn parse_forms(html: &str) -> Vec<Form> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(i) = rest.find("<form") {
        let t = &rest[i..];
        let end = t.find("</form>").unwrap_or(t.len());
        let body = &t[..end];
        let head = tags(body, "form").into_iter().next().unwrap_or_default();
        let mut f = Form { action: attr(head, "action").unwrap_or_default(), id: attr(head, "id").unwrap_or_default(), ..Default::default() };
        for input in tags(body, "input") {
            let Some(name) = attr(input, "name") else { continue };
            match attr(input, "type").unwrap_or_else(|| "text".into()).as_str() {
                "hidden" => f.fields.push((name, attr(input, "value").unwrap_or_default())),
                "submit" | "checkbox" | "radio" | "button" | "image" => {}
                _ => f.inputs.push(name),
            }
        }
        // The first named submit button is what a click would send.
        if let Some(b) = tags(body, "button").into_iter().find(|b| attr(b, "name").is_some() && attr(b, "type").as_deref() != Some("button")) {
            f.fields.push((attr(b, "name").unwrap_or_default(), attr(b, "value").unwrap_or_default()));
        }
        out.push(f);
        rest = &t[end.min(t.len())..];
        if end == t.len() {
            break;
        }
    }
    out
}

/// messenger.com's login page: its form and key.
pub fn parse_login_page(html: &str) -> Option<LoginPage> {
    let form = parse_forms(html).into_iter().find(|f| f.id == "login_form" || f.action.contains("/login/password"))?;
    let i = html.find("\"keyId\":")? + 8;
    let key_id = html[i..].split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
    let j = html[i..].find("\"publicKey\":\"")? + i + 13;
    let public_key = html[j..].split('"').next()?.to_string();
    if public_key.len() != 64 || !public_key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(LoginPage { form, key_id, public_key })
}

/// The text of the error box of a refused login (`<div class="_3403 …"><div>Title</div><div>Text…`).
pub fn login_error(html: &str) -> Option<String> {
    let i = html.find("class=\"_3403")?;
    let box_ = &html[i..];
    // Cut on a character (the answer is in the user's language).
    let box_ = box_.find("</div></div>").map_or_else(|| crate::client_id::head(box_, 2000), |e| &box_[..e + 6]);
    let mut text = String::new();
    let mut in_tag = false;
    for c in box_[box_.find('>')? + 1..].chars() {
        match c {
            '<' => {
                in_tag = true;
                if !text.ends_with(' ') && !text.is_empty() {
                    text.push(' ');
                }
            }
            '>' => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = decode(text.split_whitespace().collect::<Vec<_>>().join(" ").trim());
    (!text.is_empty()).then_some(text)
}

/// What a page of the login asks.
pub fn classify(html: &str) -> Page {
    let forms = parse_forms(html);
    if let Some(f) = forms.iter().find(|f| f.inputs.iter().any(|n| n == "approvals_code")) {
        return Page::CodeForm(f.clone());
    }
    if let Some(f) = forms.iter().find(|f| html_has_radio(html, "name_action_selected") && f.fields.iter().any(|(k, _)| k == "nh" || k == "fb_dtsg")) {
        return Page::SaveDevice(f.clone());
    }
    if forms.iter().any(|f| f.id == "login_form" || f.action.contains("/login/password")) {
        return Page::Refused(login_error(html).unwrap_or_default());
    }
    Page::Unknown
}

fn html_has_radio(html: &str, name: &str) -> bool {
    tags(html, "input").iter().any(|t| attr(t, "name").as_deref() == Some(name))
}

/// The fields of the password form: its hidden fields, the e-mail and the encrypted password.
pub fn password_fields(page: &LoginPage, email: &str, enc_password: &str, ts: u64) -> Vec<(String, String)> {
    let mut f: Vec<(String, String)> = page.form.fields.iter().filter(|(k, _)| k != "lgnjs" && k != "login" && !k.is_empty()).cloned().collect();
    f.push(("lgnjs".into(), ts.to_string()));
    f.push(("email".into(), email.trim().to_string()));
    f.push(("pass".into(), enc_password.to_string()));
    f.push(("login".into(), "1".into()));
    f.push(("persistent".into(), "1".into()));
    f
}

/// A refusal in our own words when it's the usual one, else Meta's text.
fn refusal(text: &str) -> String {
    let t = text.to_lowercase();
    if t.is_empty() || t.contains("incorrect") || t.contains("wrong") || t.contains("doesn't match") || t.contains("not associated") {
        "The email, phone number or password is incorrect.".into()
    } else {
        text.to_string()
    }
}

fn session(header: &str) -> bool {
    let has = |n: &str| header.split(';').any(|p| p.trim().split_once('=').is_some_and(|(k, v)| k == n && !v.is_empty()));
    has("c_user") && has("xs")
}

fn meta_host(u: &Url) -> bool {
    u.scheme() == "https" && u.host_str().is_some_and(|h| h == "messenger.com" || h.ends_with(".messenger.com") || h == "facebook.com" || h.ends_with(".facebook.com"))
}

/// One login attempt with its own cookies.
pub struct FbLogin {
    http: wreq::Client,
    jar: Arc<Jar>,
    pending: Mutex<Option<(Url, Form)>>,
    last: Mutex<Url>,
}

impl Default for FbLogin {
    fn default() -> Self {
        Self::new()
    }
}

impl FbLogin {
    pub fn new() -> Self {
        let jar = Arc::new(Jar::default());
        let http = crate::chrome_net::client_for(UA)
            .cookie_provider(jar.clone())
            .redirect(redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("http client");
        Self { http, jar, pending: Mutex::new(None), last: Mutex::new(Url::parse(HOME).expect("home")) }
    }

    fn cookies_of(&self, domain: &str) -> String {
        let url = Url::parse(&format!("https://www.{domain}/")).expect("url");
        crate::chrome_net::cookie_header(&self.jar, url.as_str())
    }

    fn done(&self) -> Option<Step> {
        ["messenger.com", "facebook.com"].into_iter().find_map(|d| {
            let c = self.cookies_of(d);
            session(&c).then(|| Step::Done { domain: d.into(), cookies: c })
        })
    }

    fn web(&self, reason: &str) -> Step {
        let url = self.last.lock().unwrap().to_string();
        let mut cookies = Vec::new();
        for d in ["messenger.com", "facebook.com"] {
            for (k, v) in crate::ig_login::cookie_pairs(&self.cookies_of(d)) {
                cookies.push((k, v, d.to_string()));
            }
        }
        Step::Web { url, cookies, reason: reason.into() }
    }

    fn request(&self, method: wreq::Method, url: &Url, referer: Option<&Url>) -> wreq::RequestBuilder {
        let same = referer.is_some_and(|r| r.host_str() == url.host_str());
        let site = if referer.is_none() { "none" } else if same { "same-origin" } else { "cross-site" };
        let mut r = crate::chrome_net::navigate(self.http.request(method, url.as_str()), site).header("accept-language", crate::client_id::accept_language());
        if let Some(r0) = referer {
            r = r.header("referer", r0.as_str()).header("origin", r0.origin().ascii_serialization());
        }
        r
    }

    /// Sends one request and follows redirects and the steps this module knows, up to a page
    /// that needs the user (or the session).
    async fn follow(&self, mut req: wreq::RequestBuilder, mut url: Url) -> Result<Step, String> {
        for _ in 0..HOPS {
            let r = req.send().await.map_err(|e| format!("Messenger can't be reached ({e})."))?;
            *self.last.lock().unwrap() = url.clone();
            if let Some(done) = self.done() {
                return Ok(done);
            }
            if r.status().is_redirection() {
                let Some(next) = r.headers().get("location").and_then(|l| l.to_str().ok()).and_then(|l| url.join(l).ok()) else {
                    return Ok(self.web("redirect without location"));
                };
                if !meta_host(&next) {
                    return Ok(self.web("redirect off Meta"));
                }
                req = self.request(wreq::Method::GET, &next, Some(&url));
                url = next;
                continue;
            }
            if r.status().as_u16() == 429 {
                return Err("Messenger asks to wait a few minutes before trying again.".into());
            }
            let html = r.text().await.unwrap_or_default();
            match classify(&html) {
                Page::Refused(text) => return Err(refusal(&text)),
                Page::CodeForm(f) => {
                    *self.pending.lock().unwrap() = Some((url.clone(), f));
                    return Ok(Step::Code);
                }
                Page::SaveDevice(f) => {
                    // The form posts (its hidden fields with it) only to Meta, as redirects go.
                    let Ok(action) = url.join(&f.action) else { return Ok(self.web("bad form")) };
                    if !meta_host(&action) {
                        return Ok(self.web("form to another site"));
                    }
                    let mut fields = f.fields.clone();
                    fields.push(("name_action_selected".into(), "save_device".into()));
                    req = self.request(wreq::Method::POST, &action, Some(&url)).form(&fields);
                    url = action;
                }
                Page::Unknown => return Ok(self.web("unknown page")),
            }
        }
        Ok(self.web("too many steps"))
    }

    /// The e-mail (or phone number) and password.
    pub async fn start(&self, email: &str, password: &str) -> Result<Step, String> {
        if email.trim().is_empty() || password.is_empty() {
            return Err("Enter your email or phone number and your password.".into());
        }
        let home = Url::parse(HOME).expect("home");
        let html = self
            .request(wreq::Method::GET, &home, None)
            .send()
            .await
            .map_err(|e| format!("Messenger can't be reached ({e})."))?
            .text()
            .await
            .map_err(|e| e.to_string())?;
        let Some(page) = parse_login_page(&html) else { return Ok(self.web("no login form")) };
        let ts = crate::pwenc::now();
        let enc = crate::pwenc::encrypt_password("#PWD_BROWSER", "5", page.key_id, &page.public_key, password, ts)?;
        let action = home.join(if page.form.action.is_empty() { "/login/password/" } else { &page.form.action }).map_err(|e| e.to_string())?;
        if !meta_host(&action) {
            return Ok(self.web("form off Meta"));
        }
        let req = self.request(wreq::Method::POST, &action, Some(&home)).form(&password_fields(&page, email, &enc, ts));
        self.follow(req, action).await
    }

    /// The login code the checkpoint asked for.
    pub async fn code(&self, code: &str) -> Result<Step, String> {
        let Some((page, form)) = self.pending.lock().unwrap().clone() else { return Ok(self.web("no code asked")) };
        let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        if code.is_empty() {
            return Err("Enter the code.".into());
        }
        let Ok(action) = page.join(&form.action) else { return Ok(self.web("bad form")) };
        if !meta_host(&action) {
            return Ok(self.web("form off Meta"));
        }
        let mut fields = form.fields.clone();
        fields.push(("approvals_code".into(), code));
        let req = self.request(wreq::Method::POST, &action, Some(&page)).form(&fields);
        match self.follow(req, action).await? {
            // The same form again: the code was refused.
            Step::Code => Err("This code isn't right. Check it and try again.".into()),
            s => Ok(s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shaped like messenger.com's page of 26 Nov. 2026, with made-up values.
    fn login_html(error: &str) -> String {
        let pk = "0f".repeat(32);
        format!(
            r#"<html><form id="login_form" action="/login/password/" method="post"><input type="hidden" name="jazoest" value="22492" autocomplete="off"><input type="hidden" name="lsd" value="AVq_lsd" autocomplete="off">{error}<div id="loginform"><input type="hidden" autocomplete="off" id="initial_request_id" name="initial_request_id" value="Ab_c" /><input type="hidden" autocomplete="off" name="timezone" value="" id="u_0_1" /><input type="hidden" name="lgnjs" value="n" /><input type="hidden" name="lgnrnd" value="082525_o7IK" /><input type="text" class="inputtext" name="email" id="email" /><input type="password" name="pass" id="pass" /><button value="1" class="_42ft" id="loginbutton" name="login" type="submit">Continue</button><input type="checkbox" value="1" name="persistent" /><input type="hidden" name="default_persistent" value="" /></div></form><script>["init",[{{"form":{{"__m":"__elem_1"}},"keyId":19,"publicKey":"{pk}"}}]]</script></html>"#
        )
    }

    #[test]
    fn login_page() {
        let p = parse_login_page(&login_html("")).expect("page");
        assert_eq!(p.key_id, 19);
        assert_eq!(p.public_key, "0f".repeat(32));
        assert_eq!(p.form.action, "/login/password/");
        let names: Vec<&str> = p.form.fields.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["jazoest", "lsd", "initial_request_id", "timezone", "lgnjs", "lgnrnd", "default_persistent", "login"]);
        assert_eq!(p.form.inputs, ["email", "pass"]);
        let f = password_fields(&p, " a@b.c ", "#PWD_BROWSER:5:1:x", 1);
        assert!(f.contains(&("email".into(), "a@b.c".into())));
        assert!(f.contains(&("pass".into(), "#PWD_BROWSER:5:1:x".into())));
        assert!(f.contains(&("lgnjs".into(), "1".into())));
        assert_eq!(f.iter().filter(|(k, _)| k == "lgnjs").count(), 1);
        assert!(parse_login_page("<html>no form</html>").is_none());
    }

    #[test]
    fn refused() {
        let box_ = r#"<div class="_3403 _3404"><div>Incorrect Email</div><div>The email you entered isn&#039;t connected to an account. <a href="https://facebook.com/login/identify/">Find your account and log in.</a></div></div>"#;
        let html = login_html(box_);
        assert_eq!(login_error(&html).as_deref(), Some("Incorrect Email The email you entered isn't connected to an account. Find your account and log in."));
        let Page::Refused(t) = classify(&html) else { panic!() };
        assert_eq!(refusal(&t), "The email, phone number or password is incorrect.");
        assert_eq!(refusal("You're Temporarily Blocked"), "You're Temporarily Blocked");
    }

    /// A long refusal without its usual end, in another language: cut between two characters.
    #[test]
    fn a_refusal_is_never_cut_inside_a_character() {
        for pad in 0..3 {
            let html = format!("<div class=\"_3403\">{}{}", "x".repeat(pad), "é€".repeat(900));
            assert!(login_error(&html).unwrap().contains("é€"));
        }
        assert_eq!(login_error("<div class=\"_3403"), None);
    }

    #[test]
    fn checkpoint_forms() {
        let code = r#"<form method="post" action="/checkpoint/?next=https%3A%2F%2Fwww.messenger.com%2F&amp;x=1"><input type="hidden" name="fb_dtsg" value="d" /><input type="hidden" name="nh" value="n" /><input type="text" name="approvals_code" autocomplete="one-time-code" /><button type="submit" name="submit[Submit Code]" value="Submit Code">Submit</button></form>"#;
        let Page::CodeForm(f) = classify(code) else { panic!() };
        assert_eq!(f.action, "/checkpoint/?next=https%3A%2F%2Fwww.messenger.com%2F&x=1");
        assert_eq!(f.fields, vec![("fb_dtsg".into(), "d".into()), ("nh".into(), "n".into()), ("submit[Submit Code]".into(), "Submit Code".into())]);
        let save = r#"<form method="post" action="/checkpoint/"><input type="hidden" name="nh" value="n" /><input type="radio" name="name_action_selected" value="save_device" checked /><input type="radio" name="name_action_selected" value="dont_save" /><button type="submit" name="submit[Continue]" value="Continue">Continue</button></form>"#;
        assert!(matches!(classify(save), Page::SaveDevice(_)));
        assert_eq!(classify("<html><form action=\"/checkpoint/\"><input type=\"hidden\" name=\"x\" value=\"1\"></form></html>"), Page::Unknown);
    }

    #[test]
    fn hosts_and_session() {
        assert!(meta_host(&Url::parse("https://www.facebook.com/checkpoint/").unwrap()));
        assert!(meta_host(&Url::parse("https://www.messenger.com/").unwrap()));
        assert!(!meta_host(&Url::parse("https://facebook.com.evil.example/").unwrap()));
        assert!(!meta_host(&Url::parse("http://www.messenger.com/").unwrap()));
        assert!(session("datr=1; c_user=5; xs=2%3Aa"));
        assert!(!session("datr=1; c_user=5"));
        assert_eq!(attr(r#"<input data-name="no" name="yes">"#, "name").as_deref(), Some("yes"));
    }

    /// Against messenger.com with a made-up account (no real credentials).
    /// `cargo test --lib live_ -- --ignored`.
    #[test]
    #[ignore]
    fn live_made_up_account_is_refused() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let r = rt.block_on(FbLogin::new().start("mosaik.probe.zz9q8x7w@example.com", "not-a-real-password-1"));
        assert_eq!(r, Err("The email, phone number or password is incorrect.".to_string()));
    }
}
