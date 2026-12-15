//! The web device an Instagram account logs in from, kept across its logins.
//!
//! instagram.com tells its browsers apart by three cookies it sets once and keeps: `mid`
//! (the machine), `ig_did` (the device) and `datr` (Meta's browser cookie). A login that
//! starts from an empty cookie jar gets new ones each time, so every login after a logout
//! or an expired session looked like one more new device, and a few of those in a row made
//! Instagram restrict the account for "creating several sessions" (the lab account, 6 Dec.
//! 2026). A browser keeps them: so does Mosaik, per account, outside the session it forgets
//! at logout, and the next login of that account (typed in the app, or Instagram's own page
//! in the app's web view) starts with them.

use serde_json::{Map, Value, json};

use crate::inbox::Inbox;

/// The cookies that name the device, never the session.
pub(crate) const DEVICE_COOKIES: [&str; 3] = ["mid", "ig_did", "datr"];
/// All accounts' devices: {"<username>": {"mid": …, "ig_did": …, "datr": …, "ts": …}}.
const KEY: &str = "ig.web_devices";
/// At most this many accounts are remembered (the least recent go first).
const MAX: usize = 12;

fn all(inbox: &Inbox) -> Map<String, Value> {
    inbox.setting(KEY).and_then(|s| serde_json::from_str::<Value>(&s).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

fn norm(username: &str) -> String {
    username.trim().trim_start_matches('@').to_lowercase()
}

/// The device cookies among `cookies` ((name, value) pairs), when the device ones are there.
pub(crate) fn of_cookies<'a>(cookies: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for (k, v) in cookies {
        if DEVICE_COOKIES.contains(&k) && !v.is_empty() && !out.iter().any(|(n, _)| n == k) {
            out.push((k.to_string(), v.to_string()));
        }
    }
    // Without the machine and the device, it is not a device worth keeping.
    if out.iter().any(|(k, _)| k == "mid") && out.iter().any(|(k, _)| k == "ig_did") { out } else { vec![] }
}

/// Keeps the device `username` uses now, and which account `slot` last logged in.
pub(crate) fn remember(inbox: &Inbox, slot: u32, username: &str, device: &[(String, String)]) {
    let user = norm(username);
    if user.is_empty() || device.is_empty() {
        return;
    }
    let mut map = all(inbox);
    let mut entry = Map::new();
    for (k, v) in device {
        entry.insert(k.clone(), json!(v));
    }
    entry.insert("ts".into(), json!(crate::inbox::now_ms()));
    if map.get(&user).and_then(|e| e.as_object()).is_some_and(|old| DEVICE_COOKIES.iter().all(|k| old.get(*k) == entry.get(*k))) {
        // The same device: only which account the slot holds is written.
        inbox.set_setting(&crate::accounts::slot_key("ig", slot, "last_login"), &user);
        return;
    }
    map.insert(user.clone(), Value::Object(entry));
    while map.len() > MAX {
        let oldest = map.iter().min_by_key(|(_, e)| e["ts"].as_i64().unwrap_or(0)).map(|(k, _)| k.clone());
        match oldest {
            Some(k) => {
                map.remove(&k);
            }
            None => break,
        }
    }
    inbox.set_setting(KEY, &Value::Object(map).to_string());
    inbox.set_setting(&crate::accounts::slot_key("ig", slot, "last_login"), &user);
}

/// The device to start a login with: `username`'s when it logged in here before, else the
/// one the slot's last account used (the same phone, the same browser), else none.
pub(crate) fn for_login(inbox: &Inbox, slot: u32, username: Option<&str>) -> Vec<(String, String)> {
    let map = all(inbox);
    let pick = |user: &str| -> Vec<(String, String)> {
        let Some(e) = map.get(user).and_then(|e| e.as_object()) else { return vec![] };
        of_cookies(DEVICE_COOKIES.iter().filter_map(|k| e.get(*k).and_then(|v| v.as_str()).map(|v| (*k, v))))
    };
    if let Some(u) = username.map(norm).filter(|u| !u.is_empty()) {
        let d = pick(&u);
        if !d.is_empty() {
            return d;
        }
    }
    inbox.setting(&crate::accounts::slot_key("ig", slot, "last_login")).map(|u| pick(&u)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    #[test]
    fn only_device_cookies_are_kept() {
        let d = of_cookies([("sessionid", "s"), ("mid", "M"), ("ig_did", "D"), ("datr", "T"), ("csrftoken", "c")]);
        assert_eq!(d, vec![("mid".into(), "M".into()), ("ig_did".into(), "D".into()), ("datr".into(), "T".into())]);
        // Without the device ID, nothing.
        assert!(of_cookies([("mid", "M"), ("datr", "T")]).is_empty());
    }

    #[test]
    fn a_login_starts_from_the_account_device_else_the_slot_one() {
        let dir = std::env::temp_dir().join(format!("igdev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Inbox::open(&dir, std::sync::Arc::new(Quiet)).unwrap();
        assert!(for_login(&inbox, 0, Some("anna")).is_empty());
        let a = of_cookies([("mid", "M1"), ("ig_did", "D1")]);
        remember(&inbox, 0, "@Anna", &a);
        assert_eq!(for_login(&inbox, 0, Some("anna")), a);
        // Another username on the same slot: the phone's browser, the slot's last device.
        assert_eq!(for_login(&inbox, 0, Some("bob")), a);
        // Another slot that never logged in: a device of its own, from Instagram.
        assert!(for_login(&inbox, 1, None).is_empty());
        let b = of_cookies([("mid", "M2"), ("ig_did", "D2"), ("datr", "T2")]);
        remember(&inbox, 1, "bob", &b);
        assert_eq!(for_login(&inbox, 0, Some("bob")), b);
        assert_eq!(for_login(&inbox, 1, None), b);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
