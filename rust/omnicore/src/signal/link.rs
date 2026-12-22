//! Linking Mosaik as a Signal device: the phone scans a QR code (sgnl://linkdevice?…) that
//! carries a provisioning address and our ephemeral key; it sends back, encrypted to that key,
//! the account's identity keys and a one-time code; we register as a new device of the account
//! with that code (PUT /v1/devices/link) and our signed and Kyber last-resort pre-keys.

use std::sync::Arc;
use std::time::Duration;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::crypto::{self, Res};
use super::keys;
use super::net;
use super::store::{Account, Ident, Store, b64};
use crate::tt::pb;

/// The name the phone lists this device under.
pub const DEVICE_NAME: &str = "Mosaik";

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A QR code to show (a new one replaces the last).
    Qr(String),
    /// Linked; the phone's message history is on its way (see history.rs): what to show.
    Transfer(Transfer),
    /// Linked: the account is saved (and the history, when the phone sent one, imported).
    Done,
    Failed(String),
}

/// Where a history transfer is.
#[derive(Debug, Clone, PartialEq)]
pub enum Transfer {
    /// Waiting for the phone to export and upload it.
    Waiting,
    /// Downloading it (bytes so far, total when known).
    Downloading(u64, u64),
    /// Importing it (messages so far).
    Importing(u64),
}

/// The fields of ProvisionMessage this device uses.
#[derive(Debug, Default, Clone)]
pub struct Provision {
    pub aci_public: Vec<u8>,
    pub aci_private: Vec<u8>,
    pub pni_public: Vec<u8>,
    pub pni_private: Vec<u8>,
    pub aci: String,
    pub pni: String,
    pub number: String,
    pub code: String,
    pub profile_key: Vec<u8>,
    pub read_receipts: bool,
    pub account_entropy_pool: String,
    /// The one-time key of the history archive the phone is about to send (empty: none).
    pub ephemeral_backup_key: Vec<u8>,
}

fn uuid_of(s: String, bin: &[u8]) -> String {
    if !s.is_empty() {
        return s.trim_start_matches("PNI:").to_ascii_lowercase();
    }
    if bin.len() == 16 {
        let h: String = bin.iter().map(|b| format!("{b:02x}")).collect();
        return format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]);
    }
    String::new()
}

pub fn parse_provision(b: &[u8]) -> Provision {
    let m = pb::Msg::parse(b);
    Provision {
        aci_public: m.bytes(1).to_vec(),
        aci_private: m.bytes(2).to_vec(),
        number: m.str(3),
        code: m.str(4),
        profile_key: m.bytes(6).to_vec(),
        read_receipts: m.num(7) != 0,
        aci: uuid_of(m.str(8), m.bytes(17)),
        pni: uuid_of(m.str(10), m.bytes(18)),
        pni_public: m.bytes(11).to_vec(),
        pni_private: m.bytes(12).to_vec(),
        account_entropy_pool: m.str(15),
        ephemeral_backup_key: m.bytes(14).to_vec(),
    }
}

/// sgnl://linkdevice?uuid=…&pub_key=…&capabilities=… (query values percent-encoded).
pub fn qr_url(address: &str, public_key: &[u8]) -> String {
    let enc = |s: &str| utf8_percent_encode(s, NON_ALPHANUMERIC).to_string();
    // "backup5": the phone offers to transfer its message history (history.rs, backup.rs).
    format!("sgnl://linkdevice?capabilities=backup5%2Cnopni2&pub_key={}&uuid={}", enc(&b64(public_key)), enc(address))
}

/// The capabilities this device declares.
pub fn capabilities(has_number: bool) -> Value {
    // "spqr": this device carries the sparse post-quantum ratchet's headers and keys (spqr.rs,
    // epoch 1 only), so sessions with it are accepted by peers that require SPQR.
    json!({ "attachmentBackfill": true, "spqr": true, "usernameChangeSyncMessage": true, "optionalPhoneNumber": !has_number })
}

