//! The few derivations of Signal's zkgroup layer that need no zero-knowledge proofs: a
//! group's ID and blob key from its master key, a profile key's version and access key. They
//! rest on a small HMAC-SHA256 sponge ("Sho"): absorb input, ratchet, squeeze output blocks.
//! Written for Mosaik from the behaviour of Signal's zkgroup (labels and layout as it uses them).

use super::crypto::{self, Res};

/// The HMAC-SHA256 sponge: a 32-byte chaining value; absorbing keys an HMAC with it, the
/// ratchet ends the input with 0x00; squeezing gives HMAC(cv, counter ‖ 0x01) blocks, then the
/// chaining value becomes HMAC(cv, output length ‖ 0x02).
#[derive(Clone)]
pub struct Sho {
    cv: [u8; 32],
    pending: Option<Vec<u8>>,
}

impl Sho {
    pub fn new(label: &[u8]) -> Sho {
        let mut s = Sho { cv: [0; 32], pending: None };
        s.absorb(label);
        s.ratchet();
        s
    }

    /// Sho as zkgroup starts it: the label, then the data.
    pub fn with(label: &[u8], data: &[u8]) -> Sho {
        let mut s = Sho::new(label);
        s.absorb(data);
        s.ratchet();
        s
    }

    pub fn absorb(&mut self, input: &[u8]) {
        self.pending.get_or_insert_with(Vec::new).extend_from_slice(input);
    }

    pub fn ratchet(&mut self) {
        if let Some(mut input) = self.pending.take() {
            input.push(0);
            self.cv = crypto::hmac256(&self.cv, &[&input]);
        }
    }

    pub fn squeeze(&mut self, n: usize) -> Vec<u8> {
        self.ratchet();
        let mut out = Vec::with_capacity(n);
        let mut i = 0u64;
        while out.len() < n {
            let block = crypto::hmac256(&self.cv, &[&i.to_be_bytes(), &[1]]);
            let take = (n - out.len()).min(32);
            out.extend_from_slice(&block[..take]);
            i += 1;
        }
        self.cv = crypto::hmac256(&self.cv, &[&(n as u64).to_be_bytes(), &[2]]);
        out
    }

    pub fn absorb_and_ratchet(&mut self, input: &[u8]) {
        self.absorb(input);
        self.ratchet();
    }

    pub fn squeeze64(&mut self) -> [u8; 64] {
        self.squeeze(64).try_into().unwrap()
    }

    /// A ristretto255 point from 64 output bytes (the two-step map).
    pub fn point(&mut self) -> super::zkgroup::Point {
        super::zkgroup::Point::from_uniform_bytes(&self.squeeze64())
    }

    /// A scalar from 64 output bytes, reduced.
    pub fn scalar(&mut self) -> super::zkgroup::Scalar {
        super::zkgroup::Scalar::from_bytes_mod_order_wide(&self.squeeze64())
    }
}

/// The SHA-256 sponge (used for some fixed generators): absorbing hashes 64 zero bytes, the
/// chaining value, then the input; the ratchet hashes that digest once more; squeezing hashes
/// 63 zeros ‖ 0x01 ‖ cv ‖ counter per block, then cv = H(63 zeros ‖ 0x02 ‖ cv ‖ length).
#[derive(Clone)]
pub struct ShoSha256 {
    cv: [u8; 32],
    pending: Option<Vec<u8>>,
}

impl ShoSha256 {
    pub fn new(label: &[u8]) -> ShoSha256 {
        let mut s = ShoSha256 { cv: [0; 32], pending: None };
        s.absorb(label);
        s.ratchet();
        s
    }

    pub fn absorb(&mut self, input: &[u8]) {
        self.pending.get_or_insert_with(Vec::new).extend_from_slice(input);
    }

    pub fn ratchet(&mut self) {
        use sha2::Digest;
        if let Some(input) = self.pending.take() {
            let inner = sha2::Sha256::new().chain_update([0u8; 64]).chain_update(self.cv).chain_update(&input).finalize();
            self.cv = sha2::Sha256::digest(inner).into();
        }
    }

    pub fn squeeze(&mut self, n: usize) -> Vec<u8> {
        use sha2::Digest;
        self.ratchet();
        let mut out = Vec::with_capacity(n);
        let mut i = 0u64;
        while out.len() < n {
            let block = sha2::Sha256::new().chain_update([0u8; 63]).chain_update([1u8]).chain_update(self.cv).chain_update(i.to_be_bytes()).finalize();
            let take = (n - out.len()).min(32);
            out.extend_from_slice(&block[..take]);
            i += 1;
        }
        self.cv = sha2::Sha256::new().chain_update([0u8; 63]).chain_update([2u8]).chain_update(self.cv).chain_update((n as u64).to_be_bytes()).finalize().into();
        out
    }

    pub fn point(&mut self) -> super::zkgroup::Point {
        super::zkgroup::Point::from_uniform_bytes(&self.squeeze(64).try_into().unwrap())
    }
}

/// A group's 32-byte identifier and its blob key (which encrypts the group's title and
/// other attributes), from its master key.
pub fn group_keys(master_key: &[u8]) -> ([u8; 32], [u8; 32]) {
    let mut s = Sho::with(b"Signal_ZKGroup_20200424_GroupMasterKey_GroupSecretParams_DeriveFromMasterKey", master_key);
    let id: [u8; 32] = s.squeeze(32).try_into().unwrap();
    let blob: [u8; 32] = s.squeeze(32).try_into().unwrap();
    (id, blob)
}

