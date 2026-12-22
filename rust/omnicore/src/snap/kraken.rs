//! "Kraken", how Snapchat encrypts group chats. A group has epochs, each with a number and a
//! 16-byte key; every message has a key of its own, wrapped with the epoch's. The epochs come in
//! the group's metadata (field 36), their keys encrypted for each device of each member.
//!
//! The metadata was seen in Snapchat Web's own syncs. No message encrypted this way was: how one
//! is made is read in the web client's code (December 2026).

use super::fidelius::{FideliusIdentity, Seal, Sealed};
use super::wire::{Fields, Value, WireResult, bytes, only, put_bytes, put_num};
use aes_gcm::{
    Aes128Gcm, KeyInit,
    aead::{Aead, Payload},
};
use hkdf::Hkdf;
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use sha2::Sha256;
use std::collections::HashMap;

/// The HKDF salt of every derivation here.
const SALT: [u8; 32] = [
    0xe1, 0x50, 0x23, 0xbe, 0x99, 0xfd, 0x24, 0x27, 0x8b, 0xc8, 0xb2, 0xeb, 0x44, 0x0c, 0xeb, 0x59,
    0xe9, 0xdf, 0x35, 0x32, 0xd4, 0x71, 0xb3, 0x32, 0x97, 0x09, 0x43, 0x2e, 0xd0, 0x8c, 0xb4, 0xa5,
];

const FAILED: &str = "Snapchat group encryption failed";

/// The groups' epochs this device can use.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct GroupKeys {
    /// The epoch each group is in: what is sent now is encrypted with its key.
    pub(crate) current: HashMap<[u8; 16], u32>,
    pub(crate) keys: HashMap<([u8; 16], u32), [u8; 16]>,
}

impl GroupKeys {
    /// Takes the epochs of a group's metadata: `1` the current one, `2` each of them.
    pub(crate) fn learn(&mut self, device: &FideliusIdentity, me: &[u8; 16], group: [u8; 16], metadata: &[u8]) {
        if let Some(current) = uint(metadata, 1) {
            self.current.insert(group, current);
        }
        for field in Fields::new(metadata).flatten() {
            if let (2, Value::Bytes(epoch)) = field
                && let Some(number) = uint(epoch, 1)
                && let Some(key) = epoch_key(device, me, number, epoch)
            {
                self.keys.insert((group, number), key);
            }
        }
    }
}

fn uint(data: &[u8], n: u32) -> Option<u32> {
    match only(data, n).ok()?? {
        Value::Varint(v) if v > 0 => u32::try_from(v).ok(),
        _ => None,
    }
}

fn blob(data: &[u8], n: u32) -> Option<&[u8]> {
    bytes(data, n).ok().flatten()
}

/// An epoch's key: the one encrypted for this device (`5`: who encrypted it, their public key,
/// and for each member `{1: nonce, 2: key id, 3: key}` per device), else the one Snapchat gives
/// beside it (`2`), which its web client also falls back on.
fn epoch_key(device: &FideliusIdentity, me: &[u8; 16], number: u32, epoch: &[u8]) -> Option<[u8; 16]> {
    let ours = || {
        for (n, from) in Fields::new(epoch).flatten() {
            let (5, Value::Bytes(from)) = (n, from) else { continue };
            let Some(theirs) = blob(from, 2) else { continue };
            for (n, member) in Fields::new(from).flatten() {
                let (3, Value::Bytes(member)) = (n, member) else { continue };
                if blob(member, 1).and_then(|id| blob(id, 1)) != Some(me) {
                    continue;
                }
                for (n, entry) in Fields::new(member).flatten() {
                    let (2, Value::Bytes(entry)) = (n, entry) else { continue };
                    if blob(entry, 2).is_some_and(|id| device.matches_key_id(id))
                        && let Some(key) = open_epoch_key(device, theirs, number, entry)
                    {
                        return Some(key);
                    }
                }
            }
        }
        None
    };
    ours().or_else(|| blob(epoch, 2)?.try_into().ok())
}

fn open_epoch_key(device: &FideliusIdentity, theirs: &[u8], number: u32, entry: &[u8]) -> Option<[u8; 16]> {
    let nonce: [u8; 12] = blob(entry, 1)?.try_into().ok()?;
    let (shared, theirs, ours) = device.shared_with(theirs)?;
    let key = derive::<16>(&shared, b"Add-Device-Derive")?;
    let aad = [number_item(number), item(&theirs), item(&ours)].concat();
    Aes128Gcm::new_from_slice(&key)
        .ok()?
        .decrypt((&nonce).into(), Payload { msg: blob(entry, 3)?, aad: &aad })
        .ok()?
        .try_into()
        .ok()
}