/// Shows QR codes until the phone scans one (or `tries` codes went unused), then registers.
/// `renew` (the phone changed networks): the code on screen is replaced by one from a new
/// socket. Once linked: the history archive's one-time key (empty when the phone sends none);
/// the caller says Done. A failure is sent as Failed.
pub async fn run(store: Arc<Store>, tx: mpsc::UnboundedSender<Event>, renew: Arc<tokio::sync::Notify>) -> Option<Vec<u8>> {
    match link(&store, &tx, &renew).await {
        Ok(key) => Some(key),
        Err(e) => {
            log::warn!("signal: link failed: {e}");
            let _ = tx.send(Event::Failed(e));
            None
        }
    }
}

async fn link(store: &Store, tx: &mpsc::UnboundedSender<Event>, renew: &tokio::sync::Notify) -> Res<Vec<u8>> {
    let mut tries = 0;
    while tries < 6 {
        tries += 1;
        let ours = crypto::new_keypair();
        let (conn, mut reqs) = net::connect(net::PROVISIONING_PATH, None).await?;
        let mut envelope = None;
        // The server's requests: PUT /v1/address first, PUT /v1/message once scanned. A code
        // stays valid while the socket is open (the server closes it after a while).
        loop {
            // Stopped (the login screen was left): the socket closes, the code stops working.
            let r = tokio::select! {
                r = tokio::time::timeout(Duration::from_secs(300), reqs.recv()) => r,
                _ = tx.closed() => {
                    conn.close();
                    return Err("cancelled".into());
                }
                // The phone changed networks: this socket may be dead without knowing it (it
                // only finds out after 90 s of silence), while the server still takes the
                // phone's scan for it and the link message is lost. A new socket, a new code.
                _ = renew.notified() => {
                    log::info!("signal: network changed, new link code");
                    tries -= 1;
                    break;
                }
            };
            let Ok(Some(r)) = r else {
                log::info!("signal: provisioning socket closed, a new code follows");
                break;
            };
            conn.respond(r.id, 200);
            match (r.verb.as_str(), r.path.as_str()) {
                ("PUT", "/v1/address") => {
                    let address = pb::Msg::parse(&r.body).str(1);
                    if tx.send(Event::Qr(qr_url(&address, &ours.public_key.serialize()))).is_err() {
                        conn.close();
                        return Err("cancelled".into());
                    }
                }
                ("PUT", "/v1/message") => {
                    log::info!("signal: the phone scanned the code");
                    envelope = Some(r.body);
                    break;
                }
                _ => {}
            }
        }
        conn.close();
        let Some(env) = envelope else { continue };
        log::info!("signal: registering this device");
        let e = pb::Msg::parse(&env);
        let plain = crypto::provision_decrypt(&ours.private_key, e.bytes(1), e.bytes(2))?;
        let p = parse_provision(&plain);
        register(store, &p).await?;
        return Ok(if p.ephemeral_backup_key.len() == 32 { p.ephemeral_backup_key } else { Vec::new() });
    }
    Err("The QR code was not scanned in time.".into())
}

/// The device's password for the chat server: 22 random letters and digits.
fn random_password() -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    crypto::random::<22>().iter().map(|b| ABC[usize::from(*b) % ABC.len()] as char).collect()
}

fn registration_id() -> u32 {
    let r = u16::from_le_bytes(crypto::random::<2>());
    u32::from(r) % 16380 + 1
}

