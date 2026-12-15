//! Meta's encrypted backups of Messenger chats ("Labyrinth"), as messenger.com reaches them
//! (lab captures and the page's JS, 26 Nov 2026).
//!
//! A new device sees only the encrypted messages that arrive after it registered; the older
//! ones are in the account's backup. messenger.com restores it in three stages:
//!
//! 1. **The backup's state** (GraphQL `useMWEncryptedBackupsFetchBackupIdsV2Query`): whether a
//!    backup exists and which "virtual devices" can open it (`HSM` = the PIN, `BLOCK_STORE` and
//!    `GOOGLE_ONE_AUTO_BACKUP` = Android phones); then Vesta's `…LoginProviderInitQuery`: whether
//!    a PIN is registered and how many attempts are left. Both are read-only.
//! 2. **Vesta** (Meta's HSM fleet): an OPAQUE login with the PIN as the password —
//!    `…BeginLoginMutation` (opaque L1 → L2 + signature), `…FinishLoginMutation` (L3 → login
//!    payload), all computed by Meta's `vesta_client.wasm` (OPAQUE client, island Ed25519 / RSA
//!    key checks, payload unpacking). Its result is the backup's *recovery code* (the same secret
//!    as the 40-digit code Messenger offers instead of a PIN). Every failed login uses one of the
//!    PIN's few attempts; at 0 the HSM locks the backup.
//! 3. **Labyrinth** ("Minos" in the JS, its own `ebminos` wasm): with the recovery code, this
//!    device joins the backup (`EBAddDeviceGraphQLEBFetchVirtualDeviceInfoQuery`, epochs,
//!    `EBAddDeviceMutation`), then reads the mailbox a page at a time per thread
//!    (`EBMessageRangeQueryForThreadsQuery`) and decrypts each message.
//!
//! All three stages are here: `status` (stage 1), `recover_code` (stage 2, `vesta.rs` for the
//! OPAQUE client), `fetch_virtual_device` / `add_device` / `fetch_range` (stage 3,
//! `labyrinth.rs` for the formats). Every check that needs no PIN attempt comes first: the
//! island keys must be signed by Meta's roots, L2 by the island, and a wrong PIN is seen
//! locally (the envelope doesn't open) before L3 is sent. Mosaik never uses the last attempt,
//! and doesn't send the same refused PIN twice.

use std::sync::Mutex;

use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use zeroize::Zeroizing;

use super::labyrinth::{self, Decrypted, Enrollment, HistoryDevice, MessageRange, VirtualDevice};
use super::session::Session;
use super::vesta::{self, VestaError};

/// Product name Vesta knows Messenger's backups by.
pub const PRODUCT_USE_CASE: &str = "MSGR_ENC_BACKUP";
/// Vesta's client API version as the page sends it (Nov 2026).
const VESTA_API_VERSION: i64 = 6;
/// Messenger's backup PINs have 6 digits (`MWEBPinCodeSize.EB_PIN_CODE_SIZE`).
pub const PIN_DIGITS: usize = 6;
/// The login asks for the PIN only when this is true, and only with the "messenger_backup"
/// Labs feature on (`Engine::labs`, off by default). Stages 2 and 3 are written and checked
/// offline (OPAQUE against a transcript of the reference library, Labyrinth against crafted
/// fixtures, the whole flow against a fake server), not yet against Meta's servers.
pub const RESTORE_READY: bool = true;

/// Persisted query IDs of messenger.com (they change with Meta's releases; seen Nov 2026).
pub mod doc {
    pub type Doc = (&'static str, &'static str);
    pub const BACKUP_IDS: Doc = ("useMWEncryptedBackupsFetchBackupIdsV2Query", "25220416984279164");
    pub const VESTA_LOGIN_INIT: Doc = ("VestaServerGraphQLLoginProviderInitQuery", "28587565877599806");
    pub const VESTA_BEGIN: Doc = ("VestaServerGraphQLLoginProviderBeginLoginMutation", "28781838094734033");
    pub const VESTA_FINISH: Doc = ("VestaServerGraphQLLoginProviderFinishLoginMutation", "28557176640587196");
    pub const VIRTUAL_DEVICE: Doc = ("EBAddDeviceGraphQLEBFetchVirtualDeviceInfoQuery", "27078903168382564");
    pub const ADD_DEVICE: Doc = ("EBAddDeviceMutation", "26934669346130743");
    pub const MESSAGE_RANGE: Doc = ("EBMessageRangeQueryForThreadsQuery", "28543107645309813");
}

/// One GraphQL call: messenger.com in the app, a fake server in the tests. The answer is the
/// first JSON document (`{data: …}` or `{errors: …}`).
pub trait Gql {
    fn call(&self, doc: doc::Doc, variables: Value) -> impl std::future::Future<Output = Result<Value, String>> + Send;
}

/// messenger.com, with a page's session.
pub struct Web<'a> {
    pub http: &'a wreq::Client,
    pub session: &'a Session,
}

impl Gql for Web<'_> {
    fn call(&self, doc: doc::Doc, variables: Value) -> impl std::future::Future<Output = Result<Value, String>> + Send {
        let (http, s) = (self.http, self.session);
        async move { graphql(http, s, doc, &variables).await }
    }
}

/// The `data.<name>` of an answer (null when the server gave null); GraphQL errors as errors.
fn field(answer: &Value, name: &str) -> Result<Value, String> {
    if let Some(e) = answer["errors"].as_array().and_then(|a| a.first()) {
        return Err(format!("{name}: {}", e["message"].as_str().unwrap_or("GraphQL error")));
    }
    if answer["error"].is_number() {
        return Err(format!("{name}: error {}", answer["error"]));
    }
    answer["data"].get(name).cloned().ok_or_else(|| format!("{name}: missing in the answer"))
}

