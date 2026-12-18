//! Pairing with a Google account (Google Messages → Device pairing, the default on recent
//! versions; the QR code scanner may not be offered at all), written from the behaviour of
//! Google Messages for web, with mautrix-gmessages (AGPL) read as a description only.
//!
//! - The Google session's cookies (signed in on accounts.google.com) authenticate the
//!   requests: `Cookie`, and `Authorization: SAPISIDHASH <ts>_<sha1("<ts> <SAPISID> <origin>")>`.
//! - `Registration/SignInGaia` gives a token, this computer's device, and the account's
//!   devices: the phone is the Android one seen last.
//! - A UKEY2 handshake (P-256, SHA-512 commitment) with the phone through the relay: our
//!   client init, the phone's server init, then our client finish. Both sides derive the same
//!   emoji from the handshake; the user picks it on the phone, which then answers the finish.
//! - The handshake's "next" secret gives the AES and HMAC keys of the pairing; from then on,
//!   requests are as with a QR code pairing, sent to the phone's registration ID.

use hkdf::Hkdf;
use p256::elliptic_curve::sec1::ToEncodedPoint;
use serde_json::Value;
use sha2::{Digest, Sha256, Sha512};

use super::pblite;
use crate::tt::pb::{self, Msg};

/// The network name of Google account requests.
pub const NETWORK: &str = "GDitto";
pub const ACTION_INIT: u64 = 44;
pub const ACTION_FINISH: u64 = 45;
pub const ACTION_UNPAIR: u64 = 46;
pub const ACTION_CANCEL: u64 = 47;
/// Message type of the handshake's first steps.
pub const GAIA_2: i64 = 20;
/// What the web client says in its finish (Google checks it is there).
const CONFIRMATION: &str = "This is an undocumented API. Use or access of undocumented Google APIs without express authorization is prohibited per the Google API Terms of Service (https://developers.google.com/terms).";
const ORIGIN: &str = "https://messages.google.com";

/// The `Authorization` header of a request made with the Google session's cookies.
pub fn sapisid_hash(ts: i64, sapisid: &str) -> String {
    use sha1::Digest as _;
    let h = sha1::Sha1::digest(format!("{ts} {sapisid} {ORIGIN}").as_bytes());
    format!("SAPISIDHASH {ts}_{}", hex(&h))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn hkdf(key: &[u8], salt: &[u8], info: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(Some(salt), key).expand(info, &mut out).expect("32 bytes");
    out
}

/// Java's `Arrays.hashCode(byte[])`, which the phone uses to order the two keys.
fn byte_hash(b: &[u8]) -> i32 {
    b.iter().fold(1i32, |h, &x| h.wrapping_mul(31).wrapping_add(x as i8 as i32))
}

// ---- The account's devices ----

/// A phone of the account, as SignInGaia lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Phone {
    /// Its registration ID (a UUID): where requests go.
    pub reg_id: String,
    /// An ID Google gives it (a time in ms), kept to find it again.
    pub id: u64,
    pub last_seen_us: i64,
}

/// The body of `SignInGaia`: this computer's web device ID and its public key (SPKI).
pub fn sign_in_body(request_id: &str, device_hex: &str, spki: &[u8], config: pblite::W) -> Value {
    let mut key = vec![];
    pb::bytes(&mut key, 3, spki);
    pblite::W::new()
        .msg(1, pblite::W::new().str(1, request_id).str(3, NETWORK).msg(7, config))
        .msg(2, pblite::W::new().msg(1, pblite::W::new().int(1, 3).str(2, &format!("messages-web-{device_hex}"))).bytes(36, &key))
        .str(4, NETWORK)
        .done()
}

