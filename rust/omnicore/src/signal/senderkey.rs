//! Sender keys: how group messages are encrypted once for all members. Each member device
//! hands out (inside a 1:1 message) a SenderKeyDistributionMessage = 0x33 ‖ protobuf
//! { distributionId 1 (16 bytes), chainId 2, iteration 3, chainKey 4, signingKey 5 }; its group
//! messages are SenderKeyMessage = 0x33 ‖ protobuf { distributionId 1, chainId 2, iteration 3,
//! ciphertext 4 } ‖ XEdDSA signature (64 bytes) by the signing key. Chain step: HMAC-SHA256 of
//! the chain key over 0x01 (message seed) and 0x02 (next chain key); message key: HKDF-SHA256
//! "WhisperGroup" over the seed, 48 bytes = IV (16) ‖ AES-256-CBC key (32).

use serde::{Deserialize, Serialize};

use super::crypto::{self, Res};
use super::store::{Store, b64, unb64};
use crate::tt::pb;

const VERSION_BYTE: u8 = 0x33;
const MAX_JUMP: u32 = 25_000;
const MAX_SKIPPED: usize = 2000;
const MAX_STATES: usize = 5;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Chain {
    chain_id: u32,
    iteration: u32,
    key: String,
    signing: String,
    /// The signing private key, on our own chains.
    #[serde(default)]
    signing_private: String,
    #[serde(default)]
    skipped: Vec<(u32, String)>,
}

fn slot(sender: &str, device: u32, dist: &[u8]) -> String {
    format!("sk.{sender}.{device}.{}", b64(dist))
}

fn load(store: &Store, k: &str) -> Vec<Chain> {
    store.get(k).and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_default()
}

fn save(store: &Store, k: &str, chains: &[Chain]) -> Res<()> {
    let v = serde_json::to_vec(chains).map_err(|e| e.to_string())?;
    store.try_put(k, &v).map_err(|e| format!("couldn't save a sender key: {e}"))
}

/// Held while our own sender keys are read, moved on and saved: two group messages sent at
/// once must not both take the same message key.
static OWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn own_lock() -> std::sync::MutexGuard<'static, ()> {
    OWN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Keeps a member device's sender key from its distribution message.
pub fn process_distribution(store: &Store, sender: &str, device: u32, skdm: &[u8]) -> Res<()> {
    if skdm.first() != Some(&VERSION_BYTE) {
        return Err("sender key distribution: unknown version".into());
    }
    let m = pb::Msg::parse(&skdm[1..]);
    let (dist, key, signing) = (m.bytes(1), m.bytes(4), m.bytes(5));
    if dist.len() != 16 || key.len() != 32 || signing.len() != 33 {
        return Err("bad sender key distribution".into());
    }
    let k = slot(sender, device, dist);
    let mut chains = load(store, &k);
    let chain_id = m.num(2) as u32;
    if chains.iter().any(|c| c.chain_id == chain_id && c.signing == b64(signing)) {
        return Ok(());
    }
    chains.insert(0, Chain { chain_id, iteration: m.num(3) as u32, key: b64(key), signing: b64(signing), signing_private: String::new(), skipped: vec![] });
    chains.truncate(MAX_STATES);
    save(store, &k, &chains)
}

fn derive(seed: &[u8]) -> ([u8; 16], [u8; 32]) {
    let k = crypto::hkdf(None, seed, b"WhisperGroup", 48);
    (k[..16].try_into().unwrap(), k[16..].try_into().unwrap())
}

