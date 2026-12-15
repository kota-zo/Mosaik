//! The CAA/Bloks login flow, the one the app uses now. The old `accounts/login/` endpoint is
//! retired and answers "Your version of Instagram is out of date" to every request, whatever
//! version it claims; Instagram routes clients through CAA instead.
//!
//! Three steps:
//!   1. `process_client_data_and_redirect` opens the login home and returns a server account
//!      access context (`aac`).
//!   2. `send_login_request` sends the username and the encrypted password with that `aac`.
//!   3. the answer carries the `IGT:2` token inside `layout.bloks_payload.action`, a Bloks
//!      string with an embedded JSON object whose `headers` hold `IG-Set-Authorization`.
//!
//! Written from the app's calls and reference clients read only as a spec, never copied.

use serde_json::{Value, json};

use super::{APP_ID, BLOKS_VERSION_ID, LoginOutcome, Native, Session, err};

type R<T> = Result<T, crate::engine::EngineError>;

/// The native API host the login talks to.
const CAA_DOMAIN: &str = "i.instagram.com";
/// The experiment group the login params carry (constant in the app's current build).
const OFFLINE_GROUP: &str = "caa_iteration_v3_perf_ig_4";
/// The persisted-query doc id for the USDID registration mutation.
const USDID_DOC_ID: &str = "124930351917786857261002920888";

impl Native {
    /// Runs the CAA/Bloks login. Returns a typed outcome; 2FA and checkpoints are reported so
    /// the caller can carry the flow on.
    pub async fn login_caa(&self, username: &str, password: &str) -> R<LoginOutcome> {
        let (key_id, pub_key, mid) = self.fetch_password_key().await?;
        let waterfall_id = super::new_uuid();
        // The preflight the app does before it is allowed to send credentials: register the
        // device's USDID, open the login home (the `aac`), take an attestation nonce, and run the
        // OAuth token preflight. Skipping these is what makes the credential request be refused.
        self.register_usdid(&mid).await?;
        let aac = self.caa_process_client_data(&waterfall_id, &mid).await?;
        let attest_nonce = self.create_attestation(&mid).await?;
        self.oauth_token_fetch(&aac, username, &waterfall_id, &mid).await?;
        let enc_password = crate::pwenc::encrypt_password_native(key_id, &pub_key, password, crate::pwenc::now()).map_err(err)?;
        let non_ascii = (!password.is_ascii()).to_string();
        let resp = self.caa_send_login_request(&aac, &enc_password, username, &mid, &waterfall_id, &non_ascii, &attest_nonce).await?;

        // The token can come either in a response header (as the legacy endpoint does) or inside
        // the Bloks body under `login_response`. Try the header first.
        let from_header = resp.auth.as_deref().filter(|a| a.contains("IGT:2")).map(|a| (a.to_string(), resp.rur.clone().unwrap_or_default(), resp.set_mid.clone()));
        let token = from_header.or_else(|| resp.body.as_ref().and_then(extract_login_token));
        if let Some((auth, rur, set_mid)) = token {
            let mut session = Session::from_authorization(&auth).ok_or_else(|| err("CAA login token could not be read"))?;
            if !rur.is_empty() {
                session.rur = rur;
            }
            session.mid = set_mid.filter(|m| !m.is_empty()).unwrap_or(mid);
            self.save_session(&session);
            return Ok(LoginOutcome::Done(session));
        }

        // Known interruptions the Bloks answer can carry.
        let action = resp.body.as_ref().and_then(|b| b.pointer("/layout/bloks_payload/action")).and_then(|a| a.as_str()).unwrap_or("");
        if action.contains("two_step_verification") || action.contains("two_factor") {
            return Ok(LoginOutcome::TwoFactor { identifier: String::new(), raw: resp.body.clone().unwrap_or_default() });
        }
        if action.contains("challenge") || action.contains("checkpoint") {
            return Ok(LoginOutcome::Checkpoint { raw: resp.body.clone().unwrap_or_default() });
        }
        // Surface a login error message from the body if there is one, else the HTTP shape.
        if let Some(msg) = resp.body.as_ref().and_then(login_error_message) {
            return Err(err(format!("Instagram CAA login: {msg}")));
        }
        Err(err(format!(
            "CAA login returned no token (HTTP {}, content-type '{}', {} bytes, auth header {}); body starts: {:?}",
            resp.status,
            resp.content_type,
            resp.raw_len,
            if resp.auth.is_some() { "present" } else { "absent" },
            resp.snippet
        )))
    }

