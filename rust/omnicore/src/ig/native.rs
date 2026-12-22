//! A native Instagram Android client: the private API the app itself speaks
//! (`i.instagram.com`, a Bearer `IGT:2` token, a Bloks/CAA login), next to the web client in
//! `ig.rs`. It unlocks what the website cannot do (view-once media, poll results, the native
//! realtime gateway).
//!
//! This is written from the app's own calls (lab/ig-map, APK 458.0.0.58.163) and from
//! maintained reference clients read only as a specification, never copied. It is kept behind
//! its own account flag so the existing web sessions keep working while it is built.
//!
//! What is here now: the device identity, the request headers the app sends, the password
//! envelope (`pwenc::encrypt_password_native`), and the login's shape (the pre-login key
//! fetch, the credential request, and reading the `IGT:2` token out of the answer). The
//! realtime gateway, view-once media and polls build on top of this.

use serde_json::{Value, json};

use crate::engine::EngineError;
use crate::inbox::Inbox;
use crate::instagram::uuid4;

mod device;
/// The CAA/Bloks login flow, the one the app uses now (`accounts/login/` is retired).
mod caa;
/// The per-device USDID signing identity the login registers before it is allowed.
mod usdid;
/// The DM inbox, threads, sending and read receipts over the app's `direct_v2` API.
pub(crate) mod direct;
/// Photos, videos and voice messages sent in DMs (the upload, then the broadcast).
pub(crate) mod media;
/// MQTToT, the app's realtime connection's framing.
pub(crate) mod mqtt;
/// The app's realtime: live messages, receipts, reactions, typing and presence.
pub(crate) mod realtime;
/// Group chats' polls and stories' poll stickers.
pub(crate) mod polls;
/// View-once photos and videos.
pub(crate) mod visual;
/// Profiles, their tabs and highlights, the people search, following and blocking.
pub(crate) mod profile;
/// Managing chats: requests, mute, pins, "unread", groups.
pub(crate) mod threads;
/// Comments, likes and reposts of posts and reels.
pub(crate) mod social;
/// Stories, notes, the music catalogue, and publishing and deleting posts, reels and stories.
pub(crate) mod stories;
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod calls;
pub(crate) use device::Device;
pub use caa::{Pending, PendingKind};

/// The only account the live checks may write to or call: `IG_TEST_ACCOUNT` when they are built.
#[cfg(test)]
pub(crate) const TEST_ACCOUNT: &str = match option_env!("IG_TEST_ACCOUNT") {
    Some(a) => a,
    None => "test_account",
};

/// The private API the logged-in app talks to.
const API: &str = "https://i.instagram.com/api/v1/";

type R<T> = Result<T, EngineError>;

fn err(e: impl std::fmt::Display) -> EngineError {
    EngineError::msg(e.to_string())
}

// ---- What the client says it is (APK 458.0.0.58.163). ----

/// The app version string, as the User-Agent and the login params carry it.
pub const APP_VERSION: &str = "458.0.0.58.163";
/// The app's own version code (the last field of the User-Agent) — Instagram's internal build
/// number, ~1.1e9 for current releases, NOT the Android package versionCode. A value that is
/// too low makes the login answer "Your version of Instagram is out of date". Taken from the
/// 458 APK; refresh from a live capture when the app version moves.
pub const VERSION_CODE: &str = "1133011060";
/// The native app's `X-IG-App-ID` (not the web `936619743392459`). Confirmed in the 458 APK.
pub const APP_ID: &str = "567067343352427";
/// `X-IG-Capabilities` for 458 (confirmed in the APK; newer than the `3brTv10=` older clients send).
pub const CAPABILITIES: &str = "3brTv10C";
/// `X-Bloks-Version-Id`: the released Bloks bundle hash. Refresh from a live capture with the
/// app version; a stale value is the first thing to check if the Bloks login is rejected.
pub const BLOKS_VERSION_ID: &str = "8e8a63073c08f2c7e6701e497d777db5d8d7ad32a5788ce6b1094f20cad0c9f1";

/// The hardware the User-Agent describes. One fixed, plausible device per account is enough;
/// the app sends a stable device string, and it is saved with [Device]. Fields:
/// `(android_release, android_sdk, dpi, resolution, manufacturer, model, device, chipset)`.
#[derive(Clone, Copy)]
pub struct HardwareProfile {
    pub android_release: &'static str,
    pub android_sdk: u32,
    pub dpi: &'static str,
    pub resolution: &'static str,
    pub manufacturer: &'static str,
    pub model: &'static str,
    pub device: &'static str,
    pub chipset: &'static str,
}