/// What several values are joined as before they are derived from or signed: type, length, value.
fn item(value: &[u8]) -> Vec<u8> {
    let mut out = vec![1];
    out.extend_from_slice(&(value.len() as u16).to_be_bytes());
    out.extend_from_slice(value);
    out
}

fn number_item(value: u32) -> Vec<u8> {
    let mut out = vec![129, 0, 4];
    out.extend_from_slice(&value.to_be_bytes());
    out
}

fn derive<const N: usize>(secret: &[u8], label: &[u8]) -> Option<[u8; N]> {
    let mut out = [0u8; N];
    Hkdf::<Sha256>::new(Some(&SALT), secret).expand(label, &mut out).ok()?;
    Some(out)
}

/// The key a message's own key is wrapped with, and its IV: from the sender (the device's key ID
/// and the account), the epoch's key and the message's nonce.
fn wrapping(key_id: &[u8], sender: &[u8], epoch_key: &[u8; 16], nonce: &[u8]) -> Option<([u8; 16], [u8; 12])> {
    let secret = [item(key_id), item(sender), item(epoch_key)].concat();
    Some((derive(&secret, b"Wrapping-Key-Derive")?, derive(nonce, b"WK-IV-Derive")?))
}

/// A message opened: its contents, then the IV and the key they were encrypted with, which a
/// save in the chat gives to Snapchat.
pub(crate) struct Opened {
    pub contents: Vec<u8>,
    pub iv: [u8; 12],
    pub key: Vec<u8>,
}

/// Opens a group's message: `params` its envelope's `{1: nonce, 2: sender's key ID}`, and in the
/// destination's field 99, `7: {1: wrapped key, 2: epoch, 3: signature}`. The signature is not
/// checked, nor does Snapchat Web. `None`: this device has no key for that epoch, or it doesn't
/// open the message.
pub(crate) fn open(groups: &GroupKeys, params: &[u8], destination: &[u8], sender: &[u8], contents: &[u8]) -> Option<Opened> {
    let group: [u8; 16] = blob(blob(blob(destination, 1)?, 1)?, 1)?.try_into().ok()?;
    let sealed = blob(blob(destination, 99)?, 7)?;
    let number = uint(sealed, 2)?;
    let nonce = blob(params, 1).filter(|n| n.len() == 12)?;
    let (wk, wk_iv) = wrapping(blob(params, 2)?, sender, groups.keys.get(&(group, number))?, nonce)?;
    let aad = number_item(number);
    let key = Aes128Gcm::new_from_slice(&wk).ok()?.decrypt((&wk_iv).into(), Payload { msg: blob(sealed, 1)?, aad: &aad }).ok()?;
    let iv = derive(nonce, b"CEK-IV-Derive")?;
    let contents = Aes128Gcm::new_from_slice(&key).ok()?.decrypt((&iv).into(), contents).ok()?;
    Some(Opened { contents, iv, key })
}

/// Encrypts what is sent to one group, for its current epoch.
pub(crate) struct ToGroup {
    from: FideliusIdentity,
    me: [u8; 16],
    epoch: u32,
    key: [u8; 16],
}

impl ToGroup {
    /// `None` when the group has no epoch, or not one whose key is here. Making one is left to
    /// Snapchat's apps.
    pub(crate) fn new(from: FideliusIdentity, me: [u8; 16], group: [u8; 16]) -> Option<Self> {
        let (epoch, key) = {
            let groups = from.groups.lock().unwrap();
            let epoch = *groups.current.get(&group)?;
            (epoch, *groups.keys.get(&(group, epoch))?)
        };
        Some(Self { from, me, epoch, key })
    }
}

impl Seal for ToGroup {
    fn seal(&self, contents: &[u8]) -> WireResult<Sealed> {
        let (mut key, mut nonce) = ([0u8; 16], [0u8; 12]);
        for part in [&mut key[..], &mut nonce[..]] {
            getrandom::getrandom(part).map_err(|_| FAILED)?;
        }
        let key_id = self.from.primary_key_id();
        let (wk, wk_iv) = wrapping(key_id, &self.me, &self.key, &nonce).ok_or(FAILED)?;
        let iv: [u8; 12] = derive(&nonce, b"CEK-IV-Derive").ok_or(FAILED)?;
        let aad = number_item(self.epoch);
        let wrapped = Aes128Gcm::new_from_slice(&wk)
            .map_err(|_| FAILED)?
            .encrypt((&wk_iv).into(), Payload { msg: &key, aad: &aad })
            .map_err(|_| FAILED)?;
        let contents = Aes128Gcm::new_from_slice(&key).map_err(|_| FAILED)?.encrypt((&iv).into(), contents).map_err(|_| FAILED)?;
        // Contents too long for a two-byte length: the client keeps the low bytes, as `item` does.
        let signature: Signature = SigningKey::from(&self.from.secret).sign(&[item(&wrapped), item(&contents)].concat());

        let mut params = Vec::new();
        put_bytes(&mut params, 1, &nonce);
        put_bytes(&mut params, 2, key_id);
        let mut encryption = Vec::new();
        put_bytes(&mut encryption, 7, &params);
        let mut sealed = Vec::new();
        put_bytes(&mut sealed, 1, &wrapped);
        put_num(&mut sealed, 2, u64::from(self.epoch));
        put_bytes(&mut sealed, 3, &signature.to_bytes());
        let mut keys = Vec::new();
        put_bytes(&mut keys, 7, &sealed);
        Ok(Sealed { encryption, keys, contents })
    }
}