    /// Step 1: open the login home, keep the server `aac`.
    async fn caa_process_client_data(&self, waterfall_id: &str, mid: &str) -> R<String> {
        let result = self.caa_process_client_data_raw(waterfall_id, mid).await?;
        extract_aac(&result).ok_or_else(|| err("CAA login did not return an account access context (aac)"))
    }

    /// Step 1's raw answer, so the shape can be inspected (it carries no credentials).
    async fn caa_process_client_data_raw(&self, waterfall_id: &str, mid: &str) -> R<Value> {
        let params = json!({
            "is_from_logged_out": false,
            "logged_out_user": "",
            "qpl_join_id": Value::Null,
            "family_device_id": self.device.phone_id,
            "device_id": self.device.android_id,
            "offline_experiment_group": OFFLINE_GROUP,
            "waterfall_id": waterfall_id,
            "logout_source": "",
            "show_internal_settings": false,
            "last_auto_login_time": 0,
            "disable_auto_login": false,
            "qe_device_id": self.device.device_id,
            "use_auto_login_interstitial": true,
            "disable_recursive_auto_login_interstitial": true,
            "is_from_logged_in_switcher": false,
            "switcher_logged_in_uid": "",
            "account_list": [],
            "blocked_uid": [],
            "INTERNAL_INFRA_THEME": "THREE_NEUTRAL_GRAY",
            "layered_homepage_experiment_group": "Deploy: Not in Experiment",
            "launched_url": "",
            "sim_phone_numbers": [],
            "is_from_registration_reminder": false,
        });
        self.bloks_async_action("com.bloks.www.bloks.caa.login.process_client_data_and_redirect", params, mid).await
    }

    /// Test-only: run the whole pre-login preflight (USDID registration, the `aac`, the
    /// attestation nonce, the OAuth fetch) — none of which carries credentials — and report what
    /// each step returned, to confirm the flow end-to-end up to the credential submission.
    #[cfg(test)]
    pub(crate) async fn caa_preflight_check(&self) -> R<String> {
        let (_key_id, _pub_key, mid) = self.fetch_password_key().await?;
        let waterfall_id = super::new_uuid();
        self.register_usdid(&mid).await?;
        let aac = self.caa_process_client_data(&waterfall_id, &mid).await?;
        let nonce = self.create_attestation(&mid).await?;
        let oauth_status = self.oauth_token_fetch(&aac, "preflight_probe", &waterfall_id, &mid).await?;
        Ok(format!("usdid registered; aac {} chars; attestation nonce {} chars; oauth fetch HTTP {oauth_status} (same transport as send_login_request, no password)", aac.len(), nonce.len()))
    }