/// What the account's backup looks like, without the PIN.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BackupStatus {
    /// A backup exists (an `xfb_backup` with an id).
    pub exists: bool,
    pub opted_out: bool,
    /// The PIN (HSM) is one of the ways in.
    pub hsm: bool,
    /// Another device of the account can approve a restore with a one-time code.
    pub otc_devices: bool,
    /// Messenger's onboarding state (`BACKUP_CREATED`, …).
    pub onboarding: String,
    /// Vesta knows a PIN for this account (None when that wasn't asked).
    pub pin_registered: Option<bool>,
    pub attempts_remaining: Option<i64>,
}

impl BackupStatus {
    /// Asking for the PIN makes sense: a backup the PIN opens, with attempts left.
    pub fn wants_pin(&self) -> bool {
        self.exists && !self.opted_out && self.hsm && self.pin_registered != Some(false) && self.attempts_remaining != Some(0)
    }
}

/// The backup's identity: its ID, the account that manages its keys, and the HSM's ID for it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Backup {
    pub id: String,
    /// `encryption_management_delegator_id` (empty: the account itself).
    pub delegator_id: String,
    /// The `client_generated_id` of the backup's HSM virtual device: Vesta's `fbid`.
    pub vesta_id: String,
}

/// Why a restore didn't happen.
#[derive(Debug, Clone, PartialEq)]
pub enum RestoreError {
    /// Not 6 digits (nothing was sent).
    BadPin,
    /// No backup the PIN opens.
    NoBackup,
    /// Vesta reports no attempts left: the backup is locked.
    Locked,
    /// One attempt left: Mosaik leaves it to Messenger's own app (nothing was sent).
    LastAttempt,
    /// This PIN was already refused in this session (nothing was sent).
    SamePin,
    /// The PIN didn't open the backup.
    WrongPin { attempts_left: Option<i64> },
    /// Vesta or the backup refused, with its error code.
    Rejected(String),
    /// An answer that isn't what the protocol says (bad signature, form): nothing more was sent.
    Invalid(String),
    /// Messenger couldn't be asked.
    Network(String),
}

impl RestoreError {
    /// The text for the PIN screen and its arguments (the app's `tr` formats it).
    pub fn message(&self) -> (&'static str, Vec<String>) {
        let m = match self {
            Self::BadPin => "The PIN has 6 digits.",
            Self::NoBackup => "This account has no backup that a PIN opens.",
            Self::Locked => "No attempts left for this PIN: Messenger locked the backup.",
            Self::LastAttempt => "Only one PIN attempt is left: restore your chats in Messenger's app, where the PIN can be reset.",
            Self::SamePin => "This PIN was already refused. Check it in Messenger's app.",
            Self::WrongPin { attempts_left: Some(n) } => return ("Wrong PIN. Attempts left: %1$s.", vec![n.to_string()]),
            Self::WrongPin { attempts_left: None } => "Wrong PIN.",
            Self::Rejected(_) => "Messenger refused to open the backup. Try again later, or leave the PIN empty to finish.",
            Self::Invalid(_) => "Messenger's backup answered in a way Mosaik doesn't know: nothing more was sent. Leave the PIN empty to finish.",
            Self::Network(_) => "Messenger can't be reached right now. Try again later.",
        };
        (m, Vec::new())
    }

    /// Asking for the PIN again makes sense.
    pub fn retry(&self) -> bool {
        !matches!(self, Self::Locked | Self::LastAttempt | Self::NoBackup)
    }
}

impl std::fmt::Display for RestoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongPin { attempts_left } => write!(f, "wrong PIN ({attempts_left:?} attempts left)"),
            Self::Rejected(code) => write!(f, "refused: {code}"),
            Self::Invalid(what) => write!(f, "invalid answer: {what}"),
            Self::Network(e) => write!(f, "network: {e}"),
            other => f.write_str(other.message().0),
        }
    }
}

impl From<labyrinth::LabyrinthError> for RestoreError {
    fn from(e: labyrinth::LabyrinthError) -> Self {
        Self::Invalid(e.0)
    }
}

/// Checks a typed PIN: 6 digits once spaces are dropped. The digits come back in a buffer
/// that is wiped when dropped.
pub fn normalize_pin(typed: &str) -> Result<Zeroizing<String>, RestoreError> {
    let pin: Zeroizing<String> = Zeroizing::new(typed.chars().filter(|c| !c.is_whitespace()).collect());
    if pin.chars().count() == PIN_DIGITS && pin.chars().all(|c| c.is_ascii_digit()) {
        Ok(pin)
    } else {
        Err(RestoreError::BadPin)
    }
}

/// PINs refused, as HMACs under a random key (never the digits): the same PIN isn't sent
/// twice, so a mistake can't burn more than one attempt. Kept in a file of the account's data
/// (owner-only, [keep_refused_in]) so a restart doesn't forget them; forgotten after a restore
/// that worked.
struct Refused {
    key: Option<[u8; 32]>,
    tags: Vec<[u8; 32]>,
    file: Option<std::path::PathBuf>,
}

static REFUSED: Mutex<Refused> = Mutex::new(Refused { key: None, tags: Vec::new(), file: None });

fn refused() -> std::sync::MutexGuard<'static, Refused> {
    REFUSED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where refused PINs are kept between runs: the key, then each tag (32 bytes each).
pub fn keep_refused_in(path: std::path::PathBuf) {
    let mut r = refused();
    if r.file.as_ref() == Some(&path) {
        return;
    }
    if let Some((key, tags)) = load_refused(&path) {
        r.key = Some(key);
        r.tags = tags;
    }
    r.file = Some(path);
}

fn load_refused(path: &std::path::Path) -> Option<([u8; 32], Vec<[u8; 32]>)> {
    let raw = std::fs::read(path).ok().filter(|r| r.len() >= 32 && r.len() % 32 == 0)?;
    let mut chunks = raw.chunks_exact(32).map(|c| <[u8; 32]>::try_from(c).expect("32 bytes"));
    Some((chunks.next()?, chunks.collect()))
}

