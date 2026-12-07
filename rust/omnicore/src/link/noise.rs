//! The paired devices' secure channel: Noise handshakes, the 6-digit check code, and the
//! encrypted pipe's framing.
//!
//! - Pairing: `Noise_XKpsk3_25519_ChaChaPoly_SHA256`. The phone (initiator) knows the PC's
//!   one-time X25519 key from the QR code and sends its own long-term key; the pre-shared key
//!   is derived from the QR's one-time code, so nobody without the QR gets through.
//! - Later connections: `Noise_KK_25519_ChaChaPoly_SHA256`, both long-term keys known.
//! - The check code (`sas`): six digits from the pairing's handshake hash and both devices'
//!   long-term keys. The hash covers both one-time keys, the PC's QR key and the phone's key: a
//!   device in the middle, or another device that used the same QR code, ends up with another
//!   code. The phone's "yes" (`confirm_proof`) is bound to that code.
//!
//! Noise messages hold at most 65,535 bytes: a longer message goes in fragments, each one's
//! plaintext starting with a byte that says whether more follow.

use sha2::{Digest, Sha256};
use snow::{Builder, HandshakeState, TransportState};

pub const PAIR: &str = "Noise_XKpsk3_25519_ChaChaPoly_SHA256";
pub const RECONNECT: &str = "Noise_KK_25519_ChaChaPoly_SHA256";
/// The largest Noise message.
pub const MAX_MSG: usize = 65535;
/// Plaintext per fragment: the message less the tag (16) and the "more" byte.
const CHUNK: usize = MAX_MSG - 16 - 1;
/// The largest message put back together (a photo or a voice note fits).
const MAX_WHOLE: usize = 64 << 20;

pub type Error = String;

fn e(x: impl std::fmt::Display) -> Error {
    x.to_string()
}

#[derive(Clone)]
pub struct Keypair {
    pub private: [u8; 32],
    pub public: [u8; 32],
}

impl Keypair {
    pub fn generate() -> Keypair {
        let mut k = Builder::new(PAIR.parse().expect("noise params")).generate_keypair().expect("keypair");
        let mut kp = Keypair { private: [0; 32], public: [0; 32] };
        kp.private.copy_from_slice(&k.private);
        kp.public.copy_from_slice(&k.public);
        zeroize::Zeroize::zeroize(&mut k.private);
        kp
    }

    pub fn from_private(private: [u8; 32]) -> Keypair {
        let public = x25519_dalek_public(&private);
        Keypair { private, public }
    }
}

/// The private key does not stay behind in freed memory.
impl Drop for Keypair {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.private);
    }
}

/// The public key of an X25519 private key (clamped scalar times the base point).
fn x25519_dalek_public(private: &[u8; 32]) -> [u8; 32] {
    let mut s = *private;
    s[0] &= 248;
    s[31] &= 127;
    s[31] |= 64;
    let public = curve25519_dalek::MontgomeryPoint::mul_base_clamped(s).to_bytes();
    zeroize::Zeroize::zeroize(&mut s);
    public
}

/// The pre-shared key of a pairing, from the QR code's one-time code.
fn psk_of(code: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"mosaik pairing psk v1");
    h.update(code);
    h.finalize().into()
}

/// A handshake in progress.
pub struct Handshake {
    hs: HandshakeState,
}

impl Handshake {
    /// The phone's side of a pairing: its long-term key, the PC's one-time key and code (QR).
    pub fn pair_initiator(mine: &Keypair, pc_key: &[u8; 32], code: &[u8]) -> Result<Self, Error> {
        let psk = psk_of(code);
        let hs = Builder::new(PAIR.parse().map_err(e)?)
            .local_private_key(&mine.private)
            .map_err(e)?
            .remote_public_key(pc_key)
            .map_err(e)?
            .psk(3, &psk)
            .map_err(e)?
            .build_initiator()
            .map_err(e)?;
        Ok(Handshake { hs })
    }

    /// The PC's side of a pairing: the one-time key and code it showed in the QR code.
    pub fn pair_responder(one_time: &Keypair, code: &[u8]) -> Result<Self, Error> {
        let psk = psk_of(code);
        let hs = Builder::new(PAIR.parse().map_err(e)?)
            .local_private_key(&one_time.private)
            .map_err(e)?
            .psk(3, &psk)
            .map_err(e)?
            .build_responder()
            .map_err(e)?;
        Ok(Handshake { hs })
    }

    /// A later connection between two paired devices (the phone starts it).
    pub fn reconnect(mine: &Keypair, peer: &[u8; 32], initiator: bool) -> Result<Self, Error> {
        let b = Builder::new(RECONNECT.parse().map_err(e)?)
            .local_private_key(&mine.private)
            .map_err(e)?
            .remote_public_key(peer)
            .map_err(e)?;
        let hs = if initiator { b.build_initiator() } else { b.build_responder() }.map_err(e)?;
        Ok(Handshake { hs })
    }