/// A common, current device (Pixel 8 Pro) used as the default hardware the client reports.
pub const DEFAULT_HARDWARE: HardwareProfile = HardwareProfile {
    android_release: "14",
    android_sdk: 34,
    dpi: "480dpi",
    resolution: "1080x2340",
    manufacturer: "samsung",
    model: "SM-S921B",
    device: "e1s",
    chipset: "s5e9945",
};

impl HardwareProfile {
    /// The User-Agent the native app sends, e.g.
    /// `Instagram 458.0.0.58.163 Android (34/14; 480dpi; 1080x2340; samsung; SM-S921B; e1s; s5e9945; en_US; 386421837)`.
    pub fn user_agent(&self, locale: &str) -> String {
        format!(
            "Instagram {APP_VERSION} Android ({}/{}; {}; {}; {}; {}; {}; {}; {}; {VERSION_CODE})",
            self.android_sdk,
            self.android_release,
            self.dpi,
            self.resolution,
            self.manufacturer,
            self.model,
            self.device,
            self.chipset,
            locale,
        )
    }
}

/// A logged-in native session: the Bearer token and who it belongs to.
#[derive(Clone, Debug, Default)]
pub struct Session {
    /// The full `Authorization` value, `Bearer IGT:2:<base64 json>`.
    pub authorization: String,
    pub user_id: String,
    /// The web session id the token carries (instagram.com's `sessionid` cookie). instagram.com
    /// sends it to /challenge/, so a native login runs on the app's API (ig/native_sync.rs).
    #[cfg_attr(not(test), allow(dead_code))] // Read by the live check of the web only.
    pub sessionid: String,
    /// The machine id the server set (`X-MID`), kept across requests.
    pub mid: String,
    /// The `IG-U-RUR` routing hint the server set, when it did.
    pub rur: String,
}

impl Session {
    /// Reads `ds_user_id` and `sessionid` out of a `Bearer IGT:2:<base64 json>` token.
    /// The JSON after the last `:` holds `{"ds_user_id", "sessionid", "rur", ...}`.
    pub fn from_authorization(authorization: &str) -> Option<Self> {
        use base64::Engine as _;
        let token = authorization.trim();
        let b64 = token.rsplit(':').next()?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
        let v: Value = serde_json::from_slice(&bytes).ok()?;
        let user_id = v.get("ds_user_id")?.as_str()?.to_string();
        if user_id.is_empty() {
            return None;
        }
        Some(Self {
            authorization: token.to_string(),
            user_id,
            sessionid: v.get("sessionid").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
            mid: String::new(),
            rur: v.get("rur").and_then(|r| r.as_str()).unwrap_or_default().to_string(),
        })
    }
}

#[cfg(test)]
impl Session {
    /// The instagram.com cookies this session stands for (`sessionid`, `ds_user_id`), for the
    /// live check of whether the web takes it; None when the token carries no session id.
    pub fn web_cookies(&self) -> Option<Vec<(String, String)>> {
        if self.sessionid.is_empty() || self.user_id.is_empty() {
            return None;
        }
        Some(vec![("sessionid".into(), self.sessionid.clone()), ("ds_user_id".into(), self.user_id.clone())])
    }
}

/// The native client for one account slot. Reuses the slot's saved [Device]; builds its own
/// HTTP client (the native app, not a browser).
pub struct Native {
    inbox: std::sync::Arc<Inbox>,
    slot: u32,
    http: wreq::Client,
    hardware: HardwareProfile,
    device: Device,
    locale: String,
    /// One pigeon session id per client run (`x-pigeon-session-id`), as the app keeps one.
    pigeon_session: String,
}

impl Native {
    pub fn new(inbox: std::sync::Arc<Inbox>, slot: u32) -> R<Self> {
        let device = Device::load_or_make(&inbox, slot);
        let http = app_client().map_err(err)?;
        let pigeon_session = format!("UFS-{}-1", crate::instagram::uuid4());
        Ok(Self { inbox, slot, http, hardware: DEFAULT_HARDWARE, device, locale: "en_US".into(), pigeon_session })
    }

    fn skey(&self, name: &str) -> String {
        crate::accounts::slot_key("ig", self.slot, name)
    }

