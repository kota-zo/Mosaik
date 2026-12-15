//! The device identity the native client reports, made once per account slot and kept.
//!
//! The app is told apart by a stable set of ids: a device UUID (`X-IG-Device-ID`), a family
//! device UUID (`X-IG-Family-Device-ID`, the "phone id"), an Android id derived from the
//! device UUID (`X-IG-Android-ID`, `android-<16 hex>`), and an advertising UUID. Logging in
//! again from fresh ids looks like a new device each time and gets an account restricted, so
//! these are generated once and saved, like a real phone keeps them.

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::inbox::Inbox;
use crate::instagram::uuid4;

/// The account setting the device JSON lives under (`ig.native.device`, `ig#2.native.device`).
const KEY: &str = "native.device";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub device_id: String,
    pub phone_id: String,
    pub android_id: String,
    pub advertising_id: String,
    /// The USDID (a device-scoped uuid) and its P-256 signing key, registered before login and
    /// then carried in `x-meta-usdid`. See [`super::usdid`].
    pub usdid: String,
    pub usdid_key_id: String,
    /// The signing key's private scalar, base64 (std); reload it with [`super::usdid::load_key`].
    pub usdid_priv_b64: String,
}

impl Device {
    /// A fresh device, its ids and USDID signing key newly generated.
    pub fn generate() -> Self {
        let device_id = uuid4();
        let android_id = android_id_from(&device_id);
        let (_key, priv_b64) = super::usdid::new_key();
        Self {
            device_id,
            phone_id: uuid4(),
            android_id,
            advertising_id: uuid4(),
            usdid: uuid4(),
            usdid_key_id: super::usdid::new_key_id(),
            usdid_priv_b64: priv_b64,
        }
    }

    /// Loads the slot's saved device, or makes and saves a new one. A device saved before the
    /// USDID existed gets one filled in and re-saved here.
    pub fn load_or_make(inbox: &Inbox, slot: u32) -> Self {
        let key = crate::accounts::slot_key("ig", slot, KEY);
        if let Some(mut d) = inbox.setting(&key).and_then(|s| Self::from_json(&s)) {
            if d.ensure_usdid() {
                d.save(inbox, slot);
            }
            return d;
        }
        let d = Self::generate();
        d.save(inbox, slot);
        d
    }

    /// Fills the USDID signing material if a device loaded without it. Returns whether it changed.
    fn ensure_usdid(&mut self) -> bool {
        if !self.usdid.is_empty() && !self.usdid_key_id.is_empty() && super::usdid::load_key(&self.usdid_priv_b64).is_some() {
            return false;
        }
        let (_key, priv_b64) = super::usdid::new_key();
        self.usdid = uuid4();
        self.usdid_key_id = super::usdid::new_key_id();
        self.usdid_priv_b64 = priv_b64;
        true
    }

    /// The signed `x-meta-usdid` header value, or empty if the key cannot be loaded.
    pub fn usdid_header(&self) -> String {
        super::usdid::load_key(&self.usdid_priv_b64).map(|k| super::usdid::usdid_header(&self.usdid, &k)).unwrap_or_default()
    }

    /// The USDID registration token (a signed JWS), or empty if the key cannot be loaded.
    pub fn usdid_registration_token(&self, app_id: &str) -> String {
        super::usdid::load_key(&self.usdid_priv_b64)
            .and_then(|k| super::usdid::registration_token(&self.usdid, &self.usdid_key_id, &k, app_id))
            .unwrap_or_default()
    }

    pub fn save(&self, inbox: &Inbox, slot: u32) {
        let key = crate::accounts::slot_key("ig", slot, KEY);
        inbox.set_setting(&key, &self.to_json());
    }

    fn to_json(&self) -> String {
        json!({
            "device_id": self.device_id,
            "phone_id": self.phone_id,
            "android_id": self.android_id,
            "advertising_id": self.advertising_id,
            "usdid": self.usdid,
            "usdid_key_id": self.usdid_key_id,
            "usdid_priv_b64": self.usdid_priv_b64,
        })
        .to_string()
    }

    fn from_json(s: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(s).ok()?;
        let get = |k: &str| v.get(k).and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(|s| s.to_string());
        Some(Self {
            device_id: get("device_id")?,
            phone_id: get("phone_id")?,
            android_id: get("android_id")?,
            advertising_id: get("advertising_id").unwrap_or_else(uuid4),
            usdid: get("usdid").unwrap_or_default(),
            usdid_key_id: get("usdid_key_id").unwrap_or_default(),
            usdid_priv_b64: get("usdid_priv_b64").unwrap_or_default(),
        })
    }
}

/// `android-<16 hex>`: the first 8 bytes of `sha256(device_id)`, as the app derives it.
fn android_id_from(device_id: &str) -> String {
    let digest = Sha256::digest(device_id.as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("android-{hex}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_id_is_sixteen_hex() {
        let d = Device::generate();
        assert!(d.android_id.starts_with("android-"));
        let hex = d.android_id.strip_prefix("android-").unwrap();
        assert_eq!(hex.len(), 16);
        assert!(hex.chars().all(|c| c.is_ascii_hexdigit()));
        // Deterministic from the device id.
        assert_eq!(d.android_id, android_id_from(&d.device_id));
    }

    #[test]
    fn json_round_trip() {
        let d = Device::generate();
        let d2 = Device::from_json(&d.to_json()).unwrap();
        assert_eq!(d, d2);
    }
}