    /// Step 2: send the username and encrypted password.
    #[allow(clippy::too_many_arguments)]
    async fn caa_send_login_request(
        &self,
        aac: &str,
        enc_password: &str,
        username: &str,
        mid: &str,
        waterfall_id: &str,
        password_non_ascii: &str,
        attest_nonce: &str,
    ) -> R<BloksResponse> {
        // The ids of the login form's two text fields, as the app's Bloks page names them.
        let field = format!("{}ig", &super::new_uuid()[..4]);
        let params = json!({
            "client_input_params": {
                "blocked_uids": [],
                "aac": aac,
                "sim_phones": [],
                "aymh_accounts": [],
                "network_bssid": Value::Null,
                "secure_family_device_id": "",
                "has_granted_read_contacts_permissions": 0,
                "auth_secure_device_id": "",
                "has_whatsapp_installed": 0,
                "si_device_param_network_info": device_network_info(),
                "password": enc_password,
                "sso_token_map_json_string": "",
                "block_store_machine_id": "",
                "ig_vetted_device_nonces": Value::Null,
                "cloud_trust_token": Value::Null,
                "event_flow": "login_manual",
                "password_contains_non_ascii": password_non_ascii,
                "client_known_key_hash": "",
                "sso_accounts_auth_data": [],
                "encrypted_msisdn": "",
                "has_granted_read_phone_permissions": 0,
                "app_manager_id": "",
                "should_show_nested_nta_from_aymh": 0,
                "device_id": self.device.android_id,
                "zero_balance_state": "",
                "login_attempt_count": 1,
                "machine_id": mid,
                "flash_call_permission_status": {
                    "READ_PHONE_STATE": "DENIED",
                    "READ_CALL_LOG": "DENIED",
                    "ANSWER_PHONE_CALLS": "DENIED",
                },
                "accounts_list": [],
                "gms_incoming_call_retriever_eligibility": "eligible",
                "family_device_id": self.device.phone_id,
                "fb_ig_device_id": [],
                "device_emails": [],
                "try_num": 1,
                "lois_settings": {"lois_token": ""},
                "event_step": "home_page",
                "headers_infra_flow_id": "",
                "openid_tokens": {},
                "contact_point": username,
            },
            "server_params": {
                "should_trigger_override_login_2fa_action": 0,
                "is_from_logged_out": 0,
                "should_trigger_override_login_success_action": 0,
                "login_credential_type": "none",
                "server_login_source": "login",
                "waterfall_id": waterfall_id,
                "two_step_login_type": "one_step_login",
                "login_source": "Login",
                "is_platform_login": 0,
                "login_entry_point": "logged_out",
                "INTERNAL__latency_qpl_marker_id": 36707139,
                "is_from_aymh": 0,
                "offline_experiment_group": OFFLINE_GROUP,
                "is_from_landing_page": 0,
                "left_nav_button_action": "NONE",
                "password_text_input_id": format!("{field}:82"),
                "is_from_empty_password": 0,
                "is_from_msplit_fallback": 0,
                "ar_event_source": "login_home_page",
                "qe_device_id": self.device.device_id,
                "username_text_input_id": format!("{field}:81"),
                "layered_homepage_experiment_group": "Deploy: Not in Experiment",
                "device_id": self.device.android_id,
                "login_surface": "login_home",
                "INTERNAL__latency_qpl_instance_id": crate::inbox::now_ms(),
                "reg_flow_source": "login_home_native_integration_point",
                "is_caa_perf_enabled": 1,
                "credential_type": "password",
                "is_from_password_entry_page": 0,
                "caller": "gslr",
                "family_device_id": self.device.phone_id,
                "is_from_assistive_id": 0,
                "access_flow_version": "pre_mt_behavior",
                "is_from_logged_in_switcher": 0,
            },
        });
        // The attestation header the credential request must carry (keystore, with the nonce
        // from `create_android_keystore`). Its absence is what gets the login turned away.
        let attest = json!({
            "attestation": [{
                "version": 2,
                "type": "keystore",
                "errors": [-1013],
                "challenge_nonce": attest_nonce,
                "signed_nonce": "",
                "key_hash": "",
            }]
        })
        .to_string();
        self.bloks_async_action_full_with("com.bloks.www.bloks.caa.login.async.send_login_request", params, mid, Some(&attest)).await
    }

