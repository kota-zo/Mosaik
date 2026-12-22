//! Logging in to Slack: the workspaces and tokens behind a session's cookie, and the login by
//! e-mail code, as slack.com/signin does it.

use serde_json::Value;

use super::api::{self, Hosts, R, SlackError};

/// A workspace the session is signed in to.
#[derive(Clone, Default, PartialEq)]
pub struct Workspace {
    pub id: String,
    pub token: String,
    pub name: String,
    pub url: String,
    /// The user's ID there.
    pub user: String,
}

/// Their names only: a token or a login code never goes in a log.
impl std::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Workspace({})", self.id)
    }
}

impl std::fmt::Debug for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Place({})", self.id)
    }
}

/// Every "xoxc-…" token of a text.
fn tokens_in(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for (i, _) in text.match_indices("xoxc-") {
        let t: String = text[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        if t.len() > 12 && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// The team ID a client page's address names ("https://app.slack.com/client/T…/C…").
pub fn team_of_url(url: &str) -> Option<String> {
    let rest = url.split_once("app.slack.com/client/")?.1;
    let id: String = rest.chars().take_while(char::is_ascii_alphanumeric).collect();
    (id.len() > 6 && (id.starts_with('T') || id.starts_with('E'))).then_some(id)
}

/// The workspace site an address is on ("https://acme.slack.com/ssb/redirect" → its host).
fn site_of_url(url: &str) -> Option<String> {
    let h = crate::cdn::https_host(url)?;
    (h.ends_with(".slack.com") && !matches!(h.as_str(), "app.slack.com" | "www.slack.com" | "files.slack.com" | "edgeapi.slack.com")).then(|| format!("https://{h}"))
}

/// The workspaces of the web client's own settings (`localConfig_v2`).
fn from_config(config: &str) -> Vec<Workspace> {
    let Ok(v) = serde_json::from_str::<Value>(config) else { return vec![] };
    let mut out: Vec<Workspace> = v["teams"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(id, t)| Workspace {
            id: id.clone(),
            token: t["token"].as_str().unwrap_or_default().into(),
            name: t["name"].as_str().unwrap_or_default().into(),
            url: t["url"].as_str().unwrap_or_default().into(),
            user: t["user_id"].as_str().unwrap_or_default().into(),
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

/// Asks Slack for the tokens of the cookie's workspaces, as the web client does when it
/// opens (`teams`: those wanted, none for what Slack gives).
pub async fn ask_tokens(http: &wreq::Client, hosts: &Hosts, cookie: &str, teams: &[String]) -> R<Vec<Workspace>> {
    let list = teams.join(",");
    let back = teams.first().map(|t| format!("/client/{t}")).unwrap_or_else(|| "/client".into());
    let url = format!("{}/auth", hosts.app);
    let rb = http.get(&url).query(&[("app", "client"), ("return_to", back.as_str()), ("teams", list.as_str()), ("response_type", "json")]);
    let rb = crate::chrome_net::fetch(rb, &http::Method::GET, &url, "https://app.slack.com/", None).header("cookie", format!("d={cookie}"));
    let resp = rb.send().await.map_err(|e| SlackError::Network(api::without_url(e)))?;
    let status = resp.status().as_u16();
    let body = crate::chrome_net::body_capped(resp, 8 << 20).await.map_err(SlackError::Network)?;
    let body = String::from_utf8_lossy(&body).into_owned();
    let mut found = from_config(&body);
    found.retain(|w| w.token.starts_with("xoxc-"));
    if found.is_empty() {
        found = tokens_in(&body).into_iter().map(|token| Workspace { token, ..Default::default() }).collect();
    }
    if found.is_empty() {
        return Err(match status {
            500.. => SlackError::Server(status),
            _ => SlackError::LoggedOut("no token".into()),
        });
    }
    Ok(found)
}

/// The token a workspace's own page holds.
async fn token_of_site(http: &wreq::Client, cookie: &str, site: &str) -> R<Vec<Workspace>> {
    let rb = crate::chrome_net::navigate(http.get(format!("{site}/messages")), "none").header("cookie", format!("d={cookie}"));
    let resp = rb.send().await.map_err(|e| SlackError::Network(api::without_url(e)))?;
    let body = crate::chrome_net::body_capped(resp, 16 << 20).await.map_err(SlackError::Network)?;
    Ok(tokens_in(&String::from_utf8_lossy(&body)).into_iter().map(|token| Workspace { token, url: site.to_string(), ..Default::default() }).collect())
}

/// What a workspace says of the session: its ID, name, address, the user's ID.
pub(super) async fn check(http: &wreq::Client, hosts: &Hosts, cookie: &str, w: &Workspace) -> R<Workspace> {
    let v = api::call(http, hosts, cookie, &w.token, "auth.test", &[]).await?;
    let s = |k: &str, or: &str| v[k].as_str().filter(|x| !x.is_empty()).unwrap_or(or).to_string();
    // In an organisation, the token is the organisation's.
    let id = if w.id.starts_with('E') { w.id.clone() } else { s("team_id", &w.id) };
    let out = Workspace { id, token: w.token.clone(), name: s("team", &w.name), url: s("url", &w.url), user: s("user_id", &w.user) };
    if out.id.is_empty() || out.user.is_empty() {
        return Err(SlackError::Decode("no workspace".into()));
    }
    Ok(out)
}

/// Every workspace the cookie is signed in to, checked: from the web client's settings when
/// the login page had them, else from Slack (the page's address names one of them).
pub async fn workspaces(http: &wreq::Client, hosts: &Hosts, cookie: &str, config: &str, page: &str) -> R<Vec<Workspace>> {
    let mut found = from_config(config);
    if let Some(id) = team_of_url(page).filter(|id| !found.iter().any(|w| w.id == *id)) {
        found.push(Workspace { id, ..Default::default() });
    }
    let mut last = SlackError::LoggedOut("no workspace".into());
    let missing: Vec<String> = found.iter().filter(|w| !w.token.starts_with("xoxc-")).map(|w| w.id.clone()).collect();
    if found.is_empty() || !missing.is_empty() {
        match ask_tokens(http, hosts, cookie, &missing).await {
            Ok(more) => {
                for m in more {
                    match found.iter().position(|w| w.id == m.id && !m.id.is_empty()) {
                        Some(n) => found[n].token = m.token,
                        None if !found.iter().any(|w| w.token == m.token) => found.push(m),
                        None => {}
                    }
                }
            }
            Err(e) => last = e,
        }
    }
    // The page named one workspace, its settings weren't seen: Slack says the others.
    if config.is_empty()
        && !missing.is_empty()
        && let Ok(more) = ask_tokens(http, hosts, cookie, &[]).await
    {
        for m in more {
            if !found.iter().any(|w| w.token == m.token || (!m.id.is_empty() && w.id == m.id && !w.token.is_empty())) {
                found.push(m);
            }
        }
    }
    found.retain(|w| w.token.starts_with("xoxc-"));
    if found.is_empty()
        && let Some(site) = site_of_url(page)
    {
        match token_of_site(http, cookie, &site).await {
            Ok(l) => found = l,
            Err(e) => last = e,
        }
    }
    let mut out: Vec<Workspace> = vec![];
    for w in &found {
        match check(http, hosts, cookie, w).await {
            Ok(w) if !out.iter().any(|x| x.id == w.id) => out.push(w),
            Ok(_) => {}
            // Signed out of this one only.
            Err(e) => last = e,
        }
    }
    if out.is_empty() { Err(last) } else { Ok(out) }
}

// ---- By e-mail code ----

/// The cookies Slack gives along a login: each step expects those of the ones before.
#[derive(Clone, Default)]
pub struct Jar(std::collections::BTreeMap<String, String>);

impl Jar {
    fn keep(&mut self, headers: &wreq::header::HeaderMap) {
        for c in headers.get_all(wreq::header::SET_COOKIE).iter().filter_map(|v| v.to_str().ok()) {
            self.keep_one(c);
        }
    }

    fn keep_one(&mut self, set_cookie: &str) {
        let mut parts = set_cookie.split(';');
        let Some((k, v)) = parts.next().and_then(|p| p.split_once('=')) else { return };
        let gone = v.trim().is_empty() || v.trim() == "deleted" || parts.any(|p| p.trim().eq_ignore_ascii_case("max-age=0"));
        if gone {
            self.0.remove(k.trim());
        } else {
            self.0.insert(k.trim().into(), v.trim().into());
        }
    }

    fn send(&self, rb: wreq::RequestBuilder) -> wreq::RequestBuilder {
        if self.0.is_empty() {
            return rb;
        }
        rb.header("cookie", self.0.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; "))
    }

    /// The session's own cookie, once a workspace let in.
    fn session(&self) -> Option<String> {
        self.0.get("d").cloned()
    }
}

/// A login by e-mail under way.
#[derive(Clone, Default)]
pub struct Email {
    pub address: String,
    pub jar: Jar,
    /// The workspaces found once the code was right.
    pub places: Vec<Place>,
    /// The one that asks for its two-factor code.
    pub waiting: Option<Place>,
    /// The session's cookie, once a workspace let in.
    pub cookie: String,
    pub tokens: Vec<String>,
}

/// A workspace the address can sign in to.
#[derive(Clone, Default, PartialEq)]
pub struct Place {
    pub id: String,
    pub name: String,
    code: String,
    pub sso: bool,
    pub two_factor: bool,
}

/// A step of slack.com/signin: a form sent from that page, its cookies kept in `jar`.
async fn signin(http: &wreq::Client, hosts: &Hosts, jar: &mut Jar, method: &str, args: &[(&str, &str)]) -> R<Value> {
    let url = format!("{}/{method}", hosts.api);
    let rb = crate::chrome_net::fetch(http.post(&url), &http::Method::POST, &url, "https://slack.com/signin", None);
    let resp = jar.send(rb).form(args).send().await.map_err(|e| SlackError::Network(api::without_url(e)))?;
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    jar.keep(&headers);
    let body = crate::chrome_net::body_capped(resp, 8 << 20).await.map_err(SlackError::Network)?;
    if status == 429 {
        return Err(SlackError::RateLimited(crate::client_id::retry_after(&headers)));
    }
    let v: Value = serde_json::from_slice(&body).map_err(|e| if status >= 400 { SlackError::Server(status) } else { SlackError::Decode(e.to_string()) })?;
    if v["ok"].as_bool() != Some(true) {
        return Err(api::refusal(v["error"].as_str().unwrap_or("unknown")));
    }
    Ok(v)
}

/// Slack wants proof of a person.
fn wants_browser(e: &SlackError) -> bool {
    matches!(e, SlackError::Refused(c) if c.contains("captcha") || c.contains("challenge"))
}

/// Every workspace of the address signs people in through its company's own site.
pub const SSO_ONLY: &str = "Your workspace only lets people in through its company's sign-in (SSO), which Mosaik can't do yet.";
pub const NOT_LET_IN: &str = "Slack didn't let this login through. Try again in a few minutes.";

fn said(e: SlackError) -> String {
    if wants_browser(&e) { NOT_LET_IN.into() } else { e.to_string() }
}

/// Asks Slack to send its code to an address. When Slack first wants proof of a
/// person, nothing is sent: the public key of its CAPTCHA comes back, for the user to solve it.
pub async fn send_code(http: &wreq::Client, hosts: &Hosts, e: &mut Email) -> Result<Option<String>, String> {
    // The page comes first, as in a browser: it gives the first cookies.
    let page = format!("{}/signin", hosts.api.trim_end_matches("/api"));
    match e.jar.send(crate::chrome_net::navigate(http.get(&page), "none")).send().await {
        Ok(resp) => e.jar.keep(resp.headers()),
        Err(err) => return Err(SlackError::Network(api::without_url(err)).to_string()),
    }
    let email = e.address.clone();
    let checked = match signin(http, hosts, &mut e.jar, "signup.checkEmail", &[("email", &email), ("get_info", "true")]).await {
        Err(SlackError::Refused(c)) if c == "invalid_email" => return Err("This e-mail address isn't valid.".into()),
        Err(x) if wants_browser(&x) => return captcha_key(http, hosts, &mut e.jar).await.map(Some),
        r => r.map_err(|x| x.to_string())?,
    };
    let asked = |v: &Value| v.as_bool() == Some(true) || v.as_str().is_some_and(|c| !c.is_empty());
    if asked(&checked["challenge_response"]) || asked(&checked["captcha_required"]) {
        return captcha_key(http, hosts, &mut e.jar).await.map(Some);
    }
    match confirm(http, hosts, e, "").await {
        Err(x) if wants_browser(&x) => captcha_key(http, hosts, &mut e.jar).await.map(Some),
        r => r.map(|_| None).map_err(|x| x.to_string()),
    }
}

/// The user solved the CAPTCHA: its answer goes with the address, and Slack sends its code.
/// `Some`: Slack didn't take the answer, a new one is needed.
pub async fn send_code_solved(http: &wreq::Client, hosts: &Hosts, e: &mut Email, answer: &str) -> Result<Option<String>, String> {
    match confirm(http, hosts, e, answer).await {
        Err(x) if wants_browser(&x) => captcha_key(http, hosts, &mut e.jar).await.map(Some),
        r => r.map(|_| None).map_err(|x| x.to_string()),
    }
}

async fn confirm(http: &wreq::Client, hosts: &Hosts, e: &mut Email, captcha: &str) -> R<()> {
    let locale = crate::client_id::locale();
    let mut args = vec![("email", e.address.as_str()), ("locale", locale.as_str()), ("entry_point", "signin")];
    if !captcha.is_empty() {
        args.push(("captcha_response", captcha));
    }
    signin(http, hosts, &mut e.jar, "signup.confirmEmail", &args).await.map(|_| ())
}

/// The public key Slack's CAPTCHA (Google's reCAPTCHA) is shown with.
async fn captcha_key(http: &wreq::Client, hosts: &Hosts, jar: &mut Jar) -> Result<String, String> {
    let v = signin(http, hosts, jar, "auth.captcha", &[]).await.map_err(said)?;
    // It goes into the page that shows the CAPTCHA: a key's own characters only.
    v["sitekey"].as_str().filter(|k| !k.is_empty() && k.len() < 100 && k.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))).map(str::to_string).ok_or_else(|| NOT_LET_IN.into())
}

/// The code the user got: right, it opens the list of the address's workspaces.
pub async fn check_code(http: &wreq::Client, hosts: &Hosts, e: &mut Email, code: &str) -> Result<Vec<Place>, String> {
    let code: String = code.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect();
    signin(http, hosts, &mut e.jar, "signin.confirmCode", &[("email", &e.address), ("code", &code)]).await.map_err(|x| match &x {
        SlackError::Refused(c) if c == "failed" || c.contains("code") => "This code isn't right. Check it and try again.".to_string(),
        SlackError::Refused(c) if c == "expired" => "This code has expired. Go back to get a new one.".to_string(),
        _ => said(x),
    })?;
    let v = signin(http, hosts, &mut e.jar, "signin.findWorkspaces", &[("email", &e.address)]).await.map_err(said)?;
    let places = places_of(&v);
    if places.is_empty() {
        return Err("This address isn't in any Slack workspace.".into());
    }
    Ok(places)
}

fn places_of(v: &Value) -> Vec<Place> {
    let place = |t: &Value| Place {
        id: t["id"].as_str().unwrap_or_default().into(),
        name: t["name"].as_str().unwrap_or_default().into(),
        code: t["magic_login_code"].as_str().unwrap_or_default().into(),
        sso: t["sso_required"].as_bool().unwrap_or(false),
        two_factor: t["two_factor_required"].as_bool().unwrap_or(false),
    };
    let mut out: Vec<Place> = vec![];
    let teams = v["current_teams"].as_array().into_iter().flatten().flat_map(|g| g["teams"].as_array().into_iter().flatten());
    let orgs = v["current_orgs"].as_array().into_iter().flatten().flat_map(|o| std::iter::once(&o["org"]).chain(o["teams"].as_array().into_iter().flatten()));
    for t in teams.chain(orgs) {
        let p = place(t);
        if !p.id.is_empty() && !out.iter().any(|x| x.id == p.id) {
            out.push(p);
        }
    }
    out
}

/// Signs in to every workspace that needs nothing more than the code; one that wants its
/// two-factor code is left in `waiting` when no other let in.
pub async fn enter(http: &wreq::Client, hosts: &Hosts, e: &mut Email) -> Result<(), String> {
    let open: Vec<&Place> = e.places.iter().filter(|p| !p.sso && !p.two_factor && !p.code.is_empty()).collect();
    if open.is_empty() {
        return match e.places.iter().find(|p| p.two_factor && !p.sso && !p.code.is_empty()) {
            Some(p) => {
                let p = p.clone();
                // Slack gets its code ready (one sent by text message leaves now); its answer
                // is only that a code is missing.
                let args = [("magic_token", p.code.as_str()), ("two_factor_native_supported", "1"), ("two_factor_is_backup", "0")];
                if let Err(x @ (SlackError::Network(_) | SlackError::Server(_) | SlackError::RateLimited(_))) = signin(http, hosts, &mut e.jar, "auth.loginMagic", &args).await {
                    return Err(x.to_string());
                }
                e.waiting = Some(p);
                Ok(())
            }
            None => Err(if e.places.iter().all(|p| p.sso) { SSO_ONLY } else { NOT_LET_IN }.into()),
        };
    }
    let codes = open.iter().map(|p| p.code.as_str()).collect::<Vec<_>>().join(",");
    let url = format!("{}/api/auth.loginMagicBulk", hosts.app);
    let rb = http.get(&url).query(&[("magic_tokens", codes.as_str()), ("ssb", "1")]);
    let rb = crate::chrome_net::fetch(rb, &http::Method::GET, &url, "https://slack.com/signin", None);
    let resp = e.jar.send(rb).send().await.map_err(|e| SlackError::Network(api::without_url(e)).to_string())?;
    e.jar.keep(resp.headers());
    let body = crate::chrome_net::body_capped(resp, 8 << 20).await?;
    e.tokens = tokens_in(&String::from_utf8_lossy(&body));
    e.cookie = e.jar.session().ok_or(NOT_LET_IN)?;
    Ok(())
}

/// The two-factor code of the workspace in `waiting`.
pub async fn enter_two_factor(http: &wreq::Client, hosts: &Hosts, e: &mut Email, code: &str) -> Result<(), String> {
    let p = e.waiting.clone().ok_or("This login has ended: start it again.")?;
    let code = code.trim().replace(' ', "");
    // An app's code has six digits; longer is one of the backup codes.
    let backup = if code.len() > 6 { "1" } else { "0" };
    let v = signin(http, hosts, &mut e.jar, "auth.loginMagic", &[("magic_token", &p.code), ("two_factor_native_supported", "1"), ("two_factor_is_backup", backup), ("two_factor_pin", &code)]).await.map_err(|e| match &e {
        SlackError::Refused(c) if c.contains("pin") || c.contains("two_factor") => "This code isn't right. Check it and try again.".to_string(),
        _ => said(e),
    })?;
    e.tokens = v["token"].as_str().map(str::to_string).into_iter().collect();
    e.cookie = e.jar.session().ok_or(NOT_LET_IN)?;
    e.waiting = None;
    Ok(())
}

impl Email {
    /// The tokens got on the way, as the web client's settings would give them.
    pub fn as_config(&self) -> String {
        let teams: serde_json::Map<String, Value> =
            self.places.iter().filter(|p| !p.sso && !p.two_factor).map(|p| (p.id.clone(), serde_json::json!({ "name": p.name }))).collect();
        serde_json::json!({ "teams": teams }).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_name_the_workspace() {
        assert_eq!(team_of_url("https://app.slack.com/client/T012ABCDE/C1").as_deref(), Some("T012ABCDE"));
        assert_eq!(team_of_url("https://app.slack.com/client"), None);
        assert_eq!(site_of_url("https://acme.slack.com/ssb/redirect").as_deref(), Some("https://acme.slack.com"));
        assert_eq!(site_of_url("https://acme.enterprise.slack.com/").as_deref(), Some("https://acme.enterprise.slack.com"));
        assert_eq!(site_of_url("https://app.slack.com/client/T1"), None);
        assert_eq!(site_of_url("https://acme.slack.com.evil.example/"), None);
    }

    #[test]
    fn secrets_are_never_written_out() {
        let w = Workspace { id: "T1".into(), token: "xoxc-secret".into(), ..Default::default() };
        let p = Place { id: "T1".into(), code: "z-secret".into(), ..Default::default() };
        assert_eq!(format!("{w:?} {p:?}"), "Workspace(T1) Place(T1)");
    }

    #[test]
    fn tokens_and_workspaces_are_found() {
        assert_eq!(tokens_in(r#"{"api_token":"xoxc-1234-5678-abcdef","x":"xoxc-1234-5678-abcdef"}"#), ["xoxc-1234-5678-abcdef"]);
        let l = from_config(r#"{"teams":{"T2":{"token":"xoxc-2","name":"B","url":"https://b.slack.com/","user_id":"U2"},"T1":{"name":"A"}}}"#);
        assert_eq!(l.iter().map(|w| (w.id.as_str(), w.token.as_str())).collect::<Vec<_>>(), [("T1", ""), ("T2", "xoxc-2")]);
        assert!(from_config("nope").is_empty());
        let p = places_of(&serde_json::json!({
            "current_teams": [{ "teams": [{ "id": "T1", "name": "A", "magic_login_code": "z-1" }, { "id": "T2", "name": "B", "sso_required": true }] }],
            "current_orgs": [{ "org": { "id": "E1", "name": "Org", "two_factor_required": true }, "teams": [{ "id": "T1", "name": "A" }] }],
        }));
        assert_eq!(p.iter().map(|p| (p.id.as_str(), p.sso, p.two_factor)).collect::<Vec<_>>(), [("T1", false, false), ("T2", true, false), ("E1", false, true)]);
        let mut jar = Jar::default();
        for c in ["b=1; Path=/", "x=2; Path=/", "d=xoxd-1; HttpOnly", "b=3; Path=/", "x=; Path=/"] {
            jar.keep_one(c);
        }
        assert_eq!((jar.session().as_deref(), jar.0.len(), jar.0["b"].as_str()), (Some("xoxd-1"), 2, "3"));
    }
}