impl Refused {
    fn tag(&mut self, account: &str, pin: &[u8]) -> [u8; 32] {
        let key = *self.key.get_or_insert_with(|| {
            let mut k = [0u8; 32];
            getrandom::getrandom(&mut k).expect("system RNG");
            k
        });
        let mut m = Hmac::<Sha256>::new_from_slice(&key).expect("hmac key");
        m.update(account.as_bytes());
        m.update(&[0]);
        m.update(pin);
        m.finalize().into_bytes().into()
    }

    fn add(&mut self, tag: [u8; 32]) {
        self.tags.push(tag);
        self.save();
    }

    fn forget(&mut self) {
        self.tags.clear();
        if let Some(f) = &self.file {
            let _ = std::fs::remove_file(f);
        }
    }

    fn save(&self) {
        let (Some(f), Some(key)) = (&self.file, &self.key) else { return };
        let mut raw = key.to_vec();
        self.tags.iter().for_each(|t| raw.extend_from_slice(t));
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        if let Err(e) = o.open(f).and_then(|mut h| std::io::Write::write_all(&mut h, &raw)) {
            log::warn!("messenger backup: refused PINs not kept ({:?})", e.kind());
        }
    }
}

/// After a restore that worked: no refused PIN to remember.
pub fn forget_refused() {
    refused().forget();
}