    /// Step 0: register the device USDID (a signed JWS to `graphql_www`). The native app does
    /// this before the login flow; the credential endpoint refuses a device it does not know.
    async fn register_usdid(&self, mid: &str) -> R<()> {
        let token = self.device.usdid_registration_token(APP_ID);
        if token.is_empty() {
            return Err(err("could not build the USDID registration token"));
        }
        let variables = json!({
            "input": {
                "usdid_token": {"sensitive_string_value": token},
                "fdid": {"sensitive_string_value": self.device.phone_id},
            }
        })
        .to_string();
        let form = [
            ("method", "post".to_string()),
            ("pretty", "false".to_string()),
            ("format", "json".to_string()),
            ("server_timestamps", "true".to_string()),
            ("locale", "user".to_string()),
            ("purpose", "fetch".to_string()),
            ("fb_api_req_friendly_name", "IGUSDIDRegistrationMutation".to_string()),
            ("enable_canonical_naming", "true".to_string()),
            ("enable_canonical_variable_overrides", "true".to_string()),
            ("enable_canonical_naming_ambiguous_type_prefixing", "true".to_string()),
            ("client_doc_id", USDID_DOC_ID.to_string()),
            ("variables", variables),
        ];
        let mut rb = self
            .http
            .post(format!("https://{CAA_DOMAIN}/graphql_www"))
            .header("X-FB-Friendly-Name", "IGUSDIDRegistrationMutation")
            .header("X-Root-Field-Name", "usdid_registration")
            .header("X-GraphQL-Client-Library", "pando")
            .header("X-Client-Doc-Id", USDID_DOC_ID);
        for (k, v) in self.base_headers() {
            rb = rb.header(k, v);
        }
        if !mid.is_empty() {
            rb = rb.header("X-MID", mid);
        }
        let resp = rb.form(&form).send().await.map_err(err)?;
        let text = resp.text().await.map_err(err)?;
        let v: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({}));
        // Success is `data.<...usdid_registration...>.success == true`; a failure is not fatal
        // here (the app tolerates a re-register), so only reject an outright error answer.
        if let Some(data) = v.get("data").and_then(|d| d.as_object()) {
            let ok = data.values().any(|entry| entry.get("success").and_then(|s| s.as_bool()).unwrap_or(false));
            if ok {
                return Ok(());
            }
        }
        if v.get("errors").is_some() && v.get("data").is_none() {
            return Err(err(format!("USDID registration was rejected: {}", &text.chars().take(200).collect::<String>())));
        }
        // No clear success but no hard error either: carry on; the login step will tell.
        Ok(())
    }

    /// Takes an attestation challenge nonce from `attestation/create_android_keystore/`.
    async fn create_attestation(&self, mid: &str) -> R<String> {
        let form = [("app_scoped_device_id", self.device.device_id.clone()), ("key_hash", String::new())];
        let mut rb = self
            .http
            .post(format!("https://{CAA_DOMAIN}/api/v1/attestation/create_android_keystore/"))
            .header("X-FB-Friendly-Name", "IgApi: attestation/create_android_keystore/");
        for (k, v) in self.base_headers() {
            rb = rb.header(k, v);
        }
        if !mid.is_empty() {
            rb = rb.header("X-MID", mid);
        }
        let resp = rb.form(&form).send().await.map_err(err)?;
        let text = resp.text().await.map_err(err)?;
        let v: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({}));
        v.get("challenge_nonce")
            .and_then(|n| n.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .ok_or_else(|| err(format!("attestation did not return a challenge nonce: {}", &text.chars().take(200).collect::<String>())))
    }

    /// The OAuth token preflight (`caa.login.oauth.token.fetch.async`) the app runs after the
    /// `aac`, before credentials. Its answer is not needed; the call itself is. Returns the HTTP
    /// status (it shares the exact transport of the credential request, but carries no password).
    async fn oauth_token_fetch(&self, aac: &str, username: &str, waterfall_id: &str, mid: &str) -> R<u16> {
        let params = json!({
            "client_input_params": {
                "username_input": username,
                "si_device_param_network_info": device_network_info(),
                "aac": aac,
                "lois_settings": {"lois_token": ""},
                "cloud_trust_token": Value::Null,
                "zero_balance_state": "",
                "network_bssid": Value::Null,
            },
            "server_params": {
                "is_from_logged_out": 0,
                "layered_homepage_experiment_group": "Deploy: Not in Experiment",
                "device_id": self.device.android_id,
                "login_surface": "login_home",
                "waterfall_id": waterfall_id,
                "is_platform_login": 0,
                "login_entry_point": "logged_out",
                "INTERNAL__latency_qpl_marker_id": 36707139,
                "family_device_id": self.device.phone_id,
                "offline_experiment_group": OFFLINE_GROUP,
                "access_flow_version": "pre_mt_behavior",
                "is_from_logged_in_switcher": 0,
                "qe_device_id": self.device.device_id,
            },
        });
        // Best effort: a failure here should not stop the login attempt.
        match self.bloks_async_action_full("com.bloks.www.caa.login.oauth.token.fetch.async", params, mid).await {
            Ok(resp) => Ok(resp.status),
            Err(_) => Ok(0),
        }
    }

    // ---- transport ----

    /// A Bloks async action that must return a JSON body (step 1). Errors with the HTTP status
    /// and a body snippet when it does not, so a failure is legible.
    async fn bloks_async_action(&self, action: &str, params: Value, mid: &str) -> R<Value> {
        let resp = self.bloks_async_action_full(action, params, mid).await?;
        resp.body.ok_or_else(|| {
            err(format!(
                "Bloks answer was not JSON (action {action}, HTTP {}, content-type '{}', {} bytes); body starts: {:?}",
                resp.status, resp.content_type, resp.raw_len, resp.snippet
            ))
        })
    }

    /// As [`Self::bloks_async_action_full_with`], with no attestation header.
    async fn bloks_async_action_full(&self, action: &str, params: Value, mid: &str) -> R<BloksResponse> {
        self.bloks_async_action_full_with(action, params, mid, None).await
    }

    /// A raw Bloks async action POST (form `params/_uuid/bk_client_context/bloks_versioning_id`),
    /// on the CAA host, pre-login (no Authorization). Returns the status, the `ig-set-*` response
    /// headers (a CAA login can hand the token back there, like the legacy endpoint), and the
    /// JSON body when there is one. `attest` sets `X-IG-Attest-Params` when the action needs it.
    async fn bloks_async_action_full_with(&self, action: &str, params: Value, mid: &str, attest: Option<&str>) -> R<BloksResponse> {
        let form = [
            ("params".to_string(), params.to_string()),
            ("_uuid".to_string(), self.device.device_id.clone()),
            ("bk_client_context".to_string(), json!({"bloks_version": BLOKS_VERSION_ID, "styles_id": "instagram"}).to_string()),
            ("bloks_versioning_id".to_string(), BLOKS_VERSION_ID.to_string()),
        ];
        let url = format!("https://{CAA_DOMAIN}/api/v1/bloks/async_action/{action}/");
        let mut rb = self.http.post(url).header("X-FB-Friendly-Name", format!("IgApi: bloks/async_action/{action}/"));
        for (k, v) in self.base_headers() {
            rb = rb.header(k, v);
        }
        if !mid.is_empty() {
            rb = rb.header("X-MID", mid);
        }
        if let Some(attest) = attest {
            rb = rb.header("X-IG-Attest-Params", attest);
        }
        let resp = rb.form(&form).send().await.map_err(err)?;
        let status = resp.status().as_u16();
        let hdr = |name: &str| resp.headers().get(name).and_then(|v| v.to_str().ok()).map(|s| s.to_string());
        let content_type = hdr("content-type").unwrap_or_default();
        let auth = hdr("ig-set-authorization").filter(|s| !s.is_empty());
        let rur = hdr("ig-set-ig-u-rur").filter(|s| !s.is_empty());
        let set_mid = hdr("ig-set-x-mid").filter(|s| !s.is_empty());
        let text = resp.text().await.map_err(err)?;
        let json = strip_safety_prefix(&text);
        let body = serde_json::from_str::<Value>(json).ok();
        let snippet: String = json.chars().take(300).collect();
        Ok(BloksResponse { status, content_type, auth, rur, set_mid, body, raw_len: text.len(), snippet })
    }
}