    /// The headers every native request carries (before the Authorization, which login adds).
    /// This matches the set the app sends: identity, locales, the pigeon session, and the signed
    /// `x-meta-usdid`. A credential request that is missing these is turned away at the edge.
    pub fn base_headers(&self) -> Vec<(&'static str, String)> {
        let now_ms = crate::inbox::now_ms();
        let raw_client_time = format!("{}.{:03}", now_ms / 1000, now_ms % 1000);
        vec![
            ("User-Agent", self.hardware.user_agent(&self.locale)),
            ("Accept", "*/*".into()),
            ("Accept-Language", self.locale.replace('_', "-")),
            ("X-IG-App-ID", APP_ID.into()),
            ("X-IG-Capabilities", CAPABILITIES.into()),
            ("X-IG-Connection-Type", "WIFI".into()),
            ("X-FB-Connection-Type", "WIFI".into()),
            ("X-IG-App-Locale", self.locale.clone()),
            ("X-IG-Device-Locale", self.locale.clone()),
            ("X-IG-Mapped-Locale", self.locale.clone()),
            ("X-IG-Device-ID", self.device.device_id.clone()),
            ("X-IG-Family-Device-ID", self.device.phone_id.clone()),
            ("X-IG-Android-ID", self.device.android_id.clone()),
            ("X-IG-Timezone-Offset", "0".into()),
            ("X-Pigeon-Session-Id", self.pigeon_session.clone()),
            ("X-Pigeon-Rawclienttime", raw_client_time),
            ("X-Bloks-Version-Id", BLOKS_VERSION_ID.into()),
            ("X-Bloks-Is-Layout-RTL", "false".into()),
            ("X-IG-WWW-Claim", "0".into()),
            ("X-Tigon-Is-Retry", "False".into()),
            ("X-FB-Client-IP", "True".into()),
            ("X-FB-Server-Cluster", "True".into()),
            ("IG-Intended-User-ID", "0".into()),
            ("X-Meta-USDID", self.device.usdid_header()),
            ("X-FB-HTTP-Engine", "Tigon/MNS/TCP".into()),
        ]
    }