#[cfg(test)]
mod tests {
    use super::super::wire::{ChatBody, Method, group_epochs, packet, put_id, raw_id};
    use super::super::{chat_text, send_ack};
    use super::*;
    use p256::ecdsa::{VerifyingKey, signature::Verifier};

    const ME: &str = "11111111-1111-4111-8111-111111111111";
    const ANA: &str = "22222222-2222-4222-8222-222222222222";
    const GROUP: &str = "33333333-3333-4333-8333-333333333333";

    fn device() -> FideliusIdentity {
        FideliusIdentity::generate().unwrap()
    }

    /// An epoch as a group's metadata carries it: its key encrypted by one device for others.
    fn epoch(number: u32, key: &[u8; 16], by: &FideliusIdentity, to: &[(&str, &FideliusIdentity)], beside: bool) -> Vec<u8> {
        let mut from = Vec::new();
        let mut who = Vec::new();
        put_bytes(&mut who, 1, &raw_id(ANA).unwrap());
        put_bytes(&mut from, 1, &who);
        put_bytes(&mut from, 2, &by.pub_compressed);
        for (member, device) in to {
            let (shared, theirs, ours) = by.shared_with(&device.pub_compressed).unwrap();
            let aad = [number_item(number), item(&ours), item(&theirs)].concat();
            let nonce = [number as u8; 12];
            let wrapped = Aes128Gcm::new_from_slice(&derive::<16>(&shared, b"Add-Device-Derive").unwrap())
                .unwrap()
                .encrypt((&nonce).into(), Payload { msg: key, aad: &aad })
                .unwrap();
            assert_eq!(wrapped.len(), 32);
            let mut entry = Vec::new();
            put_bytes(&mut entry, 1, &nonce);
            put_bytes(&mut entry, 2, device.primary_key_id());
            put_bytes(&mut entry, 3, &wrapped);
            let mut for_member = Vec::new();
            put_id(&mut for_member, 1, member).unwrap();
            put_bytes(&mut for_member, 2, &entry);
            put_bytes(&mut from, 3, &for_member);
        }
        let mut out = Vec::new();
        put_num(&mut out, 1, u64::from(number));
        if beside {
            put_bytes(&mut out, 2, key);
        }
        put_num(&mut out, 4, 1_780_000_000_000);
        put_bytes(&mut out, 5, &from);
        out
    }

    fn metadata(current: u32, epochs: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        put_num(&mut out, 1, u64::from(current));
        for e in epochs {
            put_bytes(&mut out, 2, e);
        }
        out
    }

    fn learn(device: &FideliusIdentity, me: &str, metadata: &[u8]) {
        device.groups.lock().unwrap().learn(device, &raw_id(me).unwrap(), raw_id(GROUP).unwrap(), metadata);
    }

    #[test]
    fn an_epochs_key_is_read_by_the_devices_it_is_for() {
        let [here, ana, other] = [(); 3].map(|_| device());
        let given = metadata(2, &[epoch(1, &[7; 16], &ana, &[(ANA, &other), (ME, &here)], false), epoch(2, &[8; 16], &ana, &[(ME, &here)], false)]);
        learn(&here, ME, &given);
        let group = raw_id(GROUP).unwrap();
        let groups = here.groups.lock().unwrap().clone();
        assert_eq!(groups.current.get(&group), Some(&2));
        assert_eq!((groups.keys.get(&(group, 1)), groups.keys.get(&(group, 2))), (Some(&[7; 16]), Some(&[8; 16])));

        // Someone else's entry, or a device that isn't in it: nothing, unless the key is beside.
        learn(&here, ANA, &metadata(3, &[epoch(3, &[9; 16], &ana, &[(ME, &here)], false)]));
        assert_eq!(here.groups.lock().unwrap().keys.get(&(group, 3)), None);
        learn(&other, ME, &given);
        assert!(other.groups.lock().unwrap().keys.is_empty());
        learn(&other, ME, &metadata(1, &[epoch(1, &[7; 16], &ana, &[(ME, &here)], true)]));
        assert_eq!(other.groups.lock().unwrap().keys.get(&(group, 1)), Some(&[7; 16]));
    }