/// A Bloks response: status, the `ig-set-*` headers (where a CAA login can return the token),
/// and the JSON body when the answer carried one.
struct BloksResponse {
    status: u16,
    content_type: String,
    auth: Option<String>,
    rur: Option<String>,
    set_mid: Option<String>,
    body: Option<Value>,
    raw_len: usize,
    snippet: String,
}

/// The server network info block the CAA params carry (a plausible, fixed shape).
fn device_network_info() -> Value {
    json!({
        "active_subscriptions_info": Value::Null,
        "default_subscription_info": {
            "network_type": Value::Null,
            "is_data_roaming": 1,
            "is_esim": Value::Null,
            "is_gsm_roaming": 0,
            "is_sim_sms_capable": Value::Null,
            "is_mobile_data_enabled": 1,
            "sim_carrier_id": 1,
            "sim_carrier_id_name": Value::Null,
            "sim_state": 5,
            "sim_operator": "310260",
            "sim_operator_name": "T-Mobile",
            "signal_strength": Value::Null,
            "group_id_level_1": Value::Null,
            "network_operator": "310260",
        },
        "is_airplane_mode": 0,
        "is_active_network_cellular": 0,
        "is_device_sms_capable": 1,
        "sim_count": 1,
        "is_wifi": 1,
    })
}

