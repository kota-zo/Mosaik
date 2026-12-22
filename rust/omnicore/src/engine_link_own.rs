//! Making the computer independent of the phone for a network the phone runs for it (WhatsApp,
//! Signal): the computer becomes a linked device of its own, with its own key (the phone's is
//! never copied), and the user only confirms it in the network's app. The phone shows what to
//! do there, WhatsApp's code included.
//!
//! From then on that account's chats are this computer's: what the phone says about them is
//! left aside. The copies made before stay, and a message that comes again by the computer's
//! own login is known by its ID on the network (`Inbox::import_room_rows`).

use std::time::Duration;

use serde_json::{Value, json};

use crate::accounts::{Account, Slots};
use crate::engine::{Engine, EngineError};
use crate::engine_link::err;

type R<T> = Result<T, EngineError>;

/// How long the phone shows what to do: the computer waits as long for a WhatsApp code.
const SHOWN_MS: i64 = 180_000;

/// What the phone shows for a computer becoming independent (`Engine::link_code`).
#[derive(Default)]
pub(crate) struct Asked {
    /// Phone: what is shown, and until when.
    shown: Option<(Value, i64)>,
    /// Computer: the login the phone is showing something for, and its account.
    session: Option<(String, String, String)>,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// WhatsApp's code: 8 letters and digits, as it is typed.
fn clean_code(code: &str) -> Option<String> {
    let c: String = code.chars().filter(|c| *c != '-' && !c.is_whitespace()).collect();
    (c.len() == 8 && c.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(c)
}

#[uniffi::export]
impl Engine {
    /// Computer: makes this computer independent of the phone for a WhatsApp or Signal account
    /// the phone runs for it: a new linked device of its own. Returns the login's first step as
    /// `start_login` does (WhatsApp's code, Signal's QR code to scan), to go on with
    /// `wait_login`; the phone shows what to do at the same time (`link_code`), when
    /// `phone_shows` says so (an older Mosaik there can't).
    pub fn link_go_independent(&self, network: String, login_id: String) -> R<String> {
        if self.link.role().as_deref() != Some("pc") {
            return Err(err("no phone is paired with this computer"));
        }
        if !matches!(network.as_str(), "whatsapp" | "signal") {
            return Err(err("This network can't leave the phone."));
        }
        if !self.link_hosts(&network, &login_id) {
            return Err(err("This account is already connected."));
        }
        if !self.link.host_online() {
            return Err(err("the phone is offline"));
        }
        let step = self.link_new_device(&network, &login_id)?;
        let mut v: Value = serde_json::from_str(&step).unwrap_or_default();
        let session = v["session_id"].as_str().unwrap_or("").to_string();
        let shown = &v["step"]["display_and_wait"];
        // Signal's QR code stays on this screen: Signal only takes it by its camera.
        let code = if shown["type"] == "code" { shown["data"].as_str().unwrap_or("").to_string() } else { String::new() };
        self.link.asked.lock().unwrap_or_else(|e| e.into_inner()).session = Some((session, network.clone(), login_id.clone()));
        v["phone_shows"] = json!(self.link_tell_code(&network, &login_id, &code).is_ok());
        Ok(v.to_string())
    }

    /// Phone: a paired computer is becoming independent of this phone: what the user has to do
    /// is shown here (`link_code`; "link" change `{state: "code"}`). `network` "": it is over.
    pub fn link_show_code(&self, network: String, login_id: String, code: String, device_id: String) -> R<()> {
        self.link_phone_only()?;
        let device = self.link.devices().into_iter().find(|d| d.id == device_id).ok_or_else(|| err("no such computer"))?;
        let shown = if network.is_empty() {
            None
        } else {
            let code = match network.as_str() {
                "whatsapp" => clean_code(&code).ok_or_else(|| err("not a WhatsApp code"))?,
                "signal" => String::new(),
                _ => return Err(err("This network can't leave the phone.")),
            };
            self.link_may_share(&network, &login_id)?;
            let until = now_ms() + SHOWN_MS;
            Some((json!({ "network": network, "login_id": login_id, "code": code, "device": device.name, "until_ms": until }), until))
        };
        self.link.asked.lock().unwrap_or_else(|e| e.into_inner()).shown = shown;
        self.inbox.emit("link", "", "", "", Some(json!({ "state": "code" })));
        Ok(())
    }

    /// Phone: what to do now for a computer becoming independent: `{network, login_id, code
    /// (WhatsApp's; "" for Signal), device (the computer's name), until_ms}`, or "" for nothing.
    pub fn link_code(&self) -> String {
        let mut a = self.link.asked.lock().unwrap_or_else(|e| e.into_inner());
        if a.shown.as_ref().is_some_and(|(_, until)| *until < now_ms()) {
            a.shown = None;
        }
        a.shown.as_ref().map(|(v, _)| v.to_string()).unwrap_or_default()
    }
}

impl Engine {
    /// The login of a device of this computer's own, up to what the user has to do.
    fn link_new_device(&self, network: &str, login: &str) -> R<String> {
        #[cfg(test)]
        if self.link.dry.load(std::sync::atomic::Ordering::Relaxed) {
            return self.link_fake_device(network);
        }
        let first = self.start_login(network.into(), if network == "whatsapp" { "phone" } else { "qr" }.into())?;
        if network != "whatsapp" {
            return Ok(first);
        }
        // The account's number is its ID.
        let digits: String = login.chars().take_while(char::is_ascii_digit).collect();
        let v: Value = serde_json::from_str(&first).unwrap_or_default();
        let session = v["session_id"].as_str().unwrap_or("").to_string();
        self.submit_login(session.clone(), json!({ "phone_number": format!("+{digits}") }).to_string()).inspect_err(|_| self.cancel_login(session))
    }

    /// Whether this device is logged in to the account itself ("": a chat of an older version,
    /// filed under no account).
    pub(crate) fn link_runs(&self, network: &str, login: &str) -> bool {
        fn of<T: Account>(s: &Slots<T>, login: &str) -> bool {
            s.paired().iter().any(|a| login.is_empty() || a.login_id().as_deref() == Some(login))
        }
        match network {
            "whatsapp" => of(&self.wa, login),
            "signal" => of(&self.sg, login),
            "snapchat" => self.snap.all().iter().filter_map(|a| a.account()).any(|(id, _)| login.is_empty() || id == login),
            "rcs" => self.gm.paired(),
            _ => false,
        }
    }

    /// Whether this chat's account is one this device runs itself (None: no such chat here).
    pub(crate) fn link_runs_room(&self, room: &str) -> Option<bool> {
        self.inbox.portal(room).map(|(network, login, _)| self.link_runs(&network, &login))
    }

    /// Computer: whether the phone runs this account for it.
    fn link_hosts(&self, network: &str, login: &str) -> bool {
        self.hosted().iter().any(|n| n == network)
            && !self.link_runs(network, login)
            && self.link_hosted_accounts().iter().any(|a| a["network"] == network && a["login_id"] == login)
    }

    pub(crate) fn link_hosted_accounts(&self) -> Vec<Value> {
        self.inbox.setting("link.hosted_accounts").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    /// Computer: before a login of its own in a network the phone runs for it: the copied
    /// messages get their IDs on the network, if an older version copied them without. Those
    /// the network sends again are then the same ones, not second copies.
    pub(crate) fn link_before_login(&self, network: &str) {
        if !self.hosted().iter().any(|n| n == network) || !self.link.host_online() {
            return;
        }
        for (room, _, _) in self.inbox.rooms_of(&[network]) {
            let mut before = i64::MAX;
            while let Some(ts) = self.inbox.unidentified_before(&room, before) {
                if let Err(e) = self.copy_room(&room, ts + 1, 500, "") {
                    log::info!("link: message IDs not read: {e}");
                    if crate::link::cut_short(&e.to_string()) {
                        return;
                    }
                    break;
                }
                before = self.inbox.page_start(&room, ts + 1, 500).unwrap_or(ts).min(ts);
            }
        }
    }

    /// Computer: has the phone show what to do ("" for nothing any more).
    fn link_tell_code(&self, network: &str, login: &str, code: &str) -> Result<(), String> {
        // One after the other: the end of a login never hides the code of the next one.
        let _one = self.link.telling.lock().unwrap_or_else(|e| e.into_inner());
        if network.is_empty() && self.link.asked.lock().unwrap_or_else(|e| e.into_inner()).session.is_some() {
            return Ok(());
        }
        let args = json!({ "network": network, "login_id": login, "code": code, "device_id": self.link.my_id() });
        // An older phone doesn't know this: the computer's screen says it all too.
        self.link.call("link_show_code", args, Duration::from_secs(15)).map(|_| ()).inspect_err(|e| log::info!("link: the phone doesn't show the code: {e}"))
    }

    /// Computer: WhatsApp gave that login another code: the phone shows it instead.
    pub(crate) fn link_code_again(&self, session: &str, code: &str) {
        let of = self.link.asked.lock().unwrap_or_else(|e| e.into_inner()).session.clone();
        if let Some((s, network, login)) = of
            && s == session
        {
            let _ = self.link_tell_code(&network, &login, code);
        }
    }

    /// Computer: that login ended, one way or the other (None: whichever it was): the phone has
    /// nothing to show any more.
    pub(crate) fn link_code_over(&self, session: Option<&str>) {
        let was = {
            let mut a = self.link.asked.lock().unwrap_or_else(|e| e.into_inner());
            if session.is_some_and(|s| a.session.as_ref().is_none_or(|of| of.0 != s)) { None } else { a.session.take() }
        };
        if was.is_some()
            && let Some(e) = self.link.engine()
        {
            self.link.run_blocking(move || {
                // The connection lost meanwhile: said again once it is back, as long as the
                // phone would show it.
                let end = std::time::Instant::now() + Duration::from_millis(SHOWN_MS as u64);
                while e.link_tell_code("", "", "").is_err_and(|e| crate::link::cut_short(&e)) && std::time::Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(500));
                }
            });
        }
    }

    /// Tests: a login that waits for the user without reaching any network.
    #[cfg(test)]
    fn link_fake_device(&self, network: &str) -> R<String> {
        self.link_before_login(network);
        let slot = self.login_slot(network)?;
        let id = self.test_session(network, slot);
        let shown = if network == "whatsapp" { json!({ "type": "code", "data": "ABCD-1234" }) } else { json!({ "type": "qr", "data": "sgnl://linkdevice?uuid=secret" }) };
        Ok(json!({ "session_id": id, "network": network, "step": { "type": "display_and_wait", "step_id": "code", "display_and_wait": shown } }).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::clean_code;

    #[test]
    fn only_a_whatsapp_code_is_shown() {
        assert_eq!(clean_code("ABCD-1234").as_deref(), Some("ABCD1234"));
        for bad in ["", "ABCD", "https://x", "ABCD-1234-5", "ÀBCD1234"] {
            assert_eq!(clean_code(bad), None, "{bad}");
        }
    }
}