    /// Fetches the password-encryption public key (and the machine id) the login needs, from the
    /// unauthenticated `launcher/sync`. Returns `(key_id, public_key, mid)`.
    pub async fn fetch_password_key(&self) -> R<(u8, String, String)> {
        let body = json!({
            "id": self.device.device_id,
            "server_config_retrieval": "1",
        })
        .to_string();
        let mut rb = self.http.post("https://i.instagram.com/api/v1/launcher/sync/");
        for (k, v) in self.base_headers() {
            rb = rb.header(k, v);
        }
        let resp = rb.form(&[("signed_body", format!("SIGNATURE.{body}"))]).send().await.map_err(err)?;
        let headers = resp.headers().clone();
        // The server returns the key in response headers; read them before the body.
        let key_id = headers
            .get("ig-set-password-encryption-key-id")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u8>().ok());
        let pub_key = headers.get("ig-set-password-encryption-pub-key").and_then(|v| v.to_str().ok()).map(|s| s.to_string());
        let mid = headers.get("ig-set-x-mid").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        let _ = resp.text().await;
        match (key_id, pub_key) {
            (Some(id), Some(key)) if !key.is_empty() => Ok((id, key, mid)),
            _ => Err(err("Instagram did not return a password-encryption key")),
        }
    }

    /// Builds the encrypted password envelope for `password` using a freshly fetched key.
    #[allow(dead_code)] // For the retired endpoint below.
    pub async fn encrypt_password(&self, password: &str) -> R<(String, String)> {
        let (key_id, pub_key, mid) = self.fetch_password_key().await?;
        let enc = crate::pwenc::encrypt_password_native(key_id, &pub_key, password, crate::pwenc::now()).map_err(err)?;
        Ok((enc, mid))
    }

    /// Logs in with a username and password. The CAA/Bloks flow is tried first (the app's
    /// current path); the retired `accounts/login/` endpoint is kept as a fallback for the day
    /// Meta reopens it. 2FA and checkpoints are reported as a typed [LoginOutcome].
    #[allow(dead_code)] // The engine calls the CAA login alone; kept for the fallback.
    pub async fn login(&self, username: &str, password: &str) -> R<LoginOutcome> {
        match self.login_caa(username, password).await {
            Ok(outcome) => Ok(outcome),
            Err(caa_err) => {
                log::warn!("instagram CAA login failed ({caa_err}); trying the legacy endpoint");
                match self.login_legacy(username, password).await {
                    Ok(outcome) => Ok(outcome),
                    // The legacy endpoint is retired; surface the CAA error, the real one.
                    Err(_) => Err(caa_err),
                }
            }
        }
    }

    /// The retired `accounts/login/` endpoint (token from the `ig-set-authorization` header).
    /// Kept as a fallback; today it answers "out of date" and the CAA flow above is used.
    #[allow(dead_code)]
    async fn login_legacy(&self, username: &str, password: &str) -> R<LoginOutcome> {
        let (enc_password, mid) = self.encrypt_password(password).await?;
        let body = json!({
            "jazoest": jazoest(&self.device.phone_id),
            "country_codes": "[{\"country_code\":\"1\",\"source\":[\"default\"]}]",
            "phone_id": self.device.phone_id,
            "enc_password": enc_password,
            "username": username,
            "adid": self.device.advertising_id,
            "guid": self.device.device_id,
            "device_id": self.device.android_id,
            "google_tokens": "[]",
            "login_attempt_count": "0",
        })
        .to_string();
        let mut rb = self.http.post("https://i.instagram.com/api/v1/accounts/login/");
        for (k, v) in self.base_headers() {
            rb = rb.header(k, v);
        }
        if !mid.is_empty() {
            rb = rb.header("X-MID", &mid);
        }
        let resp = rb.form(&[("signed_body", format!("SIGNATURE.{body}"))]).send().await.map_err(err)?;
        let status = resp.status();
        let auth = resp.headers().get("ig-set-authorization").and_then(|v| v.to_str().ok()).map(|s| s.to_string());
        let set_mid = resp.headers().get("ig-set-x-mid").and_then(|v| v.to_str().ok()).map(|s| s.to_string());
        let text = resp.text().await.map_err(err)?;
        let v: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({}));

        // Success: the token header is present (its JSON carries ds_user_id/sessionid).
        if let Some(auth) = auth.filter(|a| a.contains("IGT:2")) {
            let mut session = Session::from_authorization(&auth).ok_or_else(|| err("login token could not be read"))?;
            session.mid = set_mid.filter(|m| !m.is_empty()).unwrap_or(mid);
            if session.user_id.is_empty() {
                if let Some(pk) = v.pointer("/logged_in_user/pk").and_then(user_id_str) {
                    session.user_id = pk;
                }
            }
            if let Some(name) = v.pointer("/logged_in_user/username").and_then(|u| u.as_str()) {
                self.inbox.set_setting(&self.skey("username"), name);
            }
            self.save_session(&session);
            return Ok(LoginOutcome::Done(session));
        }

        // Known non-success shapes. This endpoint's two-factor (`accounts/two_factor_login/`)
        // is not carried on: Instagram's page takes it, as a check.
        if v.get("two_factor_required").and_then(|b| b.as_bool()).unwrap_or(false)
            || v.get("error_type").and_then(|e| e.as_str()) == Some("checkpoint_challenge_required")
            || v.get("message").and_then(|m| m.as_str()) == Some("challenge_required")
        {
            return Ok(LoginOutcome::Checkpoint { raw: v });
        }
        let msg = v.get("message").and_then(|m| m.as_str()).unwrap_or(if status.is_success() { "login failed" } else { "login rejected" });
        Err(err(format!("Instagram login: {msg}")))
    }

    /// Persists the logged-in session (its token) with the account.
    fn save_session(&self, s: &Session) {
        self.inbox.set_setting(&self.skey("native.token"), &s.authorization);
        if !s.user_id.is_empty() {
            self.inbox.set_setting(&self.skey("user_id"), &s.user_id);
        }
        if !s.mid.is_empty() {
            self.inbox.set_setting(&self.skey("native.mid"), &s.mid);
        }
        self.device.save(&self.inbox, self.slot);
    }

    /// The saved native session for this slot, if the account logged in natively before.
    pub fn saved_session(&self) -> Option<Session> {
        let token = self.inbox.setting(&self.skey("native.token")).filter(|t| !t.is_empty())?;
        let mut s = Session::from_authorization(&token)?;
        s.mid = self.inbox.setting(&self.skey("native.mid")).unwrap_or_default();
        Some(s)
    }

    /// A GET on the private API as the logged-in app (see [Self::authed_send]).
    pub(crate) async fn authed_get(&self, path: &str, query: &[(&str, String)]) -> R<Value> {
        let rb = self.http.get(format!("{API}{path}")).query(query);
        self.authed_send(path, rb).await
    }

    /// The name the realtime connection goes by: the device's, or the one of a login copied from
    /// a paired device (engine_link_move.rs).
    pub(crate) fn rt_phone(&self) -> String {
        self.inbox.setting(&self.skey("native.rt_phone")).filter(|p| p.len() == 36).unwrap_or_else(|| self.device.phone_id.clone())
    }

    /// The device's ID, the `_uuid` the app's forms carry.
    pub(crate) fn device_uuid(&self) -> String {
        self.device.device_id.clone()
    }

    /// One page of the Reels tab (`clips/connected/`): `items: [{media}]`, `paging_info:
    /// {max_id, more_available}`.
    pub(crate) async fn clips_page(&self, max_id: &str) -> R<Value> {
        let mut query: Vec<(&str, String)> = vec![];
        if !max_id.is_empty() {
            query.push(("max_id", max_id.to_string()));
        }
        let form = [("_uuid", self.device.device_id.clone()), ("container_module", "clips_viewer_clips_tab".to_string())];
        let rb = self.http.post(format!("{API}clips/connected/")).query(&query).form(&form);
        self.authed_send("clips/connected/", rb).await
    }

    /// A POST in the app's signed form, `signed_body=SIGNATURE.<json>` (the app stopped signing
    /// its bodies: the literal stays where the signature was), as the logged-in app.
    pub(crate) async fn authed_post_signed(&self, path: &str, body: &Value) -> R<Value> {
        let rb = self.http.post(format!("{API}{path}")).form(&[("signed_body", format!("SIGNATURE.{body}"))]);
        self.authed_send(path, rb).await
    }

    /// A form POST (unsigned: the direct endpoints take plain form fields) as the logged-in app.
    pub(crate) async fn authed_post_form(&self, path: &str, form: &[(&str, String)]) -> R<Value> {
        let rb = self.http.post(format!("{API}{path}")).form(form);
        self.authed_send(path, rb).await
    }

    /// Sends `rb` with the headers the app adds once logged in: the base set, the Bearer token,
    /// `IG-U-DS-User-ID`/`IG-Intended-User-ID` (the base set's "0" is the logged-out value), the
    /// machine id, and the `IG-U-RUR` routing hint and `X-IG-WWW-Claim` the server handed out.
    /// The server rotates those (and sometimes the token) through `ig-set-*` response headers;
    /// they are saved so the next request, and the next run, sends what it was last told.
    /// Returns the JSON body; a non-2xx answer or `status` other than "ok" is an error.
    pub(crate) async fn authed_send(&self, what: &str, mut rb: wreq::RequestBuilder) -> R<Value> {
        let s = self.saved_session().ok_or_else(|| err("Instagram: no native session, log in again"))?;
        // Only a value the server set through `ig-set-ig-u-rur` is sent back: the token's own
        // `rur` field is cookie-formatted, not the header's form.
        let rur = self.inbox.setting(&self.skey("native.rur")).filter(|r| !r.is_empty());
        let claim = self.inbox.setting(&self.skey("native.www_claim")).filter(|c| !c.is_empty());
        for (k, v) in self.base_headers() {
            let v = match k {
                "IG-Intended-User-ID" => s.user_id.clone(),
                "X-IG-WWW-Claim" => claim.clone().unwrap_or(v),
                _ => v,
            };
            rb = rb.header(k, v);
        }
        rb = rb.header("Authorization", &s.authorization).header("IG-U-DS-User-ID", &s.user_id);
        if !s.mid.is_empty() {
            rb = rb.header("X-MID", &s.mid);
        }
        if let Some(rur) = &rur {
            rb = rb.header("IG-U-RUR", rur);
        }
        let resp = rb.send().await.map_err(err)?;
        let status = resp.status();
        let hdr = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string).filter(|v| !v.is_empty());
        let set_rur = hdr("ig-set-ig-u-rur");
        let set_mid = hdr("ig-set-x-mid");
        let set_claim = hdr("x-ig-set-www-claim");
        let set_auth = hdr("ig-set-authorization");
        let text = resp.text().await.map_err(err)?;

        let put = |name: &str, new: Option<String>, old: Option<&str>| {
            if let Some(new) = new.filter(|n| Some(n.as_str()) != old) {
                self.inbox.set_setting(&self.skey(name), &new);
            }
        };
        put("native.rur", set_rur, rur.as_deref());
        put("native.mid", set_mid, Some(&s.mid));
        put("native.www_claim", set_claim, claim.as_deref());
        // A rotated token replaces the saved one only when it reads as this same account; an
        // empty `Bearer IGT:2:` (what a logout sends) does not parse and is ignored.
        let rotated = set_auth.filter(|a| Session::from_authorization(a).is_some_and(|n| n.user_id == s.user_id)).map(|a| a.trim().to_string());
        put("native.token", rotated, Some(&s.authorization));

        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let api_status = v.get("status").and_then(|x| x.as_str());
        if status.is_success() && api_status.is_none_or(|x| x == "ok") && v.is_object() {
            return Ok(v);
        }
        // The status goes with the message: a refused session (401/403) is told apart by it.
        let msg = match v.get("message").and_then(|m| m.as_str()).filter(|m| !m.is_empty()) {
            Some(m) if !status.is_success() => format!("{m} (HTTP {})", status.as_u16()),
            Some(m) => m.to_string(),
            None => format!("HTTP {}", status.as_u16()),
        };
        Err(err(format!("Instagram {what}: {msg}")))
    }

    #[cfg(test)]
    pub(crate) fn device_for_test(&self) -> &Device {
        &self.device
    }
}