/// Some Meta JSON answers start with an anti-hijacking prefix; drop it.
fn strip_safety_prefix(s: &str) -> &str {
    let s = s.trim_start();
    for p in ["for (;;);", "for(;;);", ")]}'"] {
        if let Some(rest) = s.strip_prefix(p) {
            return rest.trim_start();
        }
    }
    s
}

/// The server account access context out of `process_client_data_and_redirect`:
/// `layout.bloks_payload.data[]` with `data.key == "CAA_ACCOUNT_ACCESS_CONTEXT:aac"`. The value
/// comes either plainly in `initial`, or wrapped in a Bloks lispy expression in `initial_lispy`
/// (e.g. `(fhy "Q7ji…")`), from which the first quoted string is the token.
fn extract_aac(result: &Value) -> Option<String> {
    let data = result.pointer("/layout/bloks_payload/data")?.as_array()?;
    for node in data {
        let Some(payload) = node.get("data") else { continue };
        if payload.get("key").and_then(|k| k.as_str()) != Some("CAA_ACCOUNT_ACCESS_CONTEXT:aac") {
            continue;
        }
        if let Some(initial) = payload.get("initial").and_then(|i| i.as_str()).filter(|s| !s.trim().is_empty()) {
            return Some(initial.to_string());
        }
        if let Some(lispy) = payload.get("initial_lispy").and_then(|i| i.as_str()) {
            if let Some(value) = first_quoted_string(lispy).filter(|s| !s.is_empty()) {
                return Some(value);
            }
        }
    }
    None
}

/// A human login-error message from a Bloks body, when it carries one plainly.
fn login_error_message(body: &Value) -> Option<String> {
    for key in ["error_message", "message", "error"] {
        if let Some(s) = body.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            return Some(s.to_string());
        }
    }
    None
}

/// The first JSON string literal in a Bloks lispy expression, decoded (unescaped).
fn first_quoted_string(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            if let Some(Ok(Value::String(v))) = serde_json::Deserializer::from_str(&s[i..]).into_iter::<Value>().next() {
                return Some(v);
            }
        }
        i += 1;
    }
    None
}