/// A group attribute (title, description…) encrypted with the blob key: AES-256-GCM-SIV
/// ciphertext ‖ 12-byte nonce ‖ one reserved byte; inside, a 4-byte padding length first.
pub fn decrypt_blob(blob_key: &[u8; 32], data: &[u8]) -> Res<Vec<u8>> {
    use aes_gcm_siv::aead::Aead;
    if data.len() < 12 + 1 + 16 {
        return Err("group attribute cut short".into());
    }
    let body = &data[..data.len() - 1];
    let (ct, nonce) = body.split_at(body.len() - 12);
    let nonce: [u8; 12] = nonce.try_into().unwrap();
    let cipher = <aes_gcm_siv::Aes256GcmSiv as aes_gcm_siv::KeyInit>::new_from_slice(blob_key).map_err(|_| "bad key")?;
    let plain = cipher.decrypt((&nonce).into(), ct).map_err(|_| "group attribute: bad ciphertext".to_string())?;
    if plain.len() < 4 {
        return Err("group attribute: bad padding".into());
    }
    let pad = u32::from_be_bytes(plain[..4].try_into().unwrap()) as usize;
    let inner = &plain[4..];
    if pad > inner.len() {
        return Err("group attribute: bad padding".into());
    }
    Ok(inner[..inner.len() - pad].to_vec())
}

/// The version of a profile key (hex, 64 characters), as profile requests name it.
pub fn profile_key_version(profile_key: &[u8], aci_uuid: &[u8]) -> String {
    let mut s = Sho::with(b"Signal_ZKGroup_20200424_ProfileKeyAndUid_ProfileKey_GetProfileKeyVersion", &[profile_key, aci_uuid].concat());
    s.squeeze(32).iter().map(|b| format!("{b:02x}")).collect()
}

/// The 16-byte unidentified access key of a profile key: AES-256 of the block 0…02.
#[allow(dead_code)] // sealed-sender sending: not yet
pub fn access_key(profile_key: &[u8]) -> Res<[u8; 16]> {
    // The first block of AES-CTR over zeros is the encrypted counter block itself.
    let key: &[u8; 32] = profile_key.try_into().map_err(|_| "bad profile key")?;
    let mut iv = [0u8; 16];
    iv[15] = 2;
    let mut out = [0u8; 16];
    crypto::ctr(key, &iv, &mut out);
    Ok(out)
}

/// A profile field (name, about…) encrypted with the profile key: 12-byte nonce ‖ AES-256-GCM;
/// inside, the text padded with zeros.
pub fn decrypt_profile_field(profile_key: &[u8], data: &[u8]) -> Res<Vec<u8>> {
    use aes_gcm::aead::Aead;
    if data.len() < 12 + 16 {
        return Err("profile field cut short".into());
    }
    let cipher = <aes_gcm::Aes256Gcm as aes_gcm::KeyInit>::new_from_slice(profile_key).map_err(|_| "bad profile key")?;
    let (nonce, ct) = data.split_at(12);
    let nonce: [u8; 12] = nonce.try_into().unwrap();
    let mut plain = cipher.decrypt((&nonce).into(), ct).map_err(|_| "profile field: bad ciphertext".to_string())?;
    while plain.last() == Some(&0) {
        plain.pop();
    }
    Ok(plain)
}

/// A profile name ("given\0family") as shown.
pub fn profile_name(raw: &[u8]) -> String {
    let s = String::from_utf8_lossy(raw);
    let mut parts = s.split('\0').map(str::trim).filter(|p| !p.is_empty());
    match (parts.next(), parts.next()) {
        (Some(g), Some(f)) => format!("{g} {f}"),
        (Some(g), None) => g.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sho_known_vector() {
        // The sponge's published test vector (label "asd", input "asdasd", 64 bytes out).
        let mut s = Sho::new(b"asd");
        s.absorb(b"asdasd");
        s.ratchet();
        let out = s.squeeze(64);
        let want = "392cb9449373037fa0c11aebed69cca3b7d3bc9790878f341729c65d5506442f04986cb5c9098f277c3ea640a4dc6e90372b433a90af9aea7072eaba3398c4fe";
        assert_eq!(out.iter().map(|b| format!("{b:02x}")).collect::<String>(), want);
    }

    #[test]
    fn blob_round_trip() {
        use aes_gcm_siv::aead::Aead;
        let (_, key) = group_keys(&[3u8; 32]);
        let mut plain = 2u32.to_be_bytes().to_vec();
        plain.extend_from_slice(b"title\0\0");
        let nonce = [9u8; 12];
        let mut data = <aes_gcm_siv::Aes256GcmSiv as aes_gcm_siv::KeyInit>::new_from_slice(&key).unwrap().encrypt((&nonce).into(), &plain[..]).unwrap();
        data.extend_from_slice(&nonce);
        data.push(0);
        assert_eq!(decrypt_blob(&key, &data).unwrap(), b"title");
    }

    #[test]
    fn profile_fields() {
        use aes_gcm::aead::Aead;
        let pk = [5u8; 32];
        let nonce = [1u8; 12];
        let mut data = nonce.to_vec();
        data.extend(<aes_gcm::Aes256Gcm as aes_gcm::KeyInit>::new_from_slice(&pk).unwrap().encrypt((&nonce).into(), &b"Ana\0Lopez\0\0\0"[..]).unwrap());
        assert_eq!(profile_name(&decrypt_profile_field(&pk, &data).unwrap()), "Ana Lopez");
        assert_eq!(profile_key_version(&pk, &[0x11; 16]).len(), 64);
        assert_eq!(access_key(&pk).unwrap().len(), 16);
    }

    #[test]
    fn access_key_known_answer() {
        let unhex = |h: &str| (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect::<Vec<u8>>();
        let pk = unhex("b95042a2c2d9e5b3bb09300ee408a172facd96e91b504e043a5a023dc4cff359");
        assert_eq!(access_key(&pk).unwrap().to_vec(), unhex("24fb96d4a5e333e9d4451205b9e2faed"));
    }
}