/// The Android phones of the account in a `SignInGaia` answer, the one seen last first.
pub fn phones(v: &Value) -> Vec<Phone> {
    let Some(data) = pblite::f(v, 3) else { return vec![] };
    let list = |n: usize| pblite::f(data, n).and_then(Value::as_array).cloned().unwrap_or_default();
    let uuid_of = |x: &Value| String::from_utf8(pblite::bytes(x, 1)).unwrap_or_default();
    let ids: std::collections::HashMap<String, i64> = list(2).iter().map(|d| (uuid_of(d), pblite::int(d, 7))).collect();
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for d in list(3) {
        let reg_id = uuid_of(&d);
        // Device types 1 and 4 are Android phones; item 8 is set on a phone that pairs.
        if reg_id.is_empty() || !matches!(pblite::int(&d, 3), 1 | 4) {
            continue;
        }
        let item8 = pblite::bytes(&d, 8);
        let m = Msg::parse(&item8);
        let id = m.num(2);
        if item8.is_empty() || m.num(1) == 0 || (id == 0 && ids.get(&reg_id).copied().unwrap_or(0) == 0) || !seen.insert(reg_id.clone()) {
            continue;
        }
        out.push(Phone { reg_id, id, last_seen_us: pblite::int(&d, 7) });
    }
    for d in list(2) {
        let reg_id = uuid_of(&d);
        if pblite::int(&d, 4) != 1 || reg_id.is_empty() || !seen.insert(reg_id.clone()) {
            continue;
        }
        out.push(Phone { reg_id, id: 0, last_seen_us: 0 });
    }
    out.sort_by(|a, b| b.last_seen_us.cmp(&a.last_seen_us));
    out
}

// ---- The handshake ----

pub struct Handshake {
    /// The pairing attempt's ID (a UUID).
    pub id: String,
    pub start_ms: i64,
    key: p256::SecretKey,
    init: Vec<u8>,
    finish: Vec<u8>,
    next: Vec<u8>,
    kdf: u64,
}

fn ec_key(pk: &p256::PublicKey) -> Vec<u8> {
    let p = pk.to_encoded_point(false);
    let b = p.as_bytes();
    // x and y as big-endian two's complement: a 0 first.
    let (mut x, mut y) = (vec![0u8], vec![0u8]);
    x.extend_from_slice(&b[1..33]);
    y.extend_from_slice(&b[33..65]);
    let mut ec = vec![];
    pb::bytes(&mut ec, 1, &x);
    pb::bytes(&mut ec, 2, &y);
    let mut out = vec![];
    pb::num(&mut out, 1, 1); // EC_P256
    pb::bytes(&mut out, 2, &ec);
    out
}

fn ukey_message(kind: u64, data: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    pb::num(&mut out, 1, kind);
    pb::bytes(&mut out, 2, data);
    out
}

impl Handshake {
    pub fn new(id: String, start_ms: i64) -> Handshake {
        let key = p256::SecretKey::random(&mut rand_core::OsRng);
        let mut finished = vec![];
        pb::bytes(&mut finished, 1, &ec_key(&key.public_key()));
        let finish = ukey_message(4, &finished); // CLIENT_FINISH
        let mut random = [0u8; 32];
        getrandom::getrandom(&mut random).expect("random");
        let mut commitment = vec![];
        pb::num(&mut commitment, 1, 100); // P256_SHA512
        pb::bytes(&mut commitment, 2, &Sha512::digest(&finish));
        let mut ci = vec![];
        pb::num(&mut ci, 1, 1);
        pb::bytes(&mut ci, 2, &random);
        pb::bytes(&mut ci, 3, &commitment);
        pb::bytes(&mut ci, 4, b"AES_256_CBC-HMAC_SHA256");
        let init = ukey_message(2, &ci); // CLIENT_INIT
        Handshake { id, start_ms, key, init, finish, next: vec![], kdf: 0 }
    }

    fn container(&self, browser: &[u8], data: &[u8]) -> Vec<u8> {
        let mut out = vec![];
        pb::bytes(&mut out, 1, self.id.as_bytes());
        pb::bytes(&mut out, 2, browser);
        pb::num(&mut out, 3, self.start_ms as u64);
        pb::bytes(&mut out, 4, data);
        out
    }

    /// The request carrying our client init (verification code and key derivation version 1).
    pub fn init_request(&self, browser: &[u8]) -> Vec<u8> {
        let mut out = self.container(browser, &self.init);
        pb::num(&mut out, 5, 1);
        pb::num(&mut out, 6, 1);
        out
    }

    pub fn finish_request(&self, browser: &[u8]) -> Vec<u8> {
        let mut out = self.container(browser, &self.finish);
        pb::bytes(&mut out, 8, CONFIRMATION.as_bytes());
        out
    }

