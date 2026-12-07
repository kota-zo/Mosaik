//! A Signal group's keys, as its members derive them from the group's master key: the group's
//! ID and blob key (zk.rs), and two ristretto255 key pairs that encrypt, deterministically, the
//! members' user IDs and profile keys as they are kept on Signal's group server (which never
//! sees them in the clear). Written for Mosaik from the scheme's description (Chase–Perrin–
//! Zaverucha, "The Signal Private Group System"): a value is a pair of points (M1, M2), its
//! ciphertext (a1·M1, a2·a1·M1 + M2); M2 encodes the value reversibly (Lizard for a user ID,
//! a one-way-hash-checked Elligator inverse for a profile key), M1 binds it.

pub use curve25519_dalek_5::ristretto::RistrettoPoint as Point;
pub use curve25519_dalek_5::scalar::Scalar;
use curve25519_dalek_5::ristretto::CompressedRistretto;

use super::crypto::Res;
use super::zk::Sho;

pub fn basepoint() -> Point {
    curve25519_dalek_5::constants::RISTRETTO_BASEPOINT_POINT
}

/// A point from its 32-byte encoding.
pub fn point(b: &[u8]) -> Res<Point> {
    CompressedRistretto::from_slice(b).ok().and_then(|c| c.decompress()).ok_or_else(|| "bad group key point".to_string())
}

pub fn scalar(b: &[u8]) -> Res<Scalar> {
    let a: [u8; 32] = b.try_into().map_err(|_| "bad scalar")?;
    Option::from(Scalar::from_canonical_bytes(a)).ok_or_else(|| "bad scalar".to_string())
}

/// The two fixed generators of an encryption domain.
fn generators(label: &[u8]) -> [Point; 2] {
    let mut s = Sho::with(label, b"");
    [s.point(), s.point()]
}

pub fn uid_generators() -> [Point; 2] {
    static G: std::sync::OnceLock<[Point; 2]> = std::sync::OnceLock::new();
    *G.get_or_init(|| generators(b"Signal_ZKGroup_20200424_Constant_UidEncryption_SystemParams_Generate"))
}

pub fn profile_key_generators() -> [Point; 2] {
    static G: std::sync::OnceLock<[Point; 2]> = std::sync::OnceLock::new();
    *G.get_or_init(|| generators(b"Signal_ZKGroup_20200424_Constant_ProfileKeyEncryption_SystemParams_Generate"))
}

/// One of a group's two encryption key pairs: A = a1·G1 + a2·G2 is public.
#[derive(Clone, Copy)]
pub struct EncKey {
    pub a1: Scalar,
    pub a2: Scalar,
    pub public: Point,
    pub g: [Point; 2],
}

impl EncKey {
    fn derive(sho: &mut Sho, g: [Point; 2]) -> EncKey {
        let a1 = sho.scalar();
        let a2 = sho.scalar();
        EncKey { a1, a2, public: a1 * g[0] + a2 * g[1], g }
    }

    pub fn encrypt(&self, m: [Point; 2]) -> [Point; 2] {
        let e1 = self.a1 * m[0];
        [e1, self.a2 * e1 + m[1]]
    }

    fn second_point(&self, e: [Point; 2]) -> Res<Point> {
        if e[0] == basepoint() {
            return Err("bad group ciphertext".into());
        }
        Ok(e[1] - self.a2 * e[0])
    }
}

/// A Signal user ID as the group system takes it: its 16 bytes, and whether it is a PNI
/// (phone-number identity) rather than an ACI.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ServiceId {
    pub uuid: [u8; 16],
    pub pni: bool,
}

impl ServiceId {
    pub fn aci(uuid: [u8; 16]) -> Self {
        ServiceId { uuid, pni: false }
    }

    /// From "uuid" or "PNI:uuid".
    pub fn parse(s: &str) -> Option<Self> {
        let (pni, u) = match s.strip_prefix("PNI:") {
            Some(u) => (true, u),
            None => (false, s),
        };
        Some(ServiceId { uuid: uuid_bytes(u)?, pni })
    }

    pub fn text(&self) -> String {
        let u = uuid_text(&self.uuid);
        if self.pni { format!("PNI:{u}") } else { u }
    }

    fn binary(&self) -> Vec<u8> {
        if self.pni { [&[1u8][..], &self.uuid].concat() } else { self.uuid.to_vec() }
    }

    /// The pair of points that stands for this ID (M1 binds it, M2 encodes it).
    pub fn points(&self) -> [Point; 2] {
        [self.m1(), Point::lizard_encode::<sha2_11::Sha256>(&self.uuid)]
    }