    pub fn write(&mut self, payload: &[u8]) -> Result<Vec<u8>, Error> {
        let mut buf = vec![0u8; MAX_MSG];
        let n = self.hs.write_message(payload, &mut buf).map_err(e)?;
        buf.truncate(n);
        Ok(buf)
    }

    pub fn read(&mut self, msg: &[u8]) -> Result<Vec<u8>, Error> {
        let mut buf = vec![0u8; MAX_MSG];
        let n = self.hs.read_message(msg, &mut buf).map_err(|_| "the other device's key or code does not match".to_string())?;
        buf.truncate(n);
        Ok(buf)
    }

    #[cfg(test)]
    pub fn is_finished(&self) -> bool {
        self.hs.is_handshake_finished()
    }

    pub fn finish(self) -> Result<Channel, Error> {
        let hash = self.hs.get_handshake_hash().to_vec();
        let remote = self.hs.get_remote_static().map(|k| k.to_vec()).unwrap_or_default();
        let t = self.hs.into_transport_mode().map_err(e)?;
        Ok(Channel { t, hash, remote_static: remote, partial: Vec::new() })
    }
}

/// An open channel: seals messages into Noise messages and opens them.
pub struct Channel {
    t: TransportState,
    /// The handshake's hash, the same on both sides (the check code comes from it).
    pub hash: Vec<u8>,
    /// The other device's long-term key, as the handshake proved it.
    pub remote_static: Vec<u8>,
    partial: Vec<u8>,
}

impl Channel {
    /// One message as Noise messages (one per 64 KB fragment), in order.
    pub fn seal(&mut self, data: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
        let mut out = Vec::new();
        let mut chunks = data.chunks(CHUNK).peekable();
        if data.is_empty() {
            out.push(self.seal_one(&[0])?);
        }
        while let Some(c) = chunks.next() {
            let mut p = Vec::with_capacity(c.len() + 1);
            p.push(u8::from(chunks.peek().is_some()));
            p.extend_from_slice(c);
            out.push(self.seal_one(&p)?);
        }
        Ok(out)
    }

    fn seal_one(&mut self, plain: &[u8]) -> Result<Vec<u8>, Error> {
        let mut buf = vec![0u8; plain.len() + 16];
        let n = self.t.write_message(plain, &mut buf).map_err(e)?;
        buf.truncate(n);
        Ok(buf)
    }

    /// Opens one Noise message: the whole message once its last fragment is in.
    pub fn open(&mut self, msg: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        if msg.len() < 17 {
            return Err("message too short".into());
        }
        let mut buf = vec![0u8; msg.len()];
        let n = self.t.read_message(msg, &mut buf).map_err(|_| "a message failed to decrypt".to_string())?;
        // Every fragment starts with its "more" byte (msg.len() >= 17 already gives one).
        let Some((&more, body)) = buf[..n].split_first() else { return Err("empty message".into()) };
        if self.partial.len() + body.len() > MAX_WHOLE {
            self.partial.clear();
            return Err("message too long".into());
        }
        self.partial.extend_from_slice(body);
        Ok(if more == 0 { Some(std::mem::take(&mut self.partial)) } else { None })
    }
}

/// The check code both screens show: six digits ("123 456") from the pairing's handshake hash
/// and the long-term keys of the phone and of the PC.
pub fn sas(hash: &[u8], phone_key: &[u8], pc_key: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(b"mosaik pairing sas v2");
    for part in [hash, phone_key, pc_key] {
        h.update((part.len() as u32).to_be_bytes());
        h.update(part);
    }
    let d: [u8; 32] = h.finalize().into();
    let n = u64::from_be_bytes([d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]) % 1_000_000;
    format!("{:03} {:03}", n / 1000, n % 1000)
}

/// What the phone sends with its "yes": proof that it confirmed this very handshake and code,
/// and the relay room both will use from then on.
pub fn confirm_proof(hash: &[u8], code: &str, room: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"mosaik pairing confirm v2");
    for part in [hash, code.as_bytes(), room.as_bytes()] {
        h.update((part.len() as u32).to_be_bytes());
        h.update(part);
    }
    h.finalize().iter().map(|x| format!("{x:02x}")).collect()
}