    /// Reads the phone's answer to our init (its server init): the emoji to show.
    pub fn server_init(&mut self, answer: &[u8]) -> Result<&'static str, String> {
        let a = Msg::parse(answer);
        if a.num(1) != 0 {
            return Err(finish_error(answer).unwrap_or_else(|| "The phone refused the pairing.".into()));
        }
        let data = a.bytes(5);
        let um = Msg::parse(data);
        if um.num(1) != 3 {
            return Err(format!("unexpected handshake message {}", um.num(1)));
        }
        let si = um.msg(2);
        if si.num(1) != 1 || si.num(3) != 100 || si.bytes(2).len() != 32 {
            return Err("unexpected handshake parameters".into());
        }
        let ec = si.msg(4).msg(2);
        let coord = |b: &[u8]| -> Result<[u8; 32], String> {
            let b = if b.len() == 33 && b[0] == 0 { &b[1..] } else { b };
            if b.len() > 32 {
                return Err("bad key".into());
            }
            let mut out = [0u8; 32];
            out[32 - b.len()..].copy_from_slice(b);
            Ok(out)
        };
        let mut point = vec![4u8];
        point.extend_from_slice(&coord(ec.bytes(1))?);
        point.extend_from_slice(&coord(ec.bytes(2))?);
        let theirs = p256::PublicKey::from_sec1_bytes(&point).map_err(|_| "bad key".to_string())?;
        let shared = p256::ecdh::diffie_hellman(self.key.to_nonzero_scalar(), theirs.as_affine());
        let secret = Sha256::digest(shared.raw_secret_bytes());
        let mut info = self.init.clone();
        info.extend_from_slice(data);
        let auth = hkdf(&secret, b"UKEY2 v1 auth", &info);
        self.next = hkdf(&secret, b"UKEY2 v1 next", &info).to_vec();
        self.kdf = a.num(7);
        let n = u32::from_be_bytes([auth[0], auth[1], auth[2], auth[3]]) as usize;
        match a.num(6) {
            0 => Ok(EMOJI_V0[n % EMOJI_V0.len()]),
            1 => {
                let list = emoji_v1();
                Ok(list[n % list.len()])
            }
            v => Err(format!("unsupported verification code version {v}")),
        }
    }

    /// The pairing's AES and HMAC keys, once the phone accepted our finish.
    pub fn keys(&self) -> Result<(Vec<u8>, Vec<u8>), String> {
        let client = hkdf(&self.next, &KEY_INFO, b"client");
        let server = hkdf(&self.next, &KEY_INFO, b"server");
        match self.kdf {
            0 => Ok((client.to_vec(), server.to_vec())),
            1 => {
                let (lo, hi) = if byte_hash(&client) < byte_hash(&server) { (client, server) } else { (server, client) };
                let mut all = KEY_INFO.to_vec();
                all.extend_from_slice(&lo);
                all.extend_from_slice(&hi);
                let h = Sha256::digest(&all);
                Ok((hkdf(&h, b"Ditto salt 1", b"Ditto info 1").to_vec(), hkdf(&h, b"Ditto salt 2", b"Ditto info 2").to_vec()))
            }
            v => Err(format!("unsupported key derivation version {v}")),
        }
    }
}

/// The reason the phone gave for not pairing, if it did (in a handshake answer).
pub fn finish_error(answer: &[u8]) -> Option<String> {
    let a = Msg::parse(answer);
    if a.num(1) == 0 {
        return None;
    }
    Some(
        match a.num(2) {
            5 => "The emoji chosen on the phone wasn't the one shown here. Try again.",
            7 | 26 | 27 => "The pairing was cancelled on the phone.",
            2 | 3 | 6 => "The pairing timed out on the phone. Try again.",
            10 | 23 => "Another pairing was started since. Try again.",
            _ => "The phone refused the pairing.",
        }
        .to_string(),
    )
}

/// Salt of the pairing's keys.
const KEY_INFO: [u8; 32] = [
    130, 170, 85, 160, 211, 151, 248, 131, 70, 202, 28, 238, 141, 57, 9, 185, 95, 19, 250, 125, 235, 29, 74, 179, 131, 118, 184, 37, 109, 168, 85, 16,
];

/// The emoji of version 1: version 0's without repeats or those removed, then the new ones.
fn emoji_v1() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = vec![];
    for e in EMOJI_V0 {
        if !out.contains(&e) && !EMOJI_V1_REMOVED.contains(&e) {
            out.push(e);
        }
    }
    out.extend(EMOJI_V1_ADDED);
    out
}

