//! The key that encrypts what the engine keeps on this computer (its databases, the networks'
//! session files, and the logins sealed in its settings: cookies, tokens, the paired phone's
//! keys), held by the system's keyring: Secret Service (GNOME Keyring, KWallet) on Linux,
//! Credential Manager on Windows. The engine's files alone open nothing.
//!
//! No keyring (a Linux session without Secret Service, a locked one that won't open): nothing
//! new is encrypted and plain files stay plain, as before; files already encrypted are never
//! touched, and the app says the keyring is needed (KEYRING_NEEDED) instead of opening.

const SERVICE: &str = "Mosaik";
const USER: &str = "engine-vault";

/// Shown instead of the inbox when the logins stored here are sealed and the keyring can't
/// give their key (locked, or its service not running).
pub const KEYRING_NEEDED: &str = "The system keyring is locked or unavailable, and Mosaik's data on this computer is encrypted with its key. Nothing was deleted. Unlock the keyring (or start its service), then restart Mosaik.";

/// The key (64 hex digits), made the first time. None when the keyring can't be used: the
/// engine then keeps what it seals now in the clear, as on Android's private storage, unless
/// logins were sealed before (engine.rs then doesn't start it: see KEYRING_NEEDED).
pub fn key() -> Option<String> {
    let entry = match keyring::Entry::new(SERVICE, USER) {
        Ok(e) => e,
        Err(e) => {
            log::warn!("system keyring unavailable: {e}");
            return None;
        }
    };
    match entry.get_password() {
        Ok(k) if k.len() == 64 && k.bytes().all(|b| b.is_ascii_hexdigit()) => Some(k),
        // Never replaced: what it sealed would be lost.
        Ok(_) => {
            log::warn!("the keyring's Mosaik key is not one Mosaik made");
            None
        }
        Err(keyring::Error::NoEntry) => {
            let mut b = [0u8; 32];
            getrandom::getrandom(&mut b).ok()?;
            let k: String = b.iter().map(|x| format!("{x:02x}")).collect();
            match entry.set_password(&k) {
                Ok(()) => Some(k),
                Err(e) => {
                    log::warn!("could not keep a key in the system keyring: {e}");
                    None
                }
            }
        }
        Err(e) => {
            log::warn!("system keyring unavailable: {e}");
            None
        }
    }
}

/// The key's 32 bytes (from its 64 hex digits).
pub fn key_bytes(hex: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    (hex.len() == 64).then_some(out)
}

/// This computer's name, as the paired phone lists it.
pub fn device_name() -> String {
    let host = std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|h| h.trim().to_string())
        .filter(|h| !h.is_empty());
    host.unwrap_or_else(|| "Mosaik".into())
}