/// An HTTP client that connects as the Android app does (Meta's Tigon over BoringSSL), not as
/// a generic Rust client: Instagram's edge turns the credential request away (an empty 429)
/// from a connection that doesn't look like the app's. TLS 1.3 only with one cipher
/// (AES-128-GCM), groups X25519 then P-256 with an X25519 share, three signature schemes, ALPN
/// h2 only, no GREASE, session tickets or OCSP; HTTP/2 SETTINGS ENABLE_PUSH=0 then
/// INITIAL_WINDOW_SIZE=163840, a connection window raised by 2031617, pseudo-headers
/// `:authority, :method, :path, :scheme`. Cookies the server sets are sent back, as the app's
/// own jar does.
fn app_client() -> Result<wreq::Client, wreq::Error> {
    use wreq::http2::{Http2Options, PseudoId, PseudoOrder, SettingId, SettingsOrder};
    use wreq::tls::{AlpnProtocol, ExtensionType as E, TlsOptions, TlsVersion};
    let tls = TlsOptions::builder()
        .alpn_protocols([AlpnProtocol::HTTP2])
        .min_tls_version(TlsVersion::TLS_1_3)
        .max_tls_version(TlsVersion::TLS_1_3)
        // BoringSSL wants one TLS 1.2 suite in the list; with TLS 1.3 as the minimum it is
        // never offered, only the TLS 1.3 one is.
        .cipher_list("TLS_AES_128_GCM_SHA256:TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256")
        .preserve_tls13_cipher_list(true)
        .curves_list("X25519:P-256")
        .sigalgs_list("ecdsa_secp256r1_sha256:ecdsa_secp384r1_sha384:rsa_pss_rsae_sha256")
        .grease_enabled(false)
        .permute_extensions(false)
        .session_ticket(false)
        .renegotiation(false)
        .enable_ocsp_stapling(false)
        .enable_signed_cert_timestamps(false)
        // The app's order of its seven extensions.
        .extension_permutation(&[
            E::SERVER_NAME,
            E::SUPPORTED_VERSIONS,
            E::SUPPORTED_GROUPS,
            E::KEY_SHARE,
            E::SIGNATURE_ALGORITHMS,
            E::APPLICATION_LAYER_PROTOCOL_NEGOTIATION,
            E::PSK_KEY_EXCHANGE_MODES,
        ])
        .build();
    let http2 = Http2Options::builder()
        .enable_push(false)
        .initial_window_size(163_840)
        // 65535, the default, plus the app's WINDOW_UPDATE of 2031617.
        .initial_connection_window_size(65_535 + 2_031_617)
        .headers_pseudo_order(PseudoOrder::builder().extend([PseudoId::Authority, PseudoId::Method, PseudoId::Path, PseudoId::Scheme]).build())
        .settings_order(SettingsOrder::builder().extend([SettingId::EnablePush, SettingId::InitialWindowSize]).build())
        .build();
    let emulation = wreq::Emulation::builder().tls_options(tls).http2_options(http2).build(wreq::Group::new("instagram-android"));
    wreq::Client::builder()
        .emulation(emulation)
        .cookie_store(true)
        .gzip(true)
        .timeout(std::time::Duration::from_secs(40))
        .build()
}