// The emoji the phone and the computer both draw from (Google's lists, in their order).
const EMOJI_V0: [&str; 305] = [
    "😁", "😅", "🤣", "🫠", "🥰", "😇", "🤩", "😘", "😜", "🤗", "🤔", "🤐", "😴", "🥶", "🤯", "🤠", "🥳", "🥸", "😎",
    "🤓", "🧐", "🥹", "😭", "😱", "😖", "🥱", "😮‍💨", "🤡", "💩", "👻", "👽", "🤖", "😻", "💌", "💘", "💕", "❤", "💢",
    "💥", "💫", "💬", "🗯", "💤", "👋", "🙌", "🙏", "✍", "🦶", "👂", "🧠", "🦴", "👀", "🧑", "🧚", "🧍", "👣", "🐵",
    "🐶", "🐺", "🦊", "🦁", "🐯", "🦓", "🦄", "🐑", "🐮", "🐷", "🐿", "🐰", "🦇", "🐻", "🐨", "🐼", "🦥", "🐾", "🐔",
    "🐥", "🐦", "🕊", "🦆", "🦉", "🪶", "🦩", "🐸", "🐢", "🦎", "🐍", "🐳", "🐬", "🦭", "🐠", "🐡", "🦈", "🪸", "🐌",
    "🦋", "🐛", "🐝", "🐞", "🪱", "💐", "🌸", "🌹", "🌻", "🌱", "🌲", "🌴", "🌵", "🌾", "☘", "🍁", "🍂", "🍄", "🪺",
    "🍇", "🍈", "🍉", "🍋", "🍌", "🍍", "🍎", "🍐", "🍒", "🍓", "🥝", "🥥", "🥑", "🥕", "🌽", "🌶", "🫑", "🥦", "🥜",
    "🍞", "🥐", "🥨", "🧀", "🍗", "🍔", "🍟", "🍕", "🌭", "🌮", "🥗", "🥣", "🍿", "🦀", "🦑", "🍦", "🍩", "🍪", "🍫",
    "🍰", "🍬", "🍭", "☕", "🫖", "🍹", "🥤", "🧊", "🥢", "🍽", "🥄", "🧭", "🏔", "🌋", "🏕", "🏖", "🪵", "🏗", "🏡",
    "🏰", "🛝", "🚂", "🛵", "🛴", "🛼", "🚥", "⚓", "🛟", "⛵", "✈", "🚀", "🛸", "🧳", "⏰", "🌙", "🌡", "🌞", "🪐",
    "🌠", "🌧", "🌀", "🌈", "☂", "⚡", "❄", "⛄", "🔥", "🎇", "🧨", "✨", "🎈", "🎉", "🎁", "🏆", "🏅", "⚽", "⚾",
    "🏀", "🏐", "🏈", "🎾", "🎳", "🏓", "🥊", "⛳", "⛸", "🎯", "🪁", "🔮", "🎮", "🧩", "🧸", "🪩", "🖼", "🎨", "🧵",
    "🧶", "🦺", "🧣", "🧤", "🧦", "🎒", "🩴", "👟", "👑", "👒", "🎩", "🧢", "💎", "🔔", "🎤", "📻", "🎷", "🪗", "🎸",
    "🎺", "🎻", "🥁", "📺", "🔋", "💻", "💿", "☎", "🕯", "💡", "📖", "📚", "📬", "✏", "✒", "🖌", "🖍", "📝", "💼",
    "📋", "📌", "📎", "🔑", "🔧", "🧲", "🪜", "🧬", "🔭", "🩹", "🩺", "🪞", "🛋", "🪑", "🛁", "🧹", "🧺", "🔱", "🏁",
    "🐪", "🐘", "🦃", "🍞", "🍜", "🍠", "🚘", "🤿", "🃏", "👕", "📸", "🏷", "✂", "🧪", "🚪", "🧴", "🧻", "🪣", "🧽",
    "🚸",
];
const EMOJI_V1_ADDED: [&str; 14] = [
    "🍋‍🟩", "🐦‍🔥", "🐲", "🪅", "🦜", "🏺", "🗿", "🫐", "⛽", "🍱", "🥡", "🧋", "🍼", "📐",
];
const EMOJI_V1_REMOVED: [&str; 10] = [
    "💻", "🤗", "💬", "👋", "😁", "😎", "😇", "🥰", "🤓", "🤩",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// The phone's side of the handshake, as a test double: its server init, then the
    /// emoji and keys it derives.
    fn phone_answer(client_init: &[u8], kdf: u64, codes: u64) -> (Vec<u8>, p256::SecretKey) {
        let _ = client_init;
        let key = p256::SecretKey::random(&mut rand_core::OsRng);
        let mut si = vec![];
        pb::num(&mut si, 1, 1);
        pb::bytes(&mut si, 2, &[7u8; 32]);
        pb::num(&mut si, 3, 100);
        pb::bytes(&mut si, 4, &ec_key(&key.public_key()));
        let mut a = vec![];
        pb::bytes(&mut a, 5, &ukey_message(3, &si));
        pb::num(&mut a, 6, codes);
        pb::num(&mut a, 7, kdf);
        (a, key)
    }

    #[test]
    fn both_sides_find_the_same_emoji_and_keys() {
        let mut h = Handshake::new("id".into(), 1);
        let (answer, phone) = phone_answer(&h.init, 1, 1);
        let emoji = h.server_init(&answer).unwrap();
        // The phone's computation, from our public key (in our client finish).
        let ours = Msg::parse(&h.finish).msg(2).msg(1).msg(2);
        let mut point = vec![4u8];
        point.extend_from_slice(&ours.bytes(1)[1..]);
        point.extend_from_slice(&ours.bytes(2)[1..]);
        let pk = p256::PublicKey::from_sec1_bytes(&point).unwrap();
        let secret = Sha256::digest(p256::ecdh::diffie_hellman(phone.to_nonzero_scalar(), pk.as_affine()).raw_secret_bytes());
        let mut info = h.init.clone();
        info.extend_from_slice(Msg::parse(&answer).bytes(5));
        let auth = hkdf(&secret, b"UKEY2 v1 auth", &info);
        let n = u32::from_be_bytes([auth[0], auth[1], auth[2], auth[3]]) as usize;
        assert_eq!(emoji, emoji_v1()[n % emoji_v1().len()]);
        let (aes, mac) = h.keys().unwrap();
        assert_eq!((aes.len(), mac.len()), (32, 32));
        assert_ne!(aes, mac);
        // The commitment in the init is the finish's SHA-512.
        let ci = Msg::parse(&h.init).msg(2);
        assert_eq!(ci.msg(3).bytes(2), Sha512::digest(&h.finish).as_slice());
    }

    #[test]
    fn the_emoji_lists() {
        assert_eq!(EMOJI_V0.len(), 305);
        let v1 = emoji_v1();
        // One repeat (🍞) and ten removed, fourteen added.
        assert_eq!(v1.len(), 305 - 1 - 10 + 14);
        assert!(!v1.contains(&"💻") && v1.contains(&"🐲"));
    }

    #[test]
    fn hashes_as_java_and_the_web_client_do() {
        assert_eq!(byte_hash(&[]), 1);
        assert_eq!(byte_hash(&[1, 2]), (31 + 1) * 31 + 2);
        assert_eq!(byte_hash(&[0xff]), 31 - 1);
        let h = sapisid_hash(1700000000, "abc");
        assert!(h.starts_with("SAPISIDHASH 1700000000_") && h.len() == "SAPISIDHASH 1700000000_".len() + 40);
    }

    #[test]
    fn the_phone_is_found_among_the_devices() {
        use base64::Engine as _;
        let b = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let mut item8 = vec![];
        pb::num(&mut item8, 1, 1);
        pb::num(&mut item8, 2, 1712345678901);
        let item8 = base64::engine::general_purpose::STANDARD.encode(item8);
        let v = serde_json::json!([null, null, [
            [[1, "web", "GDitto"]],
            [[b("old-phone"), null, null, 1, null, null, 5], [b("me"), null, null, 6]],
            [[b("phone"), null, 1, 6, null, null, 1765000000000000i64, item8], [b("laptop"), null, 6, 6]]
        ]]);
        let p = phones(&v);
        assert_eq!(p[0], Phone { reg_id: "phone".into(), id: 1712345678901, last_seen_us: 1765000000000000 });
        assert_eq!(p.iter().map(|x| x.reg_id.as_str()).collect::<Vec<_>>(), ["phone", "old-phone"]);
    }

    #[test]
    fn a_refusal_is_read() {
        let mut a = vec![];
        pb::num(&mut a, 1, 1);
        pb::num(&mut a, 2, 5);
        assert!(finish_error(&a).unwrap().contains("emoji"));
        assert!(finish_error(&[]).is_none());
    }
}
