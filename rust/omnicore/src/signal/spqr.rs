//! Signal's sparse post-quantum ratchet (SPQR, signal.org/blog/spqr), as far as this device
//! takes part in it. Every Signal session today runs it next to the Double Ratchet: each
//! message carries a small SPQR header (field 5 of SignalMessage) and its message keys are
//! derived with an extra key from SPQR's own chain. Signal's clients require it (a message
//! without the header is refused), so this device speaks it.
//!
//! What it does: the epoch-0 chain, which both sides derive from the PQXDH secret, gives one
//! key per message and direction; our headers say "version 1, epoch 1, message n, nothing
//! more". It doesn't start the ML-KEM exchanges that move a session to the next epoch (it
//! never sends key or ciphertext chunks, and ignores the peer's), so sessions stay in epoch 1:
//! the peer keeps waiting for our part, which the protocol allows. Such sessions keep the
//! PQXDH start and the Double Ratchet, without the later post-quantum refreshes.
//!
//! Header: version byte 1 ‖ epoch (LEB128) ‖ message index (LEB128) ‖ message type (0 = no
//! payload; other types carry a chunk index and 32 bytes). Chain: HKDF-SHA256 with a zero salt,
//! "Signal PQ Ratchet V1 Chain  Start" over the PQXDH SPQR key gives 96 bytes (next root,
//! initiator→responder key, responder→initiator key); each step takes HKDF with a zero salt over
//! the direction key, info = counter (big-endian u32) ‖ "Signal PQ Ratchet V1 Chain Next", into
//! (next direction key, message key).

use serde::{Deserialize, Serialize};

use super::crypto::{self, Res};
use super::store::{b64, unb64};

const START: &[u8] = b"Signal PQ Ratchet V1 Chain  Start";
const NEXT: &[u8] = b"Signal PQ Ratchet V1 Chain Next";
const VERSION: u8 = 1;
const EPOCH: u64 = 1;
/// Keys kept for messages that may still arrive, and how far ahead one may jump.
const MAX_SKIPPED: usize = 2000;
const MAX_JUMP: u32 = 25_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pq {
    send_key: String,
    send_ctr: u32,
    recv_key: String,
    recv_ctr: u32,
    #[serde(default)]
    skipped: Vec<(u32, String)>,
}

fn step(key: &[u8], ctr: u32) -> ([u8; 32], [u8; 32]) {
    let info = [&ctr.to_be_bytes()[..], NEXT].concat();
    let k = crypto::hkdf(Some(&[0u8; 32]), key, &info, 64);
    (k[..32].try_into().unwrap(), k[32..].try_into().unwrap())
}

fn varint(mut v: u64, out: &mut Vec<u8>) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7F) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn read_varint(b: &[u8], at: &mut usize) -> Res<u64> {
    let mut v = 0u64;
    for shift in (0..70).step_by(7) {
        let byte = *b.get(*at).ok_or("post-quantum header cut short")?;
        *at += 1;
        v |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err("bad post-quantum header".into())
}

impl Pq {
    /// The state after PQXDH: `auth` is the third 32 bytes of the PQXDH output; `initiator`
    /// is true on the side that sent the PreKeySignalMessage.
    pub fn new(auth: &[u8], initiator: bool) -> Pq {
        let k = crypto::hkdf(Some(&[0u8; 32]), auth, START, 96);
        let (a2b, b2a) = (&k[32..64], &k[64..96]);
        let (send, recv) = if initiator { (a2b, b2a) } else { (b2a, a2b) };
        Pq { send_key: b64(send), send_ctr: 0, recv_key: b64(recv), recv_ctr: 0, skipped: vec![] }
    }

    /// The header of our next message and the key it adds to that message's keys.
    pub fn send(&mut self) -> (Vec<u8>, [u8; 32]) {
        self.send_ctr += 1;
        let (next, key) = step(&unb64(&self.send_key), self.send_ctr);
        self.send_key = b64(&next);
        let mut msg = vec![VERSION];
        varint(EPOCH, &mut msg);
        varint(u64::from(self.send_ctr), &mut msg);
        msg.push(0);
        (msg, key)
    }

    /// The key of a received message, from its header.
    pub fn recv(&mut self, header: &[u8]) -> Res<[u8; 32]> {
        if header.is_empty() {
            return Err("message without the post-quantum ratchet".into());
        }
        if header[0] != VERSION {
            return Err(format!("post-quantum ratchet version {}", header[0]));
        }
        let mut at = 1;
        let epoch = read_varint(header, &mut at)?;
        let index = u32::try_from(read_varint(header, &mut at)?).map_err(|_| "bad post-quantum index")?;
        if epoch != EPOCH {
            return Err(format!("post-quantum epoch {epoch} (this device stays in epoch 1)"));
        }
        if index == 0 {
            return Err("bad post-quantum index".into());
        }
        if index <= self.recv_ctr {
            let pos = self.skipped.iter().position(|(i, _)| *i == index).ok_or("post-quantum key already used")?;
            let (_, k) = self.skipped.remove(pos);
            return unb64(&k).try_into().map_err(|_| "bad stored key".into());
        }
        if index - self.recv_ctr > MAX_JUMP {
            return Err("post-quantum index too far ahead".into());
        }
        let mut key = unb64(&self.recv_key);
        loop {
            self.recv_ctr += 1;
            let (next, k) = step(&key, self.recv_ctr);
            key = next.to_vec();
            if self.recv_ctr == index {
                self.recv_key = b64(&key);
                if self.skipped.len() > MAX_SKIPPED {
                    let drop = self.skipped.len() - MAX_SKIPPED;
                    self.skipped.drain(..drop);
                }
                return Ok(k);
            }
            if index - self.recv_ctr <= MAX_SKIPPED as u32 {
                self.skipped.push((self.recv_ctr, b64(&k)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_sides_agree_in_and_out_of_order() {
        let auth = [7u8; 32];
        let mut a = Pq::new(&auth, true);
        let mut b = Pq::new(&auth, false);
        let (h1, k1) = a.send();
        let (h2, k2) = a.send();
        let (h3, k3) = a.send();
        assert_eq!(h1, vec![1, 1, 1, 0]);
        assert_eq!(b.recv(&h3).unwrap(), k3);
        assert_eq!(b.recv(&h1).unwrap(), k1);
        assert!(b.recv(&h1).is_err());
        assert_eq!(b.recv(&h2).unwrap(), k2);
        let (hb, kb) = b.send();
        assert_eq!(a.recv(&hb).unwrap(), kb);
        assert_ne!(kb, k1);
        // A peer's header with a payload chunk (type 2, index, 32 bytes) reads the same.
        let (_, k4) = a.send();
        let mut h4 = vec![1, 1, 4, 2, 0];
        h4.extend([9u8; 32]);
        assert_eq!(b.recv(&h4).unwrap(), k4);
        assert!(b.recv(&[]).is_err());
        assert!(b.recv(&[1, 2, 5, 0]).is_err());
    }

    #[test]
    fn varints() {
        let mut v = Vec::new();
        varint(300, &mut v);
        assert_eq!(v, vec![0xAC, 0x02]);
        let mut at = 0;
        assert_eq!(read_varint(&v, &mut at).unwrap(), 300);
    }
}