/// A random family/request id, as the app makes one (`uuid4`), exposed for the login params.
pub(crate) fn new_uuid() -> String {
    uuid4()
}

/// What a login attempt ended as.
#[derive(Debug)]
pub enum LoginOutcome {
    /// Logged in: the session is ready and saved.
    Done(Session),
    /// A code is needed (two-factor, or one Instagram sent to check this device): typed by
    /// the user, it goes to [Native::submit_code] with this.
    Code(Pending),
    /// A check only Instagram's own screens take (the raw answer, for a live check's notes).
    Checkpoint {
        #[cfg_attr(not(test), allow(dead_code))]
        raw: Value,
    },
    /// Instagram refused the login itself: its words (a wrong password, say).
    Refused(String),
}

/// `jazoest`: the app prefixes "2" to the sum of the bytes of the phone id.
#[allow(dead_code)] // For the retired endpoint.
fn jazoest(phone_id: &str) -> String {
    let sum: u32 = phone_id.bytes().map(|b| b as u32).sum();
    format!("2{sum}")
}

/// A user id out of JSON that may hold it as a number or a string.
#[allow(dead_code)] // For the retired endpoint.
fn user_id_str(v: &Value) -> Option<String> {
    v.as_str().map(|s| s.to_string()).or_else(|| v.as_u64().map(|n| n.to_string())).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agent_shape() {
        let ua = DEFAULT_HARDWARE.user_agent("en_US");
        assert!(ua.starts_with("Instagram 458.0.0.58.163 Android ("));
        assert!(ua.contains("; en_US; 1133011060)"));
        assert!(ua.contains("34/14;"));
    }

    #[test]
    fn token_parses_user_id() {
        use base64::Engine as _;
        let inner = json!({"ds_user_id": "12345", "sessionid": "abc", "rur": "FRC"}).to_string();
        let b64 = base64::engine::general_purpose::STANDARD.encode(inner);
        let auth = format!("Bearer IGT:2:{b64}");
        let s = Session::from_authorization(&auth).unwrap();
        assert_eq!(s.user_id, "12345");
        assert_eq!(s.rur, "FRC");
        assert_eq!(s.authorization, auth);
        assert_eq!(s.web_cookies().unwrap(), vec![("sessionid".to_string(), "abc".to_string()), ("ds_user_id".to_string(), "12345".to_string())]);
    }

    #[test]
    fn token_without_session_id_gives_no_web_cookies() {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD.encode(json!({"ds_user_id": "12345"}).to_string());
        let s = Session::from_authorization(&format!("Bearer IGT:2:{b64}")).unwrap();
        assert!(s.web_cookies().is_none());
    }

    #[test]
    fn token_rejects_junk() {
        assert!(Session::from_authorization("Bearer IGT:2:not-base64!!").is_none());
        assert!(Session::from_authorization("nonsense").is_none());
    }

    #[test]
    fn jazoest_prefixes_two() {
        // "2" + the sum of the bytes; "abc" = 97+98+99 = 294.
        assert_eq!(jazoest("abc"), "2294");
    }

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    /// A native client whose device persists across runs, in a FIXED directory. The live login
    /// tests use this so repeated attempts come from one stable device (as a real phone would),
    /// not a fresh device each run, which looks like credential-stuffing and gets the account
    /// login-blocked. Set `IG_LIVE_DIR` to override where it is kept.
    fn persistent_native() -> Native {
        let dir = std::env::var("IG_LIVE_DIR").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir().join("ig-native-live"));
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = std::sync::Arc::new(Inbox::open(&dir, std::sync::Arc::new(Quiet)).unwrap());
        Native::new(inbox, 0).unwrap()
    }

    /// Live check of a session `live_login` saved, without the password: one read of the DM
    /// inbox (`direct_v2/inbox`), as the app does right after login. Prints the shape of the
    /// answer (chats, item kinds), never the token nor any message. Run with:
    ///   IG_LIVE_DIR=... cargo test --lib ig::native::tests::live_session -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_session() {
        let nat = persistent_native();
        let Some(s) = nat.saved_session() else {
            println!("(no saved native session: run live_login first)");
            return;
        };
        println!("session for user_id={}", s.user_id);
        // Through the client's own call (its headers, its error shapes), 20 chats: the item
        // kinds it sees, to know which ones the chats show yet (native_sync.rs).
        match nat.inbox(None, 20).await {
            Ok(page) => {
                let mut kinds = std::collections::BTreeMap::<String, usize>::new();
                for t in &page.threads {
                    for it in &t.items {
                        *kinds.entry(it.kind.clone()).or_default() += 1;
                    }
                }
                println!("INBOX OK: {} chats, more: {}, item kinds {kinds:?}", page.threads.len(), page.next_cursor.is_some());
            }
            Err(e) => println!("INBOX error: {e}"),
        }
    }

    /// Diagnostic: the CAA login-home preflight, which is PRE-login and sends no credentials.
    /// Dumps the raw answer so we can see where the `aac` sits. Run with:
    ///   cargo test --lib ig::native::tests::live_caa_preflight -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_caa_preflight() {
        let nat = persistent_native();
        match nat.caa_preflight_check().await {
            Ok(summary) => println!("PREFLIGHT OK: {summary}"),
            Err(e) => println!("PREFLIGHT error: {e}"),
        }
    }

    /// Whether instagram.com takes the native session as its own: its inbox page loaded with
    /// the token's `sessionid` and `ds_user_id` (what the engine does for Labs
    /// "instagram_native"). Prints only what the page is, never the cookies.
    async fn web_session_check(s: &Session) {
        let Some(cookies) = s.web_cookies() else {
            println!("WEB: the token has no sessionid");
            return;
        };
        let cookie = cookies.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
        let http = wreq::Client::builder().timeout(std::time::Duration::from_secs(30)).build().unwrap();
        let resp = match http
            .get("https://www.instagram.com/direct/inbox/")
            .redirect(wreq::redirect::Policy::none())
            .header("cookie", cookie)
            .header("user-agent", crate::client_id::web_user_agent("instagram"))
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => return println!("WEB: request failed: {e}"),
        };
        let status = resp.status();
        let location = resp.headers().get("location").and_then(|l| l.to_str().ok()).unwrap_or("").to_string();
        let html = resp.text().await.unwrap_or_default();
        if html.contains("\"DTSGInitialData\",[],{\"token\":\"") && !html.contains("\"DTSGInitialData\",[],{\"token\":\"\"") {
            println!("WEB OK: instagram.com takes the native session (HTTP {status}, page tokens present)");
        } else {
            let path = location.split('?').next().unwrap_or("");
            println!("WEB REFUSED: HTTP {status}, redirect {path:?}, {} bytes, no page tokens", html.len());
        }
    }

    /// What a checkpoint answer asks for, without its tokens: the Bloks screens and actions it
    /// names, and the words that tell which check it is. The raw answer is kept in the live
    /// directory (local only) to be read when the summary is not enough.
    fn checkpoint_summary(raw: &Value) {
        let text = raw.to_string();
        let action = raw.pointer("/layout/bloks_payload/action").and_then(|a| a.as_str()).unwrap_or("");
        let source = if action.is_empty() { text.as_str() } else { action };
        let mut names: Vec<String> = Vec::new();
        for (i, _) in source.match_indices("com.bloks.www.").chain(source.match_indices("com.instagram.")) {
            let n: String = source[i..].chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')).collect();
            if !names.contains(&n) {
                names.push(n);
            }
        }
        println!("  screens/actions: {names:?}");
        let words = ["challenge", "checkpoint", "two_step", "two_factor", "suspicious", "verify", "confirm", "email", "sms", "phone", "approve", "this_was_me", "captcha", "disabled", "locked", "incorrect", "password"];
        let found: Vec<&str> = words.iter().copied().filter(|w| source.to_lowercase().contains(w)).collect();
        println!("  words in the action: {found:?}  (action {} chars, body {} chars)", action.len(), text.len());
        if let Ok(dir) = std::env::var("IG_LIVE_DIR") {
            let path = std::path::Path::new(&dir).join("last-checkpoint.json");
            if std::fs::write(&path, &text).is_ok() {
                println!("  raw answer kept in {}", path.display());
            }
        }
    }

    /// Live check against i.instagram.com. Run with:
    ///   cargo test --lib ig::native::tests::live_login -- --ignored --nocapture
    /// The unauthenticated key fetch always runs. To also try a real login, set the
    /// credentials in the environment (they are never printed):
    ///   IG_LOGIN_USER=test_account IG_LOGIN_PASS=... cargo test ... -- --ignored --nocapture
    #[tokio::test]
    #[ignore = "hits the live Instagram servers"]
    async fn live_login() {
        let nat = persistent_native();
        println!("device: {}  android_id: {}", nat.device_for_test().device_id, nat.device_for_test().android_id);
        println!("user-agent: {}", nat.hardware.user_agent(&nat.locale));

        let (key_id, pub_key, mid) = nat.fetch_password_key().await.expect("key fetch");
        println!("password key: id={key_id}, {} chars, mid={}", pub_key.len(), if mid.is_empty() { "<none>" } else { "<set>" });
        let env = crate::pwenc::encrypt_password_native(key_id, &pub_key, "test-only-not-real", crate::pwenc::now()).expect("envelope");
        println!("envelope ok, {} chars, starts {}", env.len(), &env[..env.find(':').map(|i| i + 2).unwrap_or(1)]);

        match (std::env::var("IG_LOGIN_USER"), std::env::var("IG_LOGIN_PASS")) {
            // `login_caa` alone: one credential try (`login` would follow a failure with the
            // retired endpoint, a second try of the password).
            (Ok(u), Ok(p)) if !u.is_empty() && !p.is_empty() => match nat.login_caa(&u, &p).await {
                Ok(LoginOutcome::Done(s)) => {
                    println!("LOGIN OK: user_id={}", s.user_id);
                    web_session_check(&s).await;
                }
                Ok(LoginOutcome::Code(p)) => println!("LOGIN needs a code: {}", if matches!(p.kind, PendingKind::TwoStep { .. }) { "two-factor" } else { "sent by email or text" }),
                Ok(LoginOutcome::Refused(msg)) => println!("LOGIN refused: {msg}"),
                Ok(LoginOutcome::Checkpoint { raw }) => {
                    println!("LOGIN needs a checkpoint");
                    checkpoint_summary(&raw);
                }
                Err(e) => println!("LOGIN error: {e}"),
            },
            _ => println!("(set IG_LOGIN_USER / IG_LOGIN_PASS to try a real login)"),
        }
    }
}