/// Decrypts a member device's group message.
pub fn decrypt(store: &Store, sender: &str, device: u32, msg: &[u8]) -> Res<Vec<u8>> {
    if msg.len() < 1 + 64 || msg[0] != VERSION_BYTE {
        return Err("sender key message: unknown version".into());
    }
    let (signed, sig) = msg.split_at(msg.len() - 64);
    let m = pb::Msg::parse(&signed[1..]);
    let k = slot(sender, device, m.bytes(1));
    let mut chains = load(store, &k);
    let chain_id = m.num(2) as u32;
    let c = chains.iter_mut().find(|c| c.chain_id == chain_id).ok_or("no sender key from this member yet")?;
    if !crypto::public_key(&unb64(&c.signing))?.verify_signature(signed, sig) {
        return Err("sender key message: bad signature".into());
    }
    let iteration = m.num(3) as u32;
    let seed = if iteration < c.iteration {
        let pos = c.skipped.iter().position(|(i, _)| *i == iteration).ok_or("old group message (key already used)")?;
        unb64(&c.skipped.remove(pos).1)
    } else {
        if iteration - c.iteration > MAX_JUMP {
            return Err("group message too far ahead".into());
        }
        let mut key = unb64(&c.key);
        while c.iteration < iteration {
            c.skipped.push((c.iteration, b64(&crypto::hmac256(&key, &[&[1]]))));
            key = crypto::hmac256(&key, &[&[2]]).to_vec();
            c.iteration += 1;
        }
        if c.skipped.len() > MAX_SKIPPED {
            let drop = c.skipped.len() - MAX_SKIPPED;
            c.skipped.drain(..drop);
        }
        let seed = crypto::hmac256(&key, &[&[1]]).to_vec();
        c.key = b64(&crypto::hmac256(&key, &[&[2]]));
        c.iteration = iteration + 1;
        seed
    };
    let (iv, cipher) = derive(&seed);
    let plain = crypto::cbc_decrypt(&cipher, &iv, m.bytes(4))?;
    save(store, &k, &chains)?;
    Ok(plain)
}

/// Our own sender key for a distribution ID: its distribution message (made on first use).
pub fn own_distribution(store: &Store, me: &str, device: u32, dist: &[u8; 16]) -> Res<Vec<u8>> {
    let k = slot(me, device, dist);
    let _held = own_lock();
    let mut chains = load(store, &k);
    if chains.iter().all(|c| c.signing_private.is_empty()) {
        let signing = crypto::new_keypair();
        let chain_id = u32::from_le_bytes(crypto::random::<4>()) >> 1;
        chains.insert(0, Chain { chain_id, iteration: 0, key: b64(&crypto::random::<32>()), signing: b64(&signing.public_key.serialize()), signing_private: b64(signing.private_key.serialize()), skipped: vec![] });
        chains.truncate(MAX_STATES);
        save(store, &k, &chains)?;
    }
    let c = chains.iter().find(|c| !c.signing_private.is_empty()).ok_or("no sender key")?;
    let mut out = vec![VERSION_BYTE];
    pb::bytes(&mut out, 1, dist);
    pb::num(&mut out, 2, u64::from(c.chain_id));
    pb::num(&mut out, 3, u64::from(c.iteration));
    pb::bytes(&mut out, 4, &unb64(&c.key));
    pb::bytes(&mut out, 5, &unb64(&c.signing));
    Ok(out)
}

/// Encrypts one group message with our sender key (see own_distribution).
pub fn encrypt(store: &Store, me: &str, device: u32, dist: &[u8; 16], plain: &[u8]) -> Res<Vec<u8>> {
    let k = slot(me, device, dist);
    let _held = own_lock();
    let mut chains = load(store, &k);
    let c = chains.iter_mut().find(|c| !c.signing_private.is_empty()).ok_or("no sender key for this group yet")?;
    let key = unb64(&c.key);
    let (iv, cipher) = derive(&crypto::hmac256(&key, &[&[1]]));
    let mut out = vec![VERSION_BYTE];
    pb::bytes(&mut out, 1, dist);
    pb::num(&mut out, 2, u64::from(c.chain_id));
    pb::num(&mut out, 3, u64::from(c.iteration));
    pb::bytes(&mut out, 4, &crypto::cbc_encrypt(&cipher, &iv, plain)?);
    let sig = crypto::sign(&crypto::private_key(&unb64(&c.signing_private))?, &out)?;
    out.extend_from_slice(&sig);
    c.key = b64(&crypto::hmac256(&key, &[&[2]]));
    c.iteration += 1;
    // Saved before the message can leave: otherwise the next one would reuse this key.
    save(store, &k, &chains)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_key_round_trip_out_of_order() {
        let store = Store::memory();
        let dist = [5u8; 16];
        let skdm = own_distribution(&store, "me", 2, &dist).unwrap();
        let a = encrypt(&store, "me", 2, &dist, b"one").unwrap();
        let b = encrypt(&store, "me", 2, &dist, b"two").unwrap();
        let peer = Store::memory();
        process_distribution(&peer, "me", 2, &skdm).unwrap();
        assert_eq!(decrypt(&peer, "me", 2, &b).unwrap(), b"two");
        assert_eq!(decrypt(&peer, "me", 2, &a).unwrap(), b"one");
        assert!(decrypt(&peer, "me", 2, &a).is_err());
        let mut bad = b.clone();
        bad[10] ^= 1;
        assert!(decrypt(&peer, "me", 2, &bad).is_err());
    }
}