/// Compares two strings in a time that doesn't depend on where they differ.
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(code_phone: &[u8], code_pc: &[u8]) -> Result<(Channel, Channel), Error> {
        let phone = Keypair::generate();
        let one_time = Keypair::generate();
        let mut i = Handshake::pair_initiator(&phone, &one_time.public, code_phone)?;
        let mut r = Handshake::pair_responder(&one_time, code_pc)?;
        let m1 = i.write(b"")?;
        r.read(&m1)?;
        let m2 = r.write(b"")?;
        i.read(&m2)?;
        let m3 = i.write(b"hello")?;
        assert_eq!(r.read(&m3)?, b"hello");
        assert!(i.is_finished() && r.is_finished());
        let (ci, cr) = (i.finish()?, r.finish()?);
        assert_eq!(cr.remote_static, phone.public.to_vec(), "the PC learns the phone's long-term key");
        Ok((ci, cr))
    }

    #[test]
    fn pairing_gives_the_same_code_on_both_screens() {
        let (a, b) = pair(b"0123456789abcdef", b"0123456789abcdef").unwrap();
        assert_eq!(a.hash, b.hash);
        let (phone, pc) = ([1u8; 32], [2u8; 32]);
        let code = sas(&a.hash, &phone, &pc);
        assert_eq!(code, sas(&b.hash, &phone, &pc));
        assert_eq!(code.len(), 7);
        assert!(code.chars().enumerate().all(|(i, c)| if i == 3 { c == ' ' } else { c.is_ascii_digit() }), "{code}");
    }

    #[test]
    fn the_code_changes_with_any_key_or_handshake() {
        let (a, _) = pair(b"0123456789abcdef", b"0123456789abcdef").unwrap();
        let (other, _) = pair(b"0123456789abcdef", b"0123456789abcdef").unwrap();
        let (phone, pc, swapped) = ([1u8; 32], [2u8; 32], [3u8; 32]);
        let code = sas(&a.hash, &phone, &pc);
        // Another phone key, another PC key, the keys the other way round, another handshake
        // (a device in the middle, or another device using the same QR code).
        for c in [sas(&a.hash, &swapped, &pc), sas(&a.hash, &phone, &swapped), sas(&a.hash, &pc, &phone), sas(&other.hash, &phone, &pc)] {
            assert_ne!(c, code);
        }
    }

    #[test]
    fn the_confirmation_is_bound_to_the_handshake_code_and_room() {
        let (a, b) = pair(b"0123456789abcdef", b"0123456789abcdef").unwrap();
        let (other, _) = pair(b"0123456789abcdef", b"0123456789abcdef").unwrap();
        let room = "ab".repeat(16);
        let p = confirm_proof(&a.hash, "123 456", &room);
        assert!(same(&p, &confirm_proof(&b.hash, "123 456", &room)));
        assert!(!same(&p, &confirm_proof(&a.hash, "123 457", &room)));
        assert!(!same(&p, &confirm_proof(&a.hash, "123 456", &"cd".repeat(16))));
        assert!(!same(&p, &confirm_proof(&other.hash, "123 456", &room)));
        assert!(!same(&p, ""));
    }

    #[test]
    fn a_wrong_one_time_code_fails() {
        assert!(pair(b"0123456789abcdef", b"0123456789abcdeX").is_err());
    }

    #[test]
    fn a_wrong_pc_key_fails() {
        let phone = Keypair::generate();
        let one_time = Keypair::generate();
        let other = Keypair::generate();
        let mut i = Handshake::pair_initiator(&phone, &other.public, b"code").unwrap();
        let mut r = Handshake::pair_responder(&one_time, b"code").unwrap();
        let m1 = i.write(b"").unwrap();
        // The responder cannot read a message made for another key.
        assert!(r.read(&m1).is_err() || {
            let m2 = r.write(b"").unwrap();
            i.read(&m2).is_err()
        });
    }

    #[test]
    fn reconnect_and_long_messages_in_fragments() {
        let (p, c) = (Keypair::generate(), Keypair::generate());
        let mut i = Handshake::reconnect(&p, &c.public, true).unwrap();
        let mut r = Handshake::reconnect(&c, &p.public, false).unwrap();
        r.read(&i.write(b"").unwrap()).unwrap();
        i.read(&r.write(b"").unwrap()).unwrap();
        let (mut a, mut b) = (i.finish().unwrap(), r.finish().unwrap());
        let big: Vec<u8> = (0..200_000u32).map(|x| x as u8).collect();
        let mut got = None;
        for m in a.seal(&big).unwrap() {
            assert!(m.len() <= MAX_MSG);
            got = b.open(&m).unwrap();
        }
        assert_eq!(got.unwrap(), big);
        let empty = a.seal(b"").unwrap();
        assert_eq!(b.open(&empty[0]).unwrap().unwrap(), b"");
        // A replayed message no longer opens (nonces move on).
        assert!(b.open(&empty[0]).is_err());
    }

    #[test]
    fn reconnect_with_an_unknown_key_fails() {
        let (p, c, x) = (Keypair::generate(), Keypair::generate(), Keypair::generate());
        let mut i = Handshake::reconnect(&x, &c.public, true).unwrap();
        let mut r = Handshake::reconnect(&c, &p.public, false).unwrap();
        assert!(r.read(&i.write(b"").unwrap()).is_err());
    }

    #[test]
    fn public_key_matches_snow() {
        let k = Keypair::generate();
        assert_eq!(Keypair::from_private(k.private).public, k.public);
    }
}