    pub fn m1(&self) -> Point {
        let mut s = Sho::new(b"Signal_ZKGroup_20200424_UID_CalcM1");
        s.absorb_and_ratchet(&self.binary());
        s.point()
    }
}

pub fn uuid_bytes(s: &str) -> Option<[u8; 16]> {
    let h: String = s.chars().filter(|c| *c != '-').collect();
    // ASCII only: the pairs below are cut by bytes (a "é" would split a character).
    if h.len() != 32 || !h.is_ascii() {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

pub fn uuid_text(b: &[u8; 16]) -> String {
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// The point pair of a profile key, bound to its owner's ACI.
#[cfg(test)]
fn profile_key_points(pk: &[u8; 32], aci: &[u8; 16]) -> [Point; 2] {
    let mut enc = *pk;
    enc[0] &= 254;
    enc[31] &= 63;
    [profile_key_m3(pk, aci), Point::map_to_curve(enc)]
}

fn profile_key_m3(pk: &[u8; 32], aci: &[u8; 16]) -> Point {
    let mut s = Sho::new(b"Signal_ZKGroup_20200424_ProfileKeyAndUid_ProfileKey_CalcM3");
    s.absorb_and_ratchet(&[&pk[..], &aci[..]].concat());
    Point::map_to_curve(s.squeeze(32).try_into().unwrap())
}

fn points_of(b: &[u8]) -> Res<[Point; 2]> {
    // A ciphertext as the group server keeps it: a reserved byte (0), then the two points.
    let b = match b.len() {
        65 if b[0] == 0 => &b[1..],
        64 => b,
        _ => return Err("bad group ciphertext".into()),
    };
    Ok([point(&b[..32])?, point(&b[32..])?])
}

fn ciphertext_bytes(e: [Point; 2]) -> Vec<u8> {
    let mut v = vec![0u8];
    v.extend_from_slice(e[0].compress().as_bytes());
    v.extend_from_slice(e[1].compress().as_bytes());
    v
}

/// What a group's master key gives.
#[derive(Clone)]
pub struct GroupParams {
    pub master: [u8; 32],
    pub id: [u8; 32],
    pub blob_key: [u8; 32],
    pub uid: EncKey,
    pub profile_key: EncKey,
}

impl GroupParams {
    pub fn derive(master: &[u8]) -> Res<GroupParams> {
        let master: [u8; 32] = master.try_into().map_err(|_| "bad group master key")?;
        let mut s = Sho::with(b"Signal_ZKGroup_20200424_GroupMasterKey_GroupSecretParams_DeriveFromMasterKey", &master);
        let id: [u8; 32] = s.squeeze(32).try_into().unwrap();
        let blob_key: [u8; 32] = s.squeeze(32).try_into().unwrap();
        let uid = EncKey::derive(&mut s, uid_generators());
        let profile_key = EncKey::derive(&mut s, profile_key_generators());
        Ok(GroupParams { master, id, blob_key, uid, profile_key })
    }

    /// A new group's master key, from 32 random bytes (group creation: not yet).
    #[allow(dead_code)]
    pub fn new_master(randomness: &[u8; 32]) -> [u8; 32] {
        Sho::with(b"Signal_ZKGroup_20200424_Random_GroupSecretParams_Generate", randomness).squeeze(32).try_into().unwrap()
    }

    /// The public parameters (97 bytes) the group server knows the group by.
    pub fn public_params(&self) -> Vec<u8> {
        let mut v = vec![0u8];
        v.extend_from_slice(&self.id);
        v.extend_from_slice(self.uid.public.compress().as_bytes());
        v.extend_from_slice(self.profile_key.public.compress().as_bytes());
        v
    }

    /// A user ID as the group server keeps it (65 bytes; the same ID always gives the same).
    pub fn encrypt_uid(&self, id: &ServiceId) -> Vec<u8> {
        ciphertext_bytes(self.uid.encrypt(id.points()))
    }

    pub fn decrypt_uid(&self, c: &[u8]) -> Res<ServiceId> {
        let e = points_of(c)?;
        let m2 = self.uid.second_point(e)?;
        let uuid = m2.lizard_decode::<sha2_11::Sha256>().ok_or("bad user ID ciphertext")?;
        let m1 = self.uid.a1.invert() * e[0];
        for pni in [false, true] {
            let id = ServiceId { uuid, pni };
            if id.m1() == m1 {
                return Ok(id);
            }
        }
        Err("bad user ID ciphertext".into())
    }

    #[cfg(test)]
    pub fn encrypt_profile_key(&self, pk: &[u8; 32], aci: &[u8; 16]) -> Vec<u8> {
        ciphertext_bytes(self.profile_key.encrypt(profile_key_points(pk, aci)))
    }

    /// A member's profile key (they are bound to their ACI).
    pub fn decrypt_profile_key(&self, c: &[u8], aci: &[u8; 16]) -> Res<[u8; 32]> {
        let e = points_of(c)?;
        let m4 = self.profile_key.second_point(e)?;
        let target = self.profile_key.a1.invert() * e[0];
        // The encoding cleared three bits of the key; the inverse map gives candidates
        // without them: the one whose M3 matches is the key.
        for cand in m4.map_to_curve_inverse().into_iter().take(8) {
            let Some(base) = Option::<[u8; 32]>::from(cand) else { continue };
            for j in 0..8u8 {
                let mut pk = base;
                if j & 4 != 0 {
                    pk[0] |= 0x01;
                }
                if j & 2 != 0 {
                    pk[31] |= 0x80;
                }
                if j & 1 != 0 {
                    pk[31] |= 0x40;
                }
                if profile_key_m3(&pk, aci) == target {
                    return Ok(pk);
                }
            }
        }
        Err("bad profile key ciphertext".into())
    }

    /// A group attribute blob encrypted for the group server: AES-256-GCM-SIV with a nonce
    /// derived from `randomness`; inside, the 4-byte padding length, the value, the padding.
    pub fn encrypt_blob(&self, randomness: &[u8; 32], plain: &[u8], padding: u32) -> Vec<u8> {
        use aes_gcm_siv::aead::Aead;
        let mut padded = padding.to_be_bytes().to_vec();
        padded.extend_from_slice(plain);
        padded.resize(4 + plain.len() + padding as usize, 0);
        let nonce: [u8; 12] = Sho::with(b"Signal_ZKGroup_20200424_Random_GroupSecretParams_EncryptBlob", randomness).squeeze(12).try_into().unwrap();
        let cipher = <aes_gcm_siv::Aes256GcmSiv as aes_gcm_siv::KeyInit>::new_from_slice(&self.blob_key).expect("32-byte key");
        let mut out = cipher.encrypt((&nonce).into(), &padded[..]).expect("AES-GCM-SIV");
        out.extend_from_slice(&nonce);
        out.push(0);
        out
    }

    pub fn decrypt_blob(&self, data: &[u8]) -> Res<Vec<u8>> {
        super::zk::decrypt_blob(&self.blob_key, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uid_and_profile_key_round_trip() {
        let g = GroupParams::derive(&[7u8; 32]).unwrap();
        assert_eq!(g.id, super::super::zk::group_keys(&[7u8; 32]).0);
        let aci = ServiceId::parse("4fb4b4b8-5d0b-4c2d-9c1e-0a6b1c9b7d11").unwrap();
        let pni = ServiceId::parse("PNI:4fb4b4b8-5d0b-4c2d-9c1e-0a6b1c9b7d11").unwrap();
        let c = g.encrypt_uid(&aci);
        assert_eq!(c.len(), 65);
        assert_eq!(c, g.encrypt_uid(&aci));
        assert_eq!(g.decrypt_uid(&c).unwrap(), aci);
        assert_eq!(g.decrypt_uid(&g.encrypt_uid(&pni)).unwrap(), pni);
        assert_ne!(g.encrypt_uid(&aci), g.encrypt_uid(&pni));
        for pk in [[0xffu8; 32], [0u8; 32], [0x41u8; 32]] {
            let c = g.encrypt_profile_key(&pk, &aci.uuid);
            assert_eq!(g.decrypt_profile_key(&c, &aci.uuid).unwrap(), pk);
        }
        let b = g.encrypt_blob(&[3; 32], b"title", 5);
        assert_eq!(g.decrypt_blob(&b).unwrap(), b"title");
        assert_eq!(aci.text(), "4fb4b4b8-5d0b-4c2d-9c1e-0a6b1c9b7d11");
    }

    /// Typed IDs that aren't plain hex are refused, not a panic.
    #[test]
    fn non_ascii_ids_are_refused() {
        assert_eq!(uuid_bytes(&"é".repeat(16)), None);
        assert_eq!(uuid_bytes("4fb4b4b8-5d0b-4c2d-9c1e-0a6b1c9b7d1é"), None);
        assert!(ServiceId::parse(&"é".repeat(16)).is_none());
    }
}
