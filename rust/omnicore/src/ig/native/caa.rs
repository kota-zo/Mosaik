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
//! When the password is taken but the account wants more, the answer names the next Bloks
//! screen instead of a token: a two-factor code (`two_step_verification`, its context and the
//! methods on), or a code Instagram sends to check a new device (`ap.two_step_verification`,
//! "we sent a code to your email"). Both are carried on here as the app does, the code being
//! asked for in Mosaik's own form ([Pending], [Native::submit_code]); any other check is left
//! to Instagram's page. The screens' names and params, and the reading of a Bloks map's static
//! params, follow instagram-cli (`source/utils/caa-login.ts`, MIT, (c) 2025 Jet Chiang and
//! James Zheng) and instagrapi (`mixins/bloks.py`, MIT, (c) 2023-2026 subzeroid and
//! contributors), the two agreeing.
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
/// The login's latency marker, as the app's params carry it.
const LATENCY_MARKER: i64 = 36707139;

// The code steps' Bloks screens ("apps") and actions ("async_action").
/// A code sent to the account's email or phone, to check a new device: its entry, its screen,
/// and the action that takes the code.
const AP_ENTRYPOINT: &str = "com.bloks.www.ap.two_step_verification.entrypoint_async";
const AP_CODE_ENTRY: &str = "com.bloks.www.ap.two_step_verification.code_entry";
const AP_CODE_ENTRY_ASYNC: &str = "com.bloks.www.ap.two_step_verification.code_entry_async";
/// Two-factor: its entry, the method picker and picking one, the backup code's screen, and
/// the action that takes the code.
const TWO_STEP_ENTRYPOINT: &str = "com.bloks.www.two_step_verification.entrypoint";
const TWO_STEP_PICKER: &str = "com.bloks.www.two_step_verification.method_picker";
const TWO_STEP_PICK: &str = "com.bloks.www.two_step_verification.method_picker.navigation.async";
const TWO_STEP_BACKUP: &str = "com.bloks.www.two_factor_login.enter_backup_code";
const TWO_STEP_VERIFY: &str = "com.bloks.www.two_step_verification.verify_code.async";

/// What a login still needs before its session: a code, and what sending it takes (the
/// login's machine id and account access context, the screen's context).
#[derive(Clone, Debug)]
pub struct Pending {
    mid: String,
    aac: String,
    pub kind: PendingKind,
}