/// The attempts Vesta says are left: a number, or a number written as text.
fn attempts_of(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

/// One messenger.com GraphQL call (persisted query), as the page makes it; the first JSON
/// document of the answer.
pub async fn graphql(http: &wreq::Client, s: &Session, (name, doc_id): (&str, &str), variables: &Value) -> Result<Value, String> {
    let fbid = s.fbid.to_string();
    let form = [
        ("av", fbid.as_str()),
        ("__user", fbid.as_str()),
        ("__a", "1"),
        ("__comet_req", "105"),
        ("fb_dtsg", s.fb_dtsg.as_str()),
        ("jazoest", s.jazoest.as_str()),
        ("lsd", s.lsd.as_str()),
        ("fb_api_caller_class", "RelayModern"),
        ("fb_api_req_friendly_name", name),
        ("variables", &variables.to_string()),
        ("server_timestamps", "true"),
        ("doc_id", doc_id),
    ];
    let resp = http
        .post("https://www.messenger.com/api/graphql/")
        .header("User-Agent", &s.user_agent)
        .headers(crate::client_id::hints_for(&s.user_agent))
        .header("Cookie", &s.cookies)
        .header("Origin", "https://www.messenger.com")
        .header("Referer", "https://www.messenger.com/")
        .header("Sec-Fetch-Site", "same-origin")
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Dest", "empty")
        .header("X-FB-Friendly-Name", name)
        .header("X-FB-LSD", &s.lsd)
        .form(&form)
        .send()
        .await
        .map_err(|e| format!("graphql {name}: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| format!("graphql {name}: {e}"))?;
    if !status.is_success() {
        return Err(format!("graphql {name}: {status}"));
    }
    let doc = first_document(&text).ok_or_else(|| format!("graphql {name}: not JSON ({} bytes)", text.len()))?;
    if rate_limited(&doc) {
        return Err(format!("graphql {name}: {RATE_LIMITED}"));
    }
    Ok(doc)
}

/// Meta's GraphQL error code for "too many requests" (top-level `error` or one of `errors`).
const GRAPHQL_RATE_LIMITED: i64 = 1675004;
/// How a rate-limited call's error reads (callers look for it).
pub const RATE_LIMITED: &str = "rate limited by Messenger";

/// Whether a GraphQL answer says the account sends too many requests: a temporary refusal,
/// not a broken request, so it is not worth retrying at once.
pub fn rate_limited(doc: &Value) -> bool {
    doc["error"].as_i64() == Some(GRAPHQL_RATE_LIMITED)
        || doc["errors"].as_array().is_some_and(|errs| errs.iter().any(|e| e["code"].as_i64() == Some(GRAPHQL_RATE_LIMITED)))
}

/// The first JSON document of an answer (Relay streams several, one per line; old answers
/// start with `for (;;);`).
fn first_document(text: &str) -> Option<Value> {
    let text = text.trim_start().trim_start_matches("for (;;);");
    serde_json::Deserializer::from_str(text).into_iter::<Value>().next()?.ok()
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

/// Reads `useMWEncryptedBackupsFetchBackupIdsV2Query`'s answer.
fn parse_backup_ids(v: &Value) -> (BackupStatus, Backup) {
    let data = &v["data"];
    let b = &data["xfb_backup"];
    let devices = b["virtual_devices"].as_array().cloned().unwrap_or_default();
    let st = BackupStatus {
        exists: b["id"].as_str().is_some_and(|s| !s.is_empty()),
        opted_out: b["is_user_opted_out"].as_bool().unwrap_or(false),
        hsm: devices.iter().any(|d| d["device_type"] == "HSM"),
        otc_devices: b["has_otc_eligible_devices"].as_bool().unwrap_or(false),
        onboarding: data["xfb_eb_user_preferences"]["onboarding_decision"].as_str().unwrap_or_default().to_string(),
        pin_registered: None,
        attempts_remaining: None,
    };
    let backup = Backup {
        id: text_of(&b["id"]),
        delegator_id: text_of(&b["encryption_management_delegator_id"]),
        vesta_id: devices.iter().filter(|d| d["device_type"] == "HSM").map(|d| text_of(&d["client_generated_id"])).filter(|s| !s.is_empty()).last().unwrap_or_default(),
    };
    (st, backup)
}

/// Vesta's login init: the PIN's state and the island keys (with their signatures by a root).
#[derive(Debug, Clone, Default)]
struct VestaInit {
    registered: bool,
    attempts: Option<i64>,
    rsa_key: Vec<u8>,
    rsa_sig: Vec<u8>,
    ed_key: Vec<u8>,
    ed_sig: Vec<u8>,
}

/// Vesta's fields are base64url without padding (accepted with it too).
fn b64url(v: &Value) -> Vec<u8> {
    let s = v.as_str().unwrap_or_default().trim_end_matches('=');
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(s).unwrap_or_default()
}

fn b64url_encode(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn parse_vesta_init(i: &Value) -> Option<VestaInit> {
    Some(VestaInit {
        registered: i["is_registered"].as_bool()?,
        attempts: attempts_of(&i["attempts_remaining"]),
        rsa_key: b64url(&i["base64url_encoded_island_rsa_pub"]),
        rsa_sig: b64url(&i["base64url_encoded_island_rsa_pub_signature"]),
        ed_key: b64url(&i["base64url_encoded_island_ed25519_pub"]),
        ed_sig: b64url(&i["base64url_encoded_island_ed25519_pub_signature"]),
    })
}

fn vesta_request(vesta_id: &str) -> serde_json::Map<String, Value> {
    let mut m = serde_json::Map::new();
    m.insert("fbid".into(), json!(vesta_id));
    m.insert("product_use_case".into(), json!(PRODUCT_USE_CASE));
    m.insert("vesta_client_api_version".into(), json!(VESTA_API_VERSION));
    m
}

async fn vesta_init<G: Gql>(g: &G, vesta_id: &str) -> Result<Option<VestaInit>, String> {
    let answer = g.call(doc::VESTA_LOGIN_INIT, json!({ "request": vesta_request(vesta_id) })).await?;
    Ok(parse_vesta_init(&field(&answer, "fbid_based_auth_layer_vesta_login_init")?))
}

/// The backup's state, its identity and Vesta's init (stage 1). Read-only: no PIN attempt.
async fn state<G: Gql>(g: &G, fbid: &str) -> Result<(BackupStatus, Backup, Option<VestaInit>), String> {
    let ids = g.call(doc::BACKUP_IDS, json!({})).await?;
    let (mut st, backup) = parse_backup_ids(&ids);
    let mut init = None;
    if st.exists && st.hsm {
        // Vesta knows the backup by its HSM device's ID (the account's ID when none is given).
        let vesta_id = if backup.vesta_id.is_empty() { fbid } else { backup.vesta_id.as_str() };
        match vesta_init(g, vesta_id).await {
            Ok(Some(i)) => {
                st.pin_registered = Some(i.registered);
                st.attempts_remaining = i.attempts;
                init = Some(i);
            }
            Ok(None) => log::warn!("messenger backup: Vesta's login init had no state"),
            Err(e) => log::warn!("messenger backup: {e:.160}"),
        }
    }
    Ok((st, backup, init))
}

/// The backup's state (stage 1). Read-only: uses no PIN attempt.
pub async fn status(http: &wreq::Client, s: &Session) -> Result<BackupStatus, String> {
    Ok(state(&Web { http, session: s }, &s.fbid.to_string()).await?.0)
}

/// How an OPAQUE login starts (`vesta::begin`; fixed randomness in the tests).
type Begin = fn(&[u8]) -> vesta::Res<(vesta::Login, Vec<u8>)>;

/// Stage 2: the OPAQUE login with the PIN, to the backup's recovery code. `roots` are the
/// island keys' trust roots (`vesta::TRUST_ROOTS`). Nothing is sent before the island keys
/// check out, and L3 only once the PIN opened the envelope locally.
async fn recover_code<G: Gql>(g: &G, vesta_id: &str, init: &VestaInit, pin: &[u8], roots: &[&str], begin: Begin) -> Result<Zeroizing<Vec<u8>>, RestoreError> {
    if !vesta::island_key_trusted(roots, &init.rsa_key, &init.rsa_sig) || !vesta::island_key_trusted(roots, &init.ed_key, &init.ed_sig) || init.ed_key.len() != 32 {
        return Err(RestoreError::Invalid("island keys not signed by Meta's roots".into()));
    }
    let (login, l1) = begin(pin).map_err(|e| RestoreError::Invalid(e.to_string()))?;
    let mut input = vesta_request(vesta_id);
    input.insert("vesta_client_protocol_version".into(), json!(1));
    input.insert("base64url_encoded_opaque_l1".into(), json!(b64url_encode(&l1)));
    let answer = g.call(doc::VESTA_BEGIN, json!({ "input": input })).await.map_err(RestoreError::Network)?;
    let begun = field(&answer, "fbid_based_auth_layer_vesta_begin_login").map_err(RestoreError::Rejected)?;
    let (l2, sig) = (b64url(&begun["base64url_encoded_opaque_l2"]), b64url(&begun["base64url_encoded_opaque_l2_sig"]));
    if !vesta::l2_signed(&init.ed_key, &l2, &sig) {
        return Err(RestoreError::Invalid("L2 not signed by the island".into()));
    }
    let done = match login.finish(&l2) {
        Ok(d) => d,
        Err(VestaError::WrongPin) => return Err(RestoreError::WrongPin { attempts_left: None }),
        Err(e) => return Err(RestoreError::Invalid(e.to_string())),
    };
    input.remove("base64url_encoded_opaque_l1");
    input.insert("base64url_encoded_opaque_l3".into(), json!(b64url_encode(&done.ke3)));
    let answer = g.call(doc::VESTA_FINISH, json!({ "input": input })).await.map_err(RestoreError::Network)?;
    let fin = field(&answer, "fbid_based_auth_layer_vesta_finish_login_v2").map_err(RestoreError::Rejected)?;
    if fin.is_null() {
        return Err(RestoreError::Invalid("no login result".into()));
    }
    if fin["__typename"] == "XFBVestaError" || fin["login_success"].as_bool() != Some(true) {
        let code = fin["vesta_error_code"].as_str().unwrap_or("unknown").to_string();
        return Err(match attempts_of(&fin["attempts_remaining"]) {
            Some(n) if n <= 0 => RestoreError::Locked,
            Some(n) => RestoreError::WrongPin { attempts_left: Some(n) },
            None => RestoreError::Rejected(code),
        });
    }
    let payload = b64url(&fin["base64url_encoded_login_payload"]);
    vesta::unpack_login_payload(&payload, &done.session_key, &done.export_key).map_err(|e| RestoreError::Invalid(e.to_string()))
}

/// Stage 3a: the backup's virtual device, from the recovery code.
async fn fetch_virtual_device<G: Gql>(g: &G, backup: &Backup, fbid: &str, code: &[u8]) -> Result<VirtualDevice, RestoreError> {
    let owner = if backup.delegator_id.is_empty() { fbid } else { backup.delegator_id.as_str() };
    let (id, blob_key) = labyrinth::derive_virtual_device(code, owner)?;
    let vars = json!({ "request_uuid": owner, "virtual_device_id": base64::engine::general_purpose::STANDARD.encode(&id) });
    let answer = g.call(doc::VIRTUAL_DEVICE, vars).await.map_err(RestoreError::Network)?;
    let v = field(&answer, "fetch_virtual_device_info_for_device_addition_v2").map_err(RestoreError::Rejected)?;
    let info = labyrinth::parse_virtual_device(&v)?;
    Ok(VirtualDevice { id, blob_key, info })
}

/// Stage 3b: this device joins the backup. The device comes back with the ID the server gave.
pub async fn add_device<G: Gql>(g: &G, enrollment: Enrollment) -> Result<HistoryDevice, RestoreError> {
    let trace = enrollment.info["trace_id"].clone();
    let vars = json!({ "input": { "device_info": enrollment.info, "family_device_id": "", "ls_device_id": "", "request_uuid": trace } });
    let answer = g.call(doc::ADD_DEVICE, vars).await.map_err(RestoreError::Network)?;
    let r = field(&answer, "xfb_eb_add_device").map_err(RestoreError::Rejected)?;
    if let Some(code) = r["code"].as_str().filter(|c| !c.is_empty()) {
        return Err(RestoreError::Rejected(code.to_string()));
    }
    let id = text_of(&r["device_id"]);
    if id.is_empty() {
        return Err(RestoreError::Invalid("no device ID".into()));
    }
    let mut device = enrollment.device;
    device.id = id;
    Ok(device)
}

/// Who restores: the account, the page's registration ID and the encrypted chats' identity.
pub struct Identity {
    pub fbid: String,
    /// `MessengerWebInitData.sessionId` of the page.
    pub registration_id: String,
    /// The encrypted chats' identity key pair (private, public).
    pub armadillo: (Zeroizing<[u8; 32]>, [u8; 32]),
}

/// Stages 1 to 3a: from the PIN to this device's enrollment, ready for `add_device` (keep its
/// device first: the server may enroll it even if its answer is lost). The PIN is wiped on
/// return.
pub async fn prepare_with_pin<G: Gql>(g: &G, who: &Identity, pin: Zeroizing<String>) -> Result<Enrollment, RestoreError> {
    prepare_with(g, who, pin, &vesta::TRUST_ROOTS, vesta::begin).await
}

async fn prepare_with<G: Gql>(g: &G, who: &Identity, pin: Zeroizing<String>, roots: &[&str], begin: Begin) -> Result<Enrollment, RestoreError> {
    if pin.len() != PIN_DIGITS {
        return Err(RestoreError::BadPin);
    }
    if who.registration_id.is_empty() || who.fbid.is_empty() {
        return Err(RestoreError::Invalid("no page registration ID".into()));
    }
    let tag = refused().tag(&who.fbid, pin.as_bytes());
    if refused().tags.contains(&tag) {
        return Err(RestoreError::SamePin);
    }
    let (st, backup, init) = state(g, &who.fbid).await.map_err(RestoreError::Network)?;
    if !(st.exists && st.hsm) || backup.vesta_id.is_empty() || st.pin_registered == Some(false) {
        return Err(RestoreError::NoBackup);
    }
    let Some(init) = init else { return Err(RestoreError::Network("no Vesta state".into())) };
    // Without a count, the last attempt can't be told apart: nothing is sent.
    match init.attempts {
        Some(n) if n <= 0 => return Err(RestoreError::Locked),
        Some(1) => return Err(RestoreError::LastAttempt),
        Some(_) => {}
        None => return Err(RestoreError::Invalid("Vesta didn't say how many attempts are left".into())),
    }
    let code = match recover_code(g, &backup.vesta_id, &init, pin.as_bytes(), roots, begin).await {
        Ok(c) => c,
        Err(RestoreError::WrongPin { attempts_left }) => {
            refused().add(tag);
            // The count after the refusal (read-only), when the answer didn't give it.
            let left = match attempts_left {
                Some(n) => Some(n),
                None => vesta_init(g, &backup.vesta_id).await.ok().flatten().and_then(|i| i.attempts),
            };
            return Err(if left == Some(0) { RestoreError::Locked } else { RestoreError::WrongPin { attempts_left: left } });
        }
        Err(e) => return Err(e),
    };
    drop(pin);
    let dev = fetch_virtual_device(g, &backup, &who.fbid, &code).await?;
    drop(code);
    let epochs = labyrinth::derive_epochs(&dev)?;
    let armadillo = (&*who.armadillo.0, &who.armadillo.1);
    Ok(labyrinth::prepare_enrollment(&dev, &backup.id, &who.registration_id, armadillo, epochs)?)
}

/// Stage 3c: one page of a thread's mailbox (`count` messages before or after `timestamp_ms`).
/// The epochs it brings are added to `dev` (the caller keeps the device).
pub async fn fetch_range<G: Gql>(g: &G, dev: &mut HistoryDevice, thread_id: &str, before: bool, timestamp_ms: i64, count: u32) -> Result<MessageRange, RestoreError> {
    let payload = labyrinth::restore_payload(dev, thread_id, before, timestamp_ms, count)?;
    let vars = json!({
        "app_id": super::session::APP_ID,
        "includeAttachmentData": true,
        "restore_payload_strings": [payload],
        "restore_type": "RANGE_QUERY_RESTORE",
    });
    let answer = g.call(doc::MESSAGE_RANGE, vars).await.map_err(RestoreError::Network)?;
    let viewer = field(&answer, "viewer").map_err(RestoreError::Rejected)?;
    let range = labyrinth::parse_range(&viewer, &dev.backup_id)?;
    if let Some(set) = &range.epoch_derivation_set {
        dev.apply_epochs(set)?;
    }
    Ok(range)
}

/// A page of a thread's history, decrypted: the messages (oldest first), whether there are
/// older ones, and the timestamp to ask the next older page from.
pub struct Page {
    pub messages: Vec<Decrypted>,
    pub more_before: bool,
    pub next_before_ms: i64,
}

/// Reads and decrypts one page before `before_ms` of a chat (`thread_id`: the other person's
/// fbid, or the group's ID).
pub async fn history_page<G: Gql>(g: &G, dev: &mut HistoryDevice, self_id: &str, thread_id: &str, is_group: bool, before_ms: i64, count: u32) -> Result<Page, RestoreError> {
    let range = fetch_range(g, dev, thread_id, true, before_ms, count).await?;
    let info = range.message_range_info.clone().unwrap_or_default();
    let more_before = info.has_more_before == Some(true);
    if more_before && info.next_message_timestamp_ms_before >= before_ms {
        return Err(RestoreError::Invalid("history cursor did not move back".into()));
    }
    let mut messages = labyrinth::decrypt_range(&range, dev, thread_id, self_id, is_group);
    messages.sort_by(|a, b| a.timestamp_ms.cmp(&b.timestamp_ms).then_with(|| a.id.cmp(&b.id)));
    Ok(Page { messages, more_before, next_before_ms: info.next_message_timestamp_ms_before })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn pins() {
        assert_eq!(normalize_pin(" 12 34 56 ").unwrap().as_str(), "123456");
        assert_eq!(normalize_pin("12345"), Err(RestoreError::BadPin));
        assert_eq!(normalize_pin("1234567"), Err(RestoreError::BadPin));
        assert_eq!(normalize_pin("12a456"), Err(RestoreError::BadPin));
        assert_eq!(normalize_pin("١٢٣٤٥٦"), Err(RestoreError::BadPin));
    }

    #[test]
    fn backup_answers() {
        // The shape seen on lab account B (ids replaced).
        let ids = json!({ "data": {
            "xfb_backup": { "id": "1", "backup_tenancy": "PRODUCTION", "is_user_opted_out": false, "has_otc_eligible_devices": true,
                "virtual_devices": [{ "device_type": "GOOGLE_ONE_AUTO_BACKUP" }, { "device_type": "BLOCK_STORE" }, { "device_type": "HSM", "client_generated_id": "77" }],
                "devices": { "edges": [] } },
            "xfb_eb_user_preferences": { "onboarding_decision": "BACKUP_CREATED", "id": "2" } } });
        let (mut st, backup) = parse_backup_ids(&ids);
        assert!(st.exists && st.hsm && st.otc_devices && !st.opted_out);
        assert_eq!(st.onboarding, "BACKUP_CREATED");
        assert_eq!(backup, Backup { id: "1".into(), delegator_id: String::new(), vesta_id: "77".into() });
        assert!(st.wants_pin());
        let i = parse_vesta_init(&json!({ "is_registered": true, "attempts_remaining": 0 })).unwrap();
        st.pin_registered = Some(i.registered);
        st.attempts_remaining = i.attempts;
        assert!(!st.wants_pin());
        assert!(!parse_backup_ids(&json!({ "data": { "xfb_backup": null } })).0.exists);
        assert_eq!(first_document("for (;;);{\"a\":1}\n{\"b\":2}"), Some(json!({ "a": 1 })));
        assert!(field(&json!({ "errors": [{ "message": "nope" }] }), "x").is_err());
        assert_eq!(field(&json!({ "data": { "x": null } }), "x"), Ok(Value::Null));
    }

    #[test]
    fn rate_limits_are_recognized() {
        assert!(rate_limited(&json!({ "error": 1675004, "errorSummary": "Too many requests" })));
        assert!(rate_limited(&json!({ "data": null, "errors": [{ "message": "x", "code": 1675004 }] })));
        assert!(!rate_limited(&json!({ "errors": [{ "message": "x", "code": 1357004 }] })));
        assert!(!rate_limited(&json!({ "data": {} })));
    }

    // ---- A whole restore against a fake server ----

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn opaque(name: &str) -> Vec<u8> {
        hex(include_str!("testdata/vesta_opaque.txt").lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('=')).unwrap())
    }

    /// The reference transcript's client randomness (see `testdata/vesta_opaque.txt`).
    fn fixed_begin(pin: &[u8]) -> vesta::Res<(vesta::Login, Vec<u8>)> {
        vesta::begin_with(pin, &[0x11; 64], &[0x22; 32], &[0x33; 64])
    }

    /// Plays Meta's side: answers by document, records what was sent.
    struct Fake {
        answers: Mutex<BTreeMap<&'static str, Value>>,
        sent: Mutex<Vec<(&'static str, Value)>>,
    }

    impl Gql for Fake {
        fn call(&self, doc: doc::Doc, variables: Value) -> impl std::future::Future<Output = Result<Value, String>> + Send {
            self.sent.lock().unwrap().push((doc.0, variables));
            let a = self.answers.lock().unwrap().get(doc.0).cloned().ok_or_else(|| format!("unexpected {}", doc.0));
            async move { a }
        }
    }

    impl Fake {
        fn names(&self) -> Vec<&'static str> {
            self.sent.lock().unwrap().iter().map(|(n, _)| *n).collect()
        }
    }

    /// The DigestInfo prefix of SHA-256 (RFC 8017 section 9.2, note 1).
    fn pkcs1_sha256() -> rsa::Pkcs1v15Sign {
        rsa::Pkcs1v15Sign { hash_len: Some(32), prefix: Box::new(*b"\x30\x31\x30\x0d\x06\x09\x60\x86\x48\x01\x65\x03\x04\x02\x01\x05\x00\x04\x20") }
    }

    /// A server whose backup is opened by PIN 123456 (the transcript's) and holds a virtual
    /// device made for the transcript's recovery code. Returns it with its (test) trust root.
    fn server(attempts: i64) -> (Fake, String) {
        use rsa::pkcs8::EncodePublicKey as _;
        let root_key = rsa::RsaPrivateKey::new(&mut rand_core::OsRng, 1024).unwrap();
        let root = base64::engine::general_purpose::STANDARD.encode(root_key.to_public_key().to_public_key_der().unwrap().as_bytes());
        let sign = |k: &[u8]| root_key.sign(pkcs1_sha256(), &<Sha256 as sha2::Digest>::digest(k)).unwrap();
        let island = ed25519_dalek::SigningKey::from_bytes(&[0x42; 32]);
        let rsa_island = b"an island RSA key".to_vec();
        let l2 = opaque("ok.l2");
        let mut signed = vec![2u8];
        signed.extend_from_slice(&l2);
        let l2_sig = ed25519_dalek::Signer::sign(&island, &signed).to_bytes();
        let vd = labyrinth::fixture_info(&opaque("ok.code"), "100").0;
        let answers = BTreeMap::from([
            (doc::BACKUP_IDS.0, json!({ "data": { "xfb_backup": { "id": "B1", "virtual_devices": [{ "device_type": "HSM", "client_generated_id": "900" }] } } })),
            (
                doc::VESTA_LOGIN_INIT.0,
                json!({ "data": { "fbid_based_auth_layer_vesta_login_init": {
                    "is_registered": true, "attempts_remaining": attempts,
                    "base64url_encoded_island_rsa_pub": b64url_encode(&rsa_island), "base64url_encoded_island_rsa_pub_signature": b64url_encode(&sign(&rsa_island)),
                    "base64url_encoded_island_ed25519_pub": b64url_encode(island.verifying_key().as_bytes()),
                    "base64url_encoded_island_ed25519_pub_signature": b64url_encode(&sign(island.verifying_key().as_bytes())) } } }),
            ),
            (
                doc::VESTA_BEGIN.0,
                json!({ "data": { "fbid_based_auth_layer_vesta_begin_login": {
                    "base64url_encoded_opaque_l2": b64url_encode(&l2), "base64url_encoded_opaque_l2_sig": b64url_encode(&l2_sig) } } }),
            ),
            (
                doc::VESTA_FINISH.0,
                json!({ "data": { "fbid_based_auth_layer_vesta_finish_login_v2": {
                    "__typename": "XFBVestaLoginSuccess", "login_success": true, "base64url_encoded_login_payload": b64url_encode(&opaque("ok.payload")) } } }),
            ),
            (doc::VIRTUAL_DEVICE.0, json!({ "data": { "fetch_virtual_device_info_for_device_addition_v2": { "ok": true, "data": vd } } })),
            (doc::ADD_DEVICE.0, json!({ "data": { "xfb_eb_add_device": { "device_id": "D9", "code": null } } })),
        ]);
        (Fake { answers: Mutex::new(answers), sent: Mutex::new(Vec::new()) }, root)
    }

    fn who(fbid: &str) -> Identity {
        let private = Zeroizing::new([0x51u8; 32]);
        let public = curve25519_dalek::montgomery::MontgomeryPoint::mul_base_clamped(*private).to_bytes();
        Identity { fbid: fbid.into(), registration_id: "reg".into(), armadillo: (private, public) }
    }

    fn run<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
    }

    #[test]
    fn restore_end_to_end() {
        let (fake, root) = server(5);
        let roots = [root.as_str()];
        let e = run(prepare_with(&fake, &who("100"), Zeroizing::new("123456".into()), &roots, fixed_begin)).unwrap();
        assert_eq!(fake.names(), [doc::BACKUP_IDS.0, doc::VESTA_LOGIN_INIT.0, doc::VESTA_BEGIN.0, doc::VESTA_FINISH.0, doc::VIRTUAL_DEVICE.0]);
        {
            let sent = fake.sent.lock().unwrap();
            // Vesta is asked with the HSM device's ID, L1 and L3 in base64url without padding.
            assert_eq!(sent[1].1["request"]["fbid"], "900");
            assert_eq!(sent[2].1["input"]["base64url_encoded_opaque_l1"], b64url_encode(&opaque("ok.l1")));
            assert_eq!(sent[2].1["input"]["vesta_client_protocol_version"], 1);
            assert!(sent[3].1["input"].get("base64url_encoded_opaque_l1").is_none());
            assert_eq!(sent[3].1["input"]["base64url_encoded_opaque_l3"], b64url_encode(&opaque("ok.l3")));
            assert_eq!(sent[4].1["request_uuid"], "100");
        }
        assert_eq!(e.info["backup_id"], "B1");
        assert_eq!(e.info["device_registration_id"], "reg");
        let mut dev = run(add_device(&fake, e)).unwrap();
        assert_eq!((dev.id.as_str(), dev.backup_id.as_str()), ("D9", "B1"));
        assert_eq!(fake.sent.lock().unwrap()[5].1["input"]["family_device_id"], "");
        // A page of the mailbox, decrypted.
        let viewer = labyrinth::fixture_range(&dev);
        fake.answers.lock().unwrap().insert(doc::MESSAGE_RANGE.0, json!({ "data": { "viewer": viewer } }));
        let page = run(history_page(&fake, &mut dev, "100", "200", false, 2_000_000_000_000, 50)).unwrap();
        assert!(page.more_before);
        assert_eq!(page.next_before_ms, 999);
        assert_eq!(page.messages.len(), 2);
        assert!(page.messages[0].timestamp_ms <= page.messages[1].timestamp_ms);
        let sent = fake.sent.lock().unwrap();
        let q = &sent.last().unwrap().1;
        assert_eq!(q["restore_type"], "RANGE_QUERY_RESTORE");
        let payload: Value = serde_json::from_str(q["restore_payload_strings"][0].as_str().unwrap()).unwrap();
        assert_eq!(payload["success"]["device_context"]["device_id"], "D9");
    }

    #[test]
    fn refused_pins_outlive_a_restart_and_counts_must_be_known() {
        let path = std::env::temp_dir().join(format!("msgr-refused-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut a = Refused { key: None, tags: Vec::new(), file: Some(path.clone()) };
        let t = a.tag("101", b"111111");
        a.add(t);
        // Another run: the same key and tags come back from the file.
        let (key, tags) = load_refused(&path).unwrap();
        let mut b = Refused { key: Some(key), tags, file: Some(path.clone()) };
        let (same, other) = (b.tag("101", b"111111"), b.tag("101", b"222222"));
        assert!(b.tags.contains(&same) && !b.tags.contains(&other));
        b.forget();
        assert!(!path.exists());
        // A count as text is read; no count at all is not a number.
        assert_eq!(attempts_of(&json!("3")), Some(3));
        assert_eq!(attempts_of(&json!(2)), Some(2));
        assert_eq!(attempts_of(&Value::Null), None);
    }

    #[test]
    fn wrong_pin_burns_at_most_one_attempt() {
        let (fake, root) = server(5);
        let roots = [root.as_str()];
        // The transcript's L2 answers 123456: with 111111 the envelope doesn't open, L3 isn't
        // sent, and the attempt count is read again.
        let r = run(prepare_with(&fake, &who("101"), Zeroizing::new("111111".into()), &roots, fixed_begin));
        assert_eq!(r.err(), Some(RestoreError::WrongPin { attempts_left: Some(5) }));
        assert_eq!(fake.names(), [doc::BACKUP_IDS.0, doc::VESTA_LOGIN_INIT.0, doc::VESTA_BEGIN.0, doc::VESTA_LOGIN_INIT.0]);
        // The same PIN again: nothing is sent.
        let before = fake.names().len();
        let r = run(prepare_with(&fake, &who("101"), Zeroizing::new("111111".into()), &roots, fixed_begin));
        assert_eq!(r.err(), Some(RestoreError::SamePin));
        assert_eq!(fake.names().len(), before);
    }

    #[test]
    fn nothing_is_sent_with_the_pin_when_checks_fail() {
        // Last attempt: left to Messenger's app.
        let (fake, root) = server(1);
        let roots = [root.as_str()];
        assert_eq!(run(prepare_with(&fake, &who("102"), Zeroizing::new("123456".into()), &roots, fixed_begin)).err(), Some(RestoreError::LastAttempt));
        assert_eq!(fake.names(), [doc::BACKUP_IDS.0, doc::VESTA_LOGIN_INIT.0]);
        // Island keys signed by another root (Meta's real ones here): refused before L1.
        let (fake, _) = server(5);
        let r = run(prepare_with(&fake, &who("103"), Zeroizing::new("123456".into()), &vesta::TRUST_ROOTS, fixed_begin));
        assert!(matches!(r, Err(RestoreError::Invalid(_))));
        assert_eq!(fake.names(), [doc::BACKUP_IDS.0, doc::VESTA_LOGIN_INIT.0]);
        // A tampered L2 signature: refused before L3.
        let (fake, root) = server(5);
        let roots = [root.as_str()];
        fake.answers.lock().unwrap().get_mut(doc::VESTA_BEGIN.0).unwrap()["data"]["fbid_based_auth_layer_vesta_begin_login"]["base64url_encoded_opaque_l2_sig"] = json!(b64url_encode(&[0u8; 64]));
        let r = run(prepare_with(&fake, &who("104"), Zeroizing::new("123456".into()), &roots, fixed_begin));
        assert!(matches!(r, Err(RestoreError::Invalid(_))));
        assert_eq!(fake.names(), [doc::BACKUP_IDS.0, doc::VESTA_LOGIN_INIT.0, doc::VESTA_BEGIN.0]);
        // Vesta's refusal with a count.
        let (fake, root) = server(5);
        let roots = [root.as_str()];
        fake.answers.lock().unwrap().insert(
            doc::VESTA_FINISH.0,
            json!({ "data": { "fbid_based_auth_layer_vesta_finish_login_v2": { "__typename": "XFBVestaError", "vesta_error_code": "WRONG", "attempts_remaining": 3 } } }),
        );
        let r = run(prepare_with(&fake, &who("105"), Zeroizing::new("123456".into()), &roots, fixed_begin));
        assert_eq!(r.err(), Some(RestoreError::WrongPin { attempts_left: Some(3) }));
        // An enrollment the server refuses. The backup's keys are managed by account 100 (the
        // fixture's owner): the virtual device is derived for it, not for the user 106.
        let (fake, root) = server(5);
        let roots = [root.as_str()];
        fake.answers.lock().unwrap().get_mut(doc::BACKUP_IDS.0).unwrap()["data"]["xfb_backup"]["encryption_management_delegator_id"] = json!("100");
        let e = run(prepare_with(&fake, &who("106"), Zeroizing::new("123456".into()), &roots, fixed_begin)).unwrap();
        fake.answers.lock().unwrap().insert(doc::ADD_DEVICE.0, json!({ "data": { "xfb_eb_add_device": { "code": "TOO_MANY_DEVICES" } } }));
        assert_eq!(run(add_device(&fake, e)).err(), Some(RestoreError::Rejected("TOO_MANY_DEVICES".into())));
    }

    #[test]
    fn messages() {
        assert_eq!(RestoreError::WrongPin { attempts_left: Some(4) }.message(), ("Wrong PIN. Attempts left: %1$s.", vec!["4".to_string()]));
        assert!(!RestoreError::Network("secret detail".into()).message().0.contains("secret"));
        assert!(!RestoreError::LastAttempt.retry() && RestoreError::WrongPin { attempts_left: Some(2) }.retry());
    }
}