/// The `IGT:2` token out of a Bloks login answer: `layout.bloks_payload.action` is a string
/// with an embedded JSON string that holds `login_response`/`headers`; the `headers` JSON has
/// `IG-Set-Authorization`. Returns `(authorization, rur, mid)`.
fn extract_login_token(result: &Value) -> Option<(String, String, Option<String>)> {
    let action = result.pointer("/layout/bloks_payload/action")?.as_str()?;
    let bytes = action.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'"' {
            i += 1;
            continue;
        }
        // Decode the first JSON value at this quote; the embedded blob is a JSON string.
        let mut stream = serde_json::Deserializer::from_str(&action[i..]).into_iter::<Value>();
        match stream.next() {
            Some(Ok(Value::String(inner))) if inner.contains("login_response") => {
                if let Some(found) = token_from_inner(&inner) {
                    return Some(found);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// From the decoded inner blob `{"login_response":"...","headers":"{...}"}`, read the token.
fn token_from_inner(inner: &str) -> Option<(String, String, Option<String>)> {
    let raw: Value = serde_json::from_str(inner).ok()?;
    // `headers` comes either as a JSON string to parse again, or already as an object.
    let headers: Value = match raw.get("headers")? {
        Value::String(s) => serde_json::from_str(s).ok()?,
        obj @ Value::Object(_) => obj.clone(),
        _ => return None,
    };
    let pick = |names: &[&str]| -> Option<String> {
        let obj = headers.as_object()?;
        for (k, v) in obj {
            if names.iter().any(|n| k.eq_ignore_ascii_case(n)) {
                if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
                    return Some(s.to_string());
                }
            }
        }
        None
    };
    let auth = pick(&["IG-Set-Authorization"])?;
    if !auth.contains("IGT:2") {
        return None;
    }
    let rur = pick(&["IG-Set-IG-U-RUR"]).unwrap_or_default();
    let mid = pick(&["IG-Set-X-MID"]);
    Some((auth, rur, mid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_aac() {
        let r = json!({"layout": {"bloks_payload": {"data": [
            {"data": {"key": "SOMETHING_ELSE", "initial": "no"}},
            {"data": {"key": "CAA_ACCOUNT_ACCESS_CONTEXT:aac", "initial": "the-aac-token"}}
        ]}}});
        assert_eq!(extract_aac(&r).as_deref(), Some("the-aac-token"));
        assert!(extract_aac(&json!({"layout": {}})).is_none());
    }

    #[test]
    fn extracts_aac_from_lispy() {
        // The live answer wraps the token in a Bloks lispy expression under initial_lispy.
        let r = json!({"layout": {"bloks_payload": {"data": [
            {"data": {"key": "CAA_ACCOUNT_ACCESS_CONTEXT:aac", "initial_lispy": "\t(fhy \"Q7jiDQ_token-value\")", "mode": "p"}, "type": "gs"}
        ]}}});
        assert_eq!(extract_aac(&r).as_deref(), Some("Q7jiDQ_token-value"));
    }

    #[test]
    fn extracts_token_from_bloks_action() {
        // The action string embeds a JSON string whose content holds login_response + headers.
        let inner = json!({
            "login_response": json!({"logged_in_user": {"pk": 42}}).to_string(),
            "headers": json!({"IG-Set-Authorization": "Bearer IGT:2:dG9rZW4=", "IG-Set-IG-U-RUR": "FRC"}).to_string(),
        })
        .to_string();
        // Put the embedded JSON string (as a quoted, escaped literal) inside a larger action.
        let embedded = serde_json::to_string(&inner).unwrap();
        let action = format!("(bk.action.core.TakeLast, (bk.action.caa.Login, {embedded}), null)");
        let result = json!({"layout": {"bloks_payload": {"action": action}}});
        let (auth, rur, _mid) = extract_login_token(&result).expect("token");
        assert_eq!(auth, "Bearer IGT:2:dG9rZW4=");
        assert_eq!(rur, "FRC");
    }

    #[test]
    fn no_token_without_login_response() {
        let result = json!({"layout": {"bloks_payload": {"action": "(bk.action.core.Nop, \"nothing here\")"}}});
        assert!(extract_login_token(&result).is_none());
    }

    #[test]
    fn strips_safety_prefix() {
        assert_eq!(strip_safety_prefix("for (;;);{\"a\":1}"), "{\"a\":1}");
        assert_eq!(strip_safety_prefix("{\"a\":1}"), "{\"a\":1}");
    }
}