#[cfg(test)]
impl Pending {
    pub(crate) fn for_test(kind: PendingKind) -> Self {
        Self { mid: "mid".into(), aac: "aac".into(), kind }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PendingKind {
    /// A two-factor code: from the authenticator app ("totp") or sent by text ("sms"); a
    /// backup code is taken either way.
    TwoStep { context: String, method: String },
    /// A code Instagram sent to the account's email or phone to check this device.
    ProfileCode { context: String },
}

/// The device's ids as the code steps send them: `device_id` is the Android id in some
/// params and the device uuid in others, as the app sends them.
struct Ids {
    android_id: String,
    uuid: String,
    family_device_id: String,
    mid: String,
}

/// Where a login answer without a token goes on.
#[derive(Debug, PartialEq)]
enum Route {
    /// A code sent by email or text: the entry screen's context.
    ProfileCode(String),
    /// Two-factor: its context, and the method to ask for (None: WhatsApp alone, not known
    /// here).
    TwoStep { context: String, method: Option<&'static str> },
    /// A check on Instagram's own screens.
    Checkpoint,
    /// Instagram refused the login itself (a wrong password, say): its words.
    Refused(String),
    Unknown,
}

/// Reads a login answer without a token: a code by email first (the app's order), then
/// two-factor, then a check; Instagram's own refusal; or nothing known.
fn route(body: &Value) -> Route {
    let strings = all_strings(body);
    if strings.iter().any(|s| s.contains(AP_ENTRYPOINT)) {
        let entry = app_parameter(body, AP_ENTRYPOINT, "context_data").unwrap_or_default();
        return if entry.is_empty() { Route::Checkpoint } else { Route::ProfileCode(entry) };
    }
    if let Some(context) = two_step_context(body) {
        return Route::TwoStep { context, method: two_step_method(body) };
    }
    let action = body.pointer("/layout/bloks_payload/action").and_then(|a| a.as_str()).unwrap_or("");
    if ["challenge", "checkpoint", "two_step_verification", "two_factor"].iter().any(|k| action.contains(k))
        || strings.iter().any(|s| s.contains("challenge_required") || s.contains("checkpoint_required"))
    {
        return Route::Checkpoint;
    }
    if let Some(msg) = login_error_message(body) {
        return Route::Refused(msg);
    }
    // The marker of a login the server turned back to its home (a wrong password, mostly).
    if strings.iter().any(|s| s.contains("CAA_LOGIN_FALLBACK:")) {
        return Route::Refused("Instagram refused this login: check the username and the password.".into());
    }
    Route::Unknown
}

/// The two-factor context out of an answer: a plain value somewhere in it, or the static
/// param of the two-factor entry the action opens.
fn two_step_context(body: &Value) -> Option<String> {
    if let Some(Value::String(s)) = find_value(body, "two_step_verification_context") {
        let s = s.trim();
        if !s.is_empty() {
            return Some(s.to_string());
        }
    }
    let action = body.pointer("/layout/bloks_payload/action")?;
    app_parameter(&json!({ "action": action }), TWO_STEP_ENTRYPOINT, "two_step_verification_context").map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The method to ask a two-factor code by: the authenticator app when it is on, else a text
/// when that is on, else the authenticator app (what the app falls back to when the answer
/// says neither). WhatsApp alone: None (its method's name is not known here).
fn two_step_method(body: &Value) -> Option<&'static str> {
    let (totp, sms, whatsapp) = (flag(body, "totp_two_factor_on"), flag(body, "sms_two_factor_on"), flag(body, "whatsapp_two_factor_on"));
    if totp {
        Some("totp")
    } else if sms {
        Some("sms")
    } else if whatsapp {
        None
    } else {
        Some("totp")
    }
}

/// A backup code: eight digits (spaces and dashes taken out already).
fn is_backup_code(code: &str) -> bool {
    code.len() == 8 && code.bytes().all(|b| b.is_ascii_digit())
}

/// The two-factor screens' server params.
fn two_step_server(ids: &Ids, context: &str, entry: bool) -> Value {
    let mut p = json!({
        "device_id": ids.android_id,
        "two_step_verification_context": context,
        "flow_source": "two_factor_login",
    });
    if entry {
        p["should_fallback_to_sms"] = json!(0);
        p["family_device_id"] = json!(ids.family_device_id);
    }
    p
}

/// Picking a two-factor method ("totp", "sms", "backup_codes").
fn pick_method_params(ids: &Ids, context: &str, method: &str) -> Value {
    json!({
        "client_input_params": {"selected_method": method, "cloud_trust_token": Value::Null, "network_bssid": Value::Null},
        "server_params": {
            "should_fallback_to_sms": 0,
            "device_id": ids.android_id,
            "spectra_reg_login_data": Value::Null,
            "two_step_verification_context": context,
            "flow_source": "two_factor_login",
        },
    })
}

/// A two-factor code, sent with the method it is from; the device is trusted, as the app's
/// "trust this device" does by default.
fn verify_code_params(ids: &Ids, context: &str, challenge: &str, code: &str) -> Value {
    json!({
        "client_input_params": {
            "auth_secure_device_id": "",
            "block_store_machine_id": "",
            "code": code,
            "should_trust_device": 1,
            "family_device_id": ids.family_device_id,
            "device_id": ids.android_id,
            "cloud_trust_token": Value::Null,
            "network_bssid": Value::Null,
            "machine_id": ids.mid,
        },
        "server_params": {
            "should_fallback_to_sms": 0,
            "device_id": ids.android_id,
            "spectra_reg_login_data": Value::Null,
            "challenge": challenge,
            "two_step_verification_context": context,
            "flow_source": "two_factor_login",
        },
    })
}

/// A code sent by email or text, with the code screen's submit context.
fn profile_code_params(ids: &Ids, context: &str, aac: &str, code: &str) -> Value {
    json!({
        "client_input_params": {
            "auth_secure_device_id": "",
            "aac": aac,
            "code": code,
            "family_device_id": ids.family_device_id,
            "device_id": ids.android_id,
            "machine_id": ids.mid,
        },
        "server_params": {
            "context_data": context,
            "INTERNAL__latency_qpl_marker_id": LATENCY_MARKER,
            "INTERNAL__latency_qpl_instance_id": crate::inbox::now_ms(),
            "device_id": ids.uuid,
        },
    })
}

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

        match self.session_from(&resp, &mid) {
            Some(session) => Ok(LoginOutcome::Done(session)),
            None => self.after_password(&resp, &mid, &aac).await,
        }
    }

    /// The session a Bloks answer carries, saved: the token comes either in a response header
    /// (as the legacy endpoint does) or inside the Bloks body under `login_response`.
    fn session_from(&self, resp: &BloksResponse, mid: &str) -> Option<Session> {
        let from_header = resp.auth.as_deref().filter(|a| a.contains("IGT:2")).map(|a| (a.to_string(), resp.rur.clone().unwrap_or_default(), resp.set_mid.clone()));
        let (auth, rur, set_mid) = from_header.or_else(|| resp.body.as_ref().and_then(extract_login_token))?;
        let Some(mut session) = Session::from_authorization(&auth) else {
            log::warn!("instagram CAA login: a token that could not be read");
            return None;
        };
        if !rur.is_empty() {
            session.rur = rur;
        }
        session.mid = set_mid.filter(|m| !m.is_empty()).unwrap_or_else(|| mid.to_string());
        self.save_session(&session);
        Some(session)
    }

    /// The password was taken but the answer asks for more: a code Instagram sent (to check a
    /// new device), a two-factor code, or a check it runs on its own screens.
    async fn after_password(&self, resp: &BloksResponse, mid: &str, aac: &str) -> R<LoginOutcome> {
        let Some(body) = resp.body.as_ref() else {
            return Err(err(format!(
                "CAA login returned no token (HTTP {}, content-type '{}', {} bytes, auth header {}); body starts: {:?}",
                resp.status,
                resp.content_type,
                resp.raw_len,
                if resp.auth.is_some() { "present" } else { "absent" },
                resp.snippet
            )));
        };
        let pending = |kind| LoginOutcome::Code(Pending { mid: mid.to_string(), aac: aac.to_string(), kind });
        match route(body) {
            Route::ProfileCode(entry) => Ok(match self.open_profile_code(&entry, mid, aac).await {
                Some(context) => pending(PendingKind::ProfileCode { context }),
                None => LoginOutcome::Checkpoint { raw: body.clone() },
            }),
            Route::TwoStep { context, method: Some(method) } => {
                self.open_two_step(&context, method, mid).await?;
                Ok(pending(PendingKind::TwoStep { context, method: method.to_string() }))
            }
            // WhatsApp alone, or a step not known here: Instagram's own screens.
            Route::TwoStep { method: None, .. } | Route::Checkpoint => Ok(LoginOutcome::Checkpoint { raw: body.clone() }),
            Route::Refused(msg) => Ok(LoginOutcome::Refused(msg)),
            Route::Unknown => Err(err(format!(
                "CAA login returned no token (HTTP {}, content-type '{}', {} bytes); body starts: {:?}",
                resp.status, resp.content_type, resp.raw_len, resp.snippet
            ))),
        }
    }

    /// Sends the code a login asked for ([LoginOutcome::Code]). Done, or a further step (a
    /// code sent by email after the two-factor one, a check); a code Instagram did not take
    /// is an error, and the same `pending` can be tried again.
    pub async fn submit_code(&self, p: &Pending, code: &str) -> R<LoginOutcome> {
        // Codes have no spaces or dashes; "123 456" is how one is often typed.
        let code: String = code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
        if code.is_empty() {
            return Err(err("Enter the code."));
        }
        let ids = self.ids(&p.mid);
        let resp = match &p.kind {
            PendingKind::TwoStep { context, method } => {
                let backup = is_backup_code(&code);
                let challenge = if backup { "backup_codes" } else { method.as_str() };
                if backup {
                    // The app's way to a backup code: pick it as the method, open its screen.
                    self.bloks_call("async_action", TWO_STEP_PICK, pick_method_params(&ids, context, "backup_codes"), &p.mid, None).await?;
                    self.bloks_call("apps", TWO_STEP_BACKUP, json!({"server_params": two_step_server(&ids, context, false)}), &p.mid, None).await?;
                }
                self.bloks_call("async_action", TWO_STEP_VERIFY, verify_code_params(&ids, context, challenge, &code), &p.mid, None).await?
            }
            PendingKind::ProfileCode { context } => self.bloks_call("async_action", AP_CODE_ENTRY_ASYNC, profile_code_params(&ids, context, &p.aac, &code), &p.mid, None).await?,
        };
        if let Some(session) = self.session_from(&resp, &p.mid) {
            return Ok(LoginOutcome::Done(session));
        }
        if let Some(body) = resp.body.as_ref() {
            match route(body) {
                // A two-factor code taken, then a code to check the device.
                Route::ProfileCode(entry) if matches!(p.kind, PendingKind::TwoStep { .. }) => {
                    return Ok(match self.open_profile_code(&entry, &p.mid, &p.aac).await {
                        Some(context) => LoginOutcome::Code(Pending { mid: p.mid.clone(), aac: p.aac.clone(), kind: PendingKind::ProfileCode { context } }),
                        None => LoginOutcome::Checkpoint { raw: body.clone() },
                    });
                }
                Route::Checkpoint => return Ok(LoginOutcome::Checkpoint { raw: body.clone() }),
                _ => {}
            }
        }
        log::info!("instagram CAA login: the code was not taken (HTTP {})", resp.status);
        Err(err("Instagram did not accept this code. Check it and try again."))
    }

    /// Opens the two-factor screens as the app does (entry, method picker), then picks
    /// `method`: picking SMS is what sends the text.
    async fn open_two_step(&self, context: &str, method: &str, mid: &str) -> R<()> {
        let ids = self.ids(mid);
        let entry = json!({
            "client_input_params": {"device_id": ids.android_id, "is_whatsapp_installed": 0, "machine_id": ids.mid},
            "server_params": two_step_server(&ids, context, true),
        });
        self.bloks_call("apps", TWO_STEP_ENTRYPOINT, entry, mid, None).await?;
        let picker = json!({"client_input_params": {"is_whatsapp_installed": 0}, "server_params": {
            "should_fallback_to_sms": 0,
            "device_id": ids.android_id,
            "two_step_verification_context": context,
            "flow_source": "two_factor_login",
        }});
        self.bloks_call("apps", TWO_STEP_PICKER, picker, mid, None).await?;
        let picked = self.bloks_call("async_action", TWO_STEP_PICK, pick_method_params(&ids, context, method), mid, None).await?;
        if picked.status != 200 {
            log::warn!("instagram CAA two-factor: picking {method} answered HTTP {}", picked.status);
        }
        Ok(())
    }

    /// The screens before an emailed (or texted) code: the entry, then the code's screen,
    /// whose submit context the code is sent with. None when an answer lacks its context.
    async fn open_profile_code(&self, entry_context: &str, mid: &str, aac: &str) -> Option<String> {
        let ids = self.ids(mid);
        let entry = json!({
            "client_input_params": {
                "auth_secure_device_id": "",
                "accounts_list": [],
                "has_whatsapp_installed": 0,
                "family_device_id": ids.family_device_id,
                "machine_id": ids.mid,
            },
            "server_params": {
                "use_open_instead_of_push": 0,
                "context_data": entry_context,
                "INTERNAL__latency_qpl_marker_id": LATENCY_MARKER,
                "INTERNAL__latency_qpl_instance_id": crate::inbox::now_ms(),
                "device_id": ids.uuid,
                "use_close_instead_of_back": 0,
            },
        });
        let entry = self.bloks_call("async_action", AP_ENTRYPOINT, entry, mid, None).await.ok()?.body?;
        let code_context = app_parameter(&entry, AP_CODE_ENTRY, "context_data").filter(|c| !c.is_empty())?;
        let screen = json!({
            "client_input_params": {"aac": aac},
            "server_params": {
                "context_data": code_context,
                "show_close_button": 0,
                "device_id": ids.uuid,
                "INTERNAL_INFRA_screen_id": "generic_code_entry",
                "is_dismissable": 1,
            },
        });
        let screen = self.bloks_call("apps", AP_CODE_ENTRY, screen, mid, None).await.ok()?.body?;
        let submit = app_parameter(&screen, AP_CODE_ENTRY_ASYNC, "context_data").filter(|c| !c.is_empty());
        if submit.is_none() {
            log::warn!("instagram CAA login: the code screen came without its submit context");
        }
        submit
    }

    /// The device's ids as the code steps send them.
    fn ids(&self, mid: &str) -> Ids {
        Ids { android_id: self.device.android_id.clone(), uuid: self.device.device_id.clone(), family_device_id: self.device.phone_id.clone(), mid: mid.to_string() }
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

    /// A Bloks async action (`bloks/async_action/`), with the attestation header when given.
    async fn bloks_async_action_full_with(&self, action: &str, params: Value, mid: &str, attest: Option<&str>) -> R<BloksResponse> {
        self.bloks_call("async_action", action, params, mid, attest).await
    }

    /// A raw Bloks POST (form `params/_uuid/bk_client_context/bloks_versioning_id`) on the CAA
    /// host, pre-login (no Authorization): `route` is "async_action" (an action) or "apps" (a
    /// screen opened). Returns the status, the `ig-set-*` response headers (a CAA login can hand
    /// the token back there, like the legacy endpoint), and the JSON body when there is one.
    /// `attest` sets `X-IG-Attest-Params` when the action needs it.
    async fn bloks_call(&self, route: &str, action: &str, params: Value, mid: &str, attest: Option<&str>) -> R<BloksResponse> {
        let form = [
            ("params".to_string(), params.to_string()),
            ("_uuid".to_string(), self.device.device_id.clone()),
            ("bk_client_context".to_string(), json!({"bloks_version": BLOKS_VERSION_ID, "styles_id": "instagram"}).to_string()),
            ("bloks_versioning_id".to_string(), BLOKS_VERSION_ID.to_string()),
        ];
        let url = format!("https://{CAA_DOMAIN}/api/v1/bloks/{route}/{action}/");
        let mut rb = self.http.post(url).header("X-FB-Friendly-Name", format!("IgApi: bloks/{route}/{action}/"));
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

// ---- Reading Bloks answers ----

/// Every string in a JSON value.
fn all_strings(v: &Value) -> Vec<&str> {
    fn walk<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
        match v {
            Value::String(s) => out.push(s),
            Value::Array(a) => a.iter().for_each(|c| walk(c, out)),
            Value::Object(o) => o.values().for_each(|c| walk(c, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    walk(v, &mut out);
    out
}

/// The first set value of `key` (not null, false, 0 or empty), depth first, looking into
/// strings that hold JSON too (short ones that name the key).
fn find_value(v: &Value, key: &str) -> Option<Value> {
    let set = |v: &Value| match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    };
    match v {
        Value::Object(o) => {
            if let Some(found) = o.get(key).filter(|x| set(x)) {
                return Some(found.clone());
            }
            o.values().find_map(|c| find_value(c, key))
        }
        Value::Array(a) => a.iter().find_map(|c| find_value(c, key)),
        Value::String(s) if s.len() < 10_000 && s.contains(key) => serde_json::from_str::<Value>(s).ok().and_then(|inner| find_value(&inner, key)),
        _ => None,
    }
}

/// A flag of the answer ("1", "true", true, 1).
fn flag(body: &Value, key: &str) -> bool {
    match find_value(body, key) {
        Some(Value::String(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"),
        Some(Value::Bool(b)) => b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        _ => false,
    }
}

/// The JSON string literal at `start` (a `"`) and the index past it.
fn string_at(text: &str, start: usize) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate().skip(start + 1) {
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if b == b'"' {
            return serde_json::from_str::<String>(&text[start..=i]).ok().map(|s| (s, i + 1));
        }
    }
    None
}

/// The balanced `( … )` Bloks expression at `start`, strings respected; empty when it is not
/// closed.
fn parenthesized(text: &str, start: usize) -> &str {
    let (mut depth, mut in_string, mut escaped) = (0i32, false, false);
    for (i, &b) in text.as_bytes().iter().enumerate().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return &text[start..=i];
                }
            }
            _ => {}
        }
    }
    ""
}

/// The operands of a Bloks expression `(op a "b" (c …))`, as written; empty when it does not
/// read.
fn expression_items(expr: &str) -> Vec<&str> {
    let bytes = expr.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'(' || bytes[bytes.len() - 1] != b')' {
        return vec![];
    }
    let mut items = vec![];
    let mut i = 1;
    while i < bytes.len() - 1 {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let item = match c {
            b'(' => parenthesized(expr, i),
            b'"' => string_at(expr, i).map(|(_, end)| &expr[i..end]).unwrap_or(""),
            _ => {
                let len = bytes[i..].iter().take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'(' | b')' | b'"')).count();
                &expr[i..i + len]
            }
        };
        if item.is_empty() {
            return vec![];
        }
        items.push(item);
        i += item.len();
    }
    items
}

/// `key` in a Bloks map `(f4i (dkc "k1" "k2" …) (dkc v1 v2 …))` (keys and values in two
/// arrays), looking into its `server_params` map. Some("") when the value is an expression:
/// only literal strings are taken, never anything to evaluate.
fn map_parameter(map: &str, key: &str) -> Option<String> {
    let mut expr = map;
    loop {
        let items = expression_items(expr);
        if items.len() != 3 || items[0] != "f4i" {
            return None;
        }
        let (keys, values) = (expression_items(items[1]), expression_items(items[2]));
        if keys.first() != Some(&"dkc") || values.first() != Some(&"dkc") || keys.len() != values.len() {
            return None;
        }
        let mut inner = None;
        for (k, v) in keys.iter().zip(values.iter()).skip(1) {
            let Ok(name) = serde_json::from_str::<String>(k) else { continue };
            if name == key {
                return Some(if v.starts_with('"') { serde_json::from_str::<String>(v).unwrap_or_default() } else { String::new() });
            }
            if name == "server_params" {
                inner = Some(*v);
            }
        }
        expr = inner?;
    }
}

/// Where the next `com.bloks.…` app name starts at or after `from` (not inside a longer word).
fn next_app_name(text: &str, from: usize) -> Option<usize> {
    let mut at = from;
    while let Some(p) = text[at..].find("com.bloks.") {
        let i = at + p;
        if i == 0 || !text.as_bytes()[i - 1].is_ascii_alphanumeric() && text.as_bytes()[i - 1] != b'_' {
            return Some(i);
        }
        at = i + 1;
    }
    None
}

/// A literal static param (`key`) of the map an answer passes to the app `app_id`: the map
/// right after the app's name, when no other app's name comes between them.
fn app_parameter(result: &Value, app_id: &str, key: &str) -> Option<String> {
    let anchor = serde_json::to_string(app_id).ok()?;
    for text in all_strings(result) {
        let mut from = 0;
        while let Some(p) = text[from..].find(&anchor) {
            let after = from + p + anchor.len();
            if let Some(map_start) = text[after..].find("(f4i").map(|m| after + m) {
                if next_app_name(text, after).is_none_or(|n| n >= map_start) {
                    if let Some(v) = map_parameter(parenthesized(text, map_start), key) {
                        return Some(v);
                    }
                }
            }
            from = after;
        }
    }
    None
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
    /// A Bloks action that opens `app` with its static server params (keys and values).
    fn open_app(app: &str, keys: &[&str], values: &[&str]) -> String {
        let q = |v: &[&str]| v.iter().map(|x| if x.starts_with('(') { x.to_string() } else { serde_json::to_string(x).unwrap() }).collect::<Vec<_>>().join(" ");
        format!("(bk.action.bloks.OpenApp \"{app}\" (f4i (dkc \"server_params\") (dkc (f4i (dkc {}) (dkc {})))) (bk.action.core.Nop))", q(keys), q(values))
    }

    #[test]
    fn two_factor_answer_gives_its_context_and_method() {
        // The context in the entry's static params; the methods in a JSON string elsewhere.
        let action = open_app(TWO_STEP_ENTRYPOINT, &["two_step_verification_context", "flow_source"], &["CTX(1)\"x", "two_factor_login"]);
        let info = json!({"sms_two_factor_on": true, "totp_two_factor_on": false}).to_string();
        let body = json!({"layout": {"bloks_payload": {"action": action, "data": [{"data": {"initial": info}}]}}});
        assert_eq!(route(&body), Route::TwoStep { context: "CTX(1)\"x".into(), method: Some("sms") });
        // A plain context; the authenticator app first when both are on.
        let body = json!({"two_step_verification_context": " abc ", "sms_two_factor_on": "1", "totp_two_factor_on": 1});
        assert_eq!(route(&body), Route::TwoStep { context: "abc".into(), method: Some("totp") });
        // Neither said: the authenticator app, as the app falls back to.
        assert_eq!(route(&json!({"two_step_verification_context": "c"})), Route::TwoStep { context: "c".into(), method: Some("totp") });
        // WhatsApp alone: not asked for here.
        let body = json!({"two_step_verification_context": "c", "whatsapp_two_factor_on": true});
        assert_eq!(route(&body), Route::TwoStep { context: "c".into(), method: None });
    }

    #[test]
    fn emailed_code_answer_gives_the_entry_context() {
        let action = open_app(AP_ENTRYPOINT, &["context_data", "flow"], &["ENTRY-CTX", "(bk.action.i32.Const 1)"]);
        let body = json!({"layout": {"bloks_payload": {"action": action}}});
        assert_eq!(route(&body), Route::ProfileCode("ENTRY-CTX".into()));
        // Named but without its context: Instagram's page.
        let body = json!({"layout": {"bloks_payload": {"action": format!("(x \"{AP_ENTRYPOINT}\")")}}});
        assert_eq!(route(&body), Route::Checkpoint);
        // The code screen's submit context, read the same way.
        let screen = json!({"layout": {"bloks_payload": {"tree": open_app(AP_CODE_ENTRY_ASYNC, &["context_data"], &["SUBMIT"])}}});
        assert_eq!(app_parameter(&screen, AP_CODE_ENTRY_ASYNC, "context_data").as_deref(), Some("SUBMIT"));
    }

    #[test]
    fn app_params_are_the_named_apps_own_and_literal() {
        // Another app's name before the map: that map is not this app's.
        let text = format!("(a \"{AP_CODE_ENTRY}\" \"com.bloks.www.other\" (f4i (dkc \"context_data\") (dkc \"WRONG\")))");
        assert_eq!(app_parameter(&json!([text]), AP_CODE_ENTRY, "context_data"), None);
        // An expression, never evaluated: found, but empty.
        let text = open_app(AP_CODE_ENTRY, &["context_data"], &["(bk.action.f32.Const 1)"]);
        assert_eq!(app_parameter(&json!({"a": text}), AP_CODE_ENTRY, "context_data").as_deref(), Some(""));
        // A longer app name holding this one's is not it.
        let text = open_app(&format!("{AP_CODE_ENTRY}_async"), &["context_data"], &["OTHER"]);
        assert_eq!(app_parameter(&json!(text), AP_CODE_ENTRY, "context_data"), None);
        assert_eq!(expression_items("(f4i \"a)\" (b c) d)"), vec!["f4i", "\"a)\"", "(b c)", "d"]);
        assert!(expression_items("(f4i (b c)").is_empty() || expression_items("(f4i (b c)").len() < 3);
        assert_eq!(parenthesized("x (a (b) \")\") y", 2), "(a (b) \")\")");
    }

    #[test]
    fn other_answers_are_a_check_a_refusal_or_unknown() {
        let body = json!({"layout": {"bloks_payload": {"action": "(bk.action.bloks.OpenApp \"com.instagram.challenge.navigation.take_challenge\")"}}});
        assert_eq!(route(&body), Route::Checkpoint);
        assert_eq!(route(&json!({"message": "challenge_required"})), Route::Checkpoint);
        assert_eq!(route(&json!({"error_message": "The password you entered is incorrect."})), Route::Refused("The password you entered is incorrect.".into()));
        let body = json!({"layout": {"bloks_payload": {"data": [{"data": {"key": "CAA_LOGIN_FALLBACK:x"}}]}}});
        assert!(matches!(route(&body), Route::Refused(_)));
        assert_eq!(route(&json!({"layout": {}})), Route::Unknown);
    }

    #[test]
    fn code_params_are_the_apps() {
        let ids = Ids { android_id: "android-1".into(), uuid: "uuid-1".into(), family_device_id: "fam-1".into(), mid: "MID".into() };
        let v = verify_code_params(&ids, "CTX", "sms", "123456");
        assert_eq!(v["client_input_params"]["code"], "123456");
        assert_eq!(v["client_input_params"]["should_trust_device"], 1);
        assert_eq!(v["client_input_params"]["device_id"], "android-1");
        assert_eq!(v["client_input_params"]["family_device_id"], "fam-1");
        assert_eq!(v["client_input_params"]["machine_id"], "MID");
        assert_eq!(v["server_params"]["challenge"], "sms");
        assert_eq!(v["server_params"]["two_step_verification_context"], "CTX");
        assert_eq!(v["server_params"]["flow_source"], "two_factor_login");
        let p = pick_method_params(&ids, "CTX", "backup_codes");
        assert_eq!(p["client_input_params"]["selected_method"], "backup_codes");
        let entry = two_step_server(&ids, "CTX", true);
        assert_eq!(entry["family_device_id"], "fam-1");
        assert!(two_step_server(&ids, "CTX", false).get("family_device_id").is_none());
        let c = profile_code_params(&ids, "SUB", "AAC", "654321");
        assert_eq!(c["client_input_params"]["aac"], "AAC");
        assert_eq!(c["client_input_params"]["device_id"], "android-1");
        assert_eq!(c["server_params"]["device_id"], "uuid-1");
        assert_eq!(c["server_params"]["context_data"], "SUB");
        assert!(is_backup_code("12345678"));
        assert!(!is_backup_code("123456"));
        assert!(!is_backup_code("1234567a"));
    }

    #[tokio::test]
    async fn an_empty_code_is_refused_before_sending() {
        let dir = std::env::temp_dir().join(format!("omnicore-caa-{}", crate::engine::session_id()));
        std::fs::create_dir_all(&dir).unwrap();
        struct Quiet;
        impl crate::inbox::ChangeListener for Quiet {
            fn on_change(&self, _: String) {}
        }
        let inbox = std::sync::Arc::new(crate::inbox::Inbox::open(&dir, std::sync::Arc::new(Quiet)).unwrap());
        let n = Native::new(inbox, 0).unwrap();
        let p = Pending::for_test(PendingKind::TwoStep { context: "c".into(), method: "totp".into() });
        assert!(n.submit_code(&p, " - ").await.unwrap_err().to_string().contains("Enter the code"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