    #[test]
    fn a_text_sent_to_a_group_is_read_and_saved_by_its_members_only() {
        let [here, ana, other] = [(); 3].map(|_| device());
        let given = metadata(1, &[epoch(1, &[7; 16], &ana, &[(ME, &here), (ANA, &ana)], false)]);
        learn(&here, ME, &given);
        learn(&ana, ANA, &given);
        let (me, group) = (raw_id(ME).unwrap(), raw_id(GROUP).unwrap());
        let to = ToGroup::new(here.clone(), me, group).unwrap();
        let request = send_ack::text_request(ME, GROUP, 5, "see you at noon", 9, [1; 16], None, Some(&to)).unwrap();
        let body = &request[5..];
        let (destination, envelope) = (blob(body, 3).unwrap(), blob(body, 4).unwrap());

        let read = |device: &FideliusIdentity, sender: &[u8]| {
            chat_text::decode_envelope_with_fidelius(envelope, destination, sender, &me, Some(device)).unwrap()
        };
        assert_eq!(read(&ana, &me), Some(ChatBody::Text("see you at noon".into())));
        assert_eq!(read(&here, &me), Some(ChatBody::Text("see you at noon".into())));
        // Not from who it says, or no key for that epoch.
        assert_eq!(read(&ana, &raw_id(ANA).unwrap()), Some(ChatBody::GroupEncrypted));
        assert_eq!(read(&other, &me), Some(ChatBody::GroupEncrypted));

        // The signature is over the wrapped key then the contents, by the sending device.
        let sealed = blob(blob(destination, 99).unwrap(), 7).unwrap();
        let signed = [item(blob(sealed, 1).unwrap()), item(blob(envelope, 4).unwrap())].concat();
        let key = VerifyingKey::from_sec1_bytes(&here.pub_compressed).unwrap();
        key.verify(&signed, &Signature::from_slice(blob(sealed, 3).unwrap()).unwrap()).unwrap();

        // Saved under its own key, it opens for everyone, as other saved messages do.
        let saved = chat_text::save_encryption(envelope, destination, &me, &me, Some(&ana)).unwrap();
        let mut kept = Vec::new();
        put_num(&mut kept, 2, 1);
        put_bytes(&mut kept, 3, &saved);
        put_bytes(&mut kept, 4, blob(envelope, 4).unwrap());
        assert_eq!(chat_text::decode_envelope_with_fidelius(&kept, &[], &[], &[], None).unwrap(), Some(ChatBody::Text("see you at noon".into())));
        assert!(chat_text::save_encryption(envelope, destination, &me, &me, Some(&other)).is_err());
    }

    #[test]
    fn a_group_without_a_usable_epoch_is_not_encrypted_for() {
        let [here, ana] = [(); 2].map(|_| device());
        let (me, group) = (raw_id(ME).unwrap(), raw_id(GROUP).unwrap());
        assert!(ToGroup::new(here.clone(), me, group).is_none());
        // Now in epoch 2, of which only the previous key is here.
        learn(&here, ME, &metadata(2, &[epoch(1, &[7; 16], &ana, &[(ME, &here)], false)]));
        assert!(ToGroup::new(here, me, group).is_none());
    }

    #[test]
    fn the_keys_are_found_in_a_sync_and_kept() {
        let [here, ana] = [(); 2].map(|_| device());
        let mut info = Vec::new();
        put_id(&mut info, 1, GROUP).unwrap();
        put_bytes(&mut info, 36, &metadata(1, &[epoch(1, &[7; 16], &ana, &[(ME, &here)], false)]));
        let mut delta = Vec::new();
        put_bytes(&mut delta, 3, &info);
        let mut member = Vec::new();
        put_bytes(&mut member, 1, &delta);
        let mut batch = Vec::new();
        put_bytes(&mut batch, 1, &member);
        let trailer = b"\x80\0\0\0\x10grpc-status: 0\r\n";
        let answer = |body: &[u8]| [&packet(body.to_vec()).unwrap()[..], trailer].concat();

        let (one, all) = (answer(&delta), answer(&batch));
        let found = group_epochs(Method::DeltaSync, &one);
        assert_eq!(found, group_epochs(Method::BatchDeltaSync, &all));
        let [(group, metadata)] = found[..] else { panic!("one group") };
        assert_eq!(group, raw_id(GROUP).unwrap());
        learn(&here, ME, metadata);

        let dir = std::env::temp_dir().join(format!("mosaik-kraken-{}-{}", std::process::id(), crate::inbox::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("identity.json");
        here.save(&path).unwrap();
        let again = FideliusIdentity::load_or_create(&path).unwrap();
        assert!(*again.groups.lock().unwrap() == *here.groups.lock().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