/// PUT /v1/devices/link with the phone's code, then the account saved.
pub async fn register(store: &Store, p: &Provision) -> Res<()> {
    if p.aci.is_empty() || p.code.is_empty() || p.aci_private.len() != 32 {
        return Err("The phone sent an incomplete link message.".into());
    }
    let aci_private = crypto::private_key(&p.aci_private)?;
    let aci_public = crypto::public_key(&p.aci_public)?;
    let has_pni = !p.pni.is_empty() && p.pni_private.len() == 32;
    store.wipe()?;
    let password = random_password();
    let (aci_reg, pni_reg) = (registration_id(), registration_id());
    let mut attrs = json!({
        "fetchesMessages": true,
        "name": b64(&crypto::encrypt_device_name(DEVICE_NAME, &aci_public)?),
        "registrationId": aci_reg,
        "capabilities": capabilities(has_pni),
    });
    let mut body = json!({
        "verificationCode": p.code,
        "aciSignedPreKey": keys::signed_prekey(store, Ident::Aci, &aci_private, 1)?,
        "aciPqLastResortPreKey": keys::kyber_prekey(store, Ident::Aci, &aci_private, 1, true)?,
    });
    if has_pni {
        let pni_private = crypto::private_key(&p.pni_private)?;
        attrs["pniRegistrationId"] = json!(pni_reg);
        body["pniSignedPreKey"] = keys::signed_prekey(store, Ident::Pni, &pni_private, 1)?;
        body["pniPqLastResortPreKey"] = keys::kyber_prekey(store, Ident::Pni, &pni_private, 1, true)?;
    }
    body["accountAttributes"] = attrs;
    // The request goes over an unauthenticated chat socket, authenticated on its own.
    let (conn, _reqs) = net::connect(net::CHAT_PATH, None).await?;
    let auth = format!("authorization:{}", net::basic_auth(&p.aci, &password));
    let resp = conn.request("PUT", "/v1/devices/link", Some(&body), &[auth]).await;
    conn.close();
    let resp = resp?;
    if !resp.ok() {
        return Err(match resp.status {
            403 => "Signal refused the link code (it may have expired): scan a new QR code.".into(),
            409 => "Signal refused this device's capabilities (409).".into(),
            411 => "This Signal account has too many linked devices.".into(),
            429 => "Signal: too many attempts, try again later.".into(),
            s => format!("Signal refused the link ({s} {})", resp.message),
        });
    }
    let r = resp.json();
    let device_id = r["deviceId"].as_u64().filter(|d| *d > 0).unwrap_or(1) as u32;
    let aci = r["uuid"].as_str().map(str::to_ascii_lowercase).filter(|s| !s.is_empty()).unwrap_or_else(|| p.aci.clone());
    let pni = r["pni"].as_str().map(|s| s.trim_start_matches("PNI:").to_ascii_lowercase()).unwrap_or_else(|| p.pni.clone());
    let account = Account {
        aci,
        pni,
        number: p.number.clone(),
        device_id,
        password,
        aci_private: b64(&p.aci_private),
        aci_public: b64(&p.aci_public),
        pni_private: if has_pni { b64(&p.pni_private) } else { String::new() },
        pni_public: if has_pni { b64(&p.pni_public) } else { String::new() },
        aci_registration_id: aci_reg,
        pni_registration_id: if has_pni { pni_reg } else { 0 },
        profile_key: b64(&p.profile_key),
        account_entropy_pool: p.account_entropy_pool.clone(),
        read_receipts: p.read_receipts,
        name: String::new(),
    };
    store.set_identity(&account.aci, &p.aci_public)?;
    store.try_put("account", &serde_json::to_vec(&account).map_err(|e| e.to_string())?)?;
    log::info!("signal: linked as device {device_id}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_code_url() {
        let u = qr_url("ab/c+d", &[0xff; 3]);
        assert_eq!(u, "sgnl://linkdevice?capabilities=backup5%2Cnopni2&pub_key=%2F%2F%2F%2F&uuid=ab%2Fc%2Bd");
    }

    #[test]
    fn provision_message_fields() {
        let mut b = Vec::new();
        pb::bytes(&mut b, 1, &[5; 33]);
        pb::bytes(&mut b, 2, &[1; 32]);
        pb::bytes(&mut b, 3, b"+41000000000");
        pb::bytes(&mut b, 4, b"code-1");
        pb::bytes(&mut b, 6, &[2; 32]);
        pb::num(&mut b, 7, 1);
        pb::bytes(&mut b, 17, &[0x11; 16]);
        pb::bytes(&mut b, 10, b"PNI:ABCDEF00-0000-0000-0000-000000000000");
        let p = parse_provision(&b);
        assert_eq!(p.aci, "11111111-1111-1111-1111-111111111111");
        assert_eq!(p.pni, "abcdef00-0000-0000-0000-000000000000");
        assert_eq!((p.code.as_str(), p.read_receipts, p.profile_key.len()), ("code-1", true, 32));
    }

    #[test]
    fn whole_provisioning_envelope() {
        // The phone's side: ProvisionMessage encrypted to the key in our QR code.
        let ours = crypto::new_keypair();
        let id = crypto::new_keypair();
        let mut msg = Vec::new();
        pb::bytes(&mut msg, 1, &id.public_key.serialize());
        pb::bytes(&mut msg, 2, id.private_key.serialize());
        pb::bytes(&mut msg, 4, b"123456");
        pb::bytes(&mut msg, 8, b"0E2A4C6E-8A0B-4C0D-9E0F-101112131415");
        let (eph, body) = crypto::provision_encrypt(&ours.public_key, &msg).unwrap();
        let p = parse_provision(&crypto::provision_decrypt(&ours.private_key, &eph, &body).unwrap());
        assert_eq!(p.code, "123456");
        assert_eq!(p.aci, "0e2a4c6e-8a0b-4c0d-9e0f-101112131415");
        assert_eq!(crypto::private_key(&p.aci_private).unwrap().public_key().unwrap().serialize().to_vec(), p.aci_public);
    }

    #[test]
    fn password_shape() {
        let p = random_password();
        assert_eq!(p.len(), 22);
        assert!(p.bytes().all(|b| b.is_ascii_alphanumeric()));
    }

    /// Opens a real provisioning socket (no account involved: what any linking screen does) and
    /// checks that a QR code comes out: TLS to Signal's roots, the path and the framing.
    /// `cargo test --lib live_qr -- --ignored`
    #[test]
    #[ignore]
    fn live_qr() {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let ours = crypto::new_keypair();
            let (conn, mut reqs) = net::connect(net::PROVISIONING_PATH, None).await.unwrap();
            let r = tokio::time::timeout(Duration::from_secs(20), reqs.recv()).await.unwrap().unwrap();
            conn.respond(r.id, 200);
            assert_eq!((r.verb.as_str(), r.path.as_str()), ("PUT", "/v1/address"));
            let address = pb::Msg::parse(&r.body).str(1);
            assert!(address.len() > 10);
            assert!(qr_url(&address, &ours.public_key.serialize()).starts_with("sgnl://linkdevice?"));
            conn.close();
        });
    }

    /// The whole link against a real account, then this device removed again (when the server
    /// lets it; otherwise the phone removes it): writes the QR
    /// code as an SVG to $SG_QR_OUT for the phone to scan and prints each step.
    /// `SG_QR_OUT=/path/qr.svg cargo test --lib live_link -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn live_link() {
        let out = std::env::var("SG_QR_OUT").expect("SG_QR_OUT");
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let store = Arc::new(Store::memory());
            let (tx, mut rx) = mpsc::unbounded_channel();
            let task = tokio::spawn(run(store.clone(), tx, Arc::default()));
            while let Some(e) = rx.recv().await {
                match e {
                    Event::Qr(url) => {
                        let code = qrcode::QrCode::new(url.as_bytes()).unwrap();
                        let w = code.width();
                        let mut svg = format!("<svg xmlns='http://www.w3.org/2000/svg' viewBox='-4 -4 {0} {0}' width='600' height='600'><rect x='-4' y='-4' width='{0}' height='{0}' fill='white'/>", w + 8);
                        for (i, c) in code.to_colors().iter().enumerate() {
                            if *c == qrcode::Color::Dark {
                                svg += &format!("<rect x='{}' y='{}' width='1.02' height='1.02'/>", i % w, i / w);
                            }
                        }
                        svg += "</svg>";
                        std::fs::write(&out, svg).unwrap();
                        println!("QR written");
                    }
                    other => println!("event: {other:?}"),
                }
            }
            let key = task.await.unwrap();
            println!("run ended: history key {:?}", key.map(|k| k.len()));
            let Some(a) = store.account() else { panic!("no account saved") };
            println!("linked: device {}", a.device_id);
            let auth = net::basic_auth(&a.login(), &a.password);
            let (conn, _reqs) = net::connect(net::CHAT_PATH, Some(&auth)).await.unwrap();
            match conn.request("DELETE", &format!("/v1/devices/{}", a.device_id), None, &[]).await {
                Ok(r) => println!("unlinked: {} {}", r.status, r.message),
                Err(e) => println!("not unlinked ({e}): remove \"{DEVICE_NAME}\" in Signal → Linked devices"),
            }
            conn.close();
        });
    }
}
