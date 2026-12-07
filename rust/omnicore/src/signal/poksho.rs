//! Proofs of knowledge of discrete logarithms over ristretto255, as Signal's group server checks
//! them: a statement is a list of equations "P = s1·Q1 + s2·Q2 + …" between named points and
//! secret scalars; the proof is a Schnorr-style sigma protocol made non-interactive with the
//! HMAC-SHA256 sponge (zk.rs). Written for Mosaik from the protocol's description: the
//! transcript holds the statement's shape (equation, term, scalar and point indexes, in the
//! order names first appear), every point, the commitments and the message; the proof is the
//! challenge then one response per scalar, 32 bytes each.

use std::collections::HashMap;

use super::zk::Sho;
use super::zkgroup::{Point, Scalar, basepoint};

pub struct Statement {
    equations: Vec<(u8, Vec<(u8, u8)>)>,
    scalars: Vec<String>,
    points: Vec<String>,
}

impl Default for Statement {
    fn default() -> Self {
        Self::new()
    }
}

fn index_of(names: &mut Vec<String>, name: &str) -> u8 {
    if let Some(i) = names.iter().position(|n| n == name) {
        return i as u8;
    }
    names.push(name.to_string());
    (names.len() - 1) as u8
}

impl Statement {
    /// A statement whose point 0 is the base point "G".
    pub fn new() -> Self {
        Statement { equations: vec![], scalars: vec![], points: vec!["G".into()] }
    }

    /// `lhs` = Σ scalar·point.
    pub fn add(&mut self, lhs: &str, terms: &[(&str, &str)]) {
        let l = index_of(&mut self.points, lhs);
        let mut t = Vec::with_capacity(terms.len());
        for (s, p) in terms {
            let si = index_of(&mut self.scalars, s);
            let pi = index_of(&mut self.points, p);
            t.push((si, pi));
        }
        self.equations.push((l, t));
    }

    fn shape(&self) -> Vec<u8> {
        let mut v = vec![self.equations.len() as u8];
        for (lhs, terms) in &self.equations {
            v.push(*lhs);
            v.push(terms.len() as u8);
            for (s, p) in terms {
                v.push(*s);
                v.push(*p);
            }
        }
        v
    }

    fn all_points(&self, args: &HashMap<String, Point>) -> Option<Vec<Point>> {
        let mut out = vec![basepoint()];
        for name in &self.points[1..] {
            out.push(*args.get(name)?);
        }
        Some(out)
    }

    /// Each equation's right side with these scalars, minus `challenge`·left side when given.
    fn image(&self, scalars: &[Scalar], points: &[Point], challenge: Option<Scalar>) -> Vec<Point> {
        self.equations
            .iter()
            .map(|(lhs, terms)| {
                let mut acc = Point::default();
                for (s, p) in terms {
                    acc += scalars[*s as usize] * points[*p as usize];
                }
                if let Some(c) = challenge {
                    acc -= c * points[*lhs as usize];
                }
                acc
            })
            .collect()
    }

    fn transcript(&self, points: &[Point]) -> Sho {
        let mut sho = Sho::new(b"POKSHO_Ristretto_SHOHMACSHA256");
        sho.absorb(&self.shape());
        for p in points {
            sho.absorb(p.compress().as_bytes());
        }
        sho.ratchet();
        sho
    }

    fn challenge(mut sho: Sho, commitment: &[Point], message: &[u8]) -> Scalar {
        for p in commitment {
            sho.absorb(p.compress().as_bytes());
        }
        sho.absorb_and_ratchet(message);
        sho.scalar()
    }

    /// The proof, with the secret scalars and the named points (all but "G"); `randomness`
    /// (32 bytes) with the secrets and message makes the nonces.
    pub fn prove(&self, scalar_args: &HashMap<String, Scalar>, point_args: &HashMap<String, Point>, message: &[u8], randomness: &[u8; 32]) -> Result<Vec<u8>, String> {
        let secrets: Vec<Scalar> = self.scalars.iter().map(|n| scalar_args.get(n).copied().ok_or_else(|| format!("proof: no scalar {n}"))).collect::<Result<_, _>>()?;
        let points = self.all_points(point_args).ok_or("proof: a point is missing")?;
        let sho = self.transcript(&points);
        let mut nonce_sho = sho.clone();
        nonce_sho.absorb(randomness);
        for s in &secrets {
            nonce_sho.absorb(s.as_bytes());
        }
        nonce_sho.ratchet();
        nonce_sho.absorb_and_ratchet(message);
        let bytes = nonce_sho.squeeze(secrets.len() * 64);
        let nonces: Vec<Scalar> = bytes.chunks(64).map(|c| Scalar::from_bytes_mod_order_wide(c.try_into().unwrap())).collect();
        let commitment = self.image(&nonces, &points, None);
        let challenge = Self::challenge(sho, &commitment, message);
        let mut out = challenge.as_bytes().to_vec();
        for (n, s) in nonces.iter().zip(&secrets) {
            out.extend_from_slice((n + s * challenge).as_bytes());
        }
        if !self.verify(&out, point_args, message) {
            return Err("proof: the statement doesn't hold".into());
        }
        Ok(out)
    }

    pub fn verify(&self, proof: &[u8], point_args: &HashMap<String, Point>, message: &[u8]) -> bool {
        if proof.len() % 32 != 0 || proof.len() / 32 != self.scalars.len() + 1 {
            return false;
        }
        let mut scalars = vec![];
        for c in proof.chunks(32) {
            match Option::<Scalar>::from(Scalar::from_canonical_bytes(c.try_into().unwrap())) {
                Some(s) => scalars.push(s),
                None => return false,
            }
        }
        let Some(points) = self.all_points(point_args) else { return false };
        let challenge = scalars.remove(0);
        let commitment = self.image(&scalars, &points, Some(challenge));
        Self::challenge(self.transcript(&points), &commitment, message) == challenge
    }
}

/// Named points or scalars for a proof.
#[cfg(test)]
pub fn args<T: Copy>(items: &[(&str, T)]) -> HashMap<String, T> {
    items.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_bytes() {
        let mut s = Statement::new();
        s.add("A", &[("a", "G")]);
        s.add("B", &[("a", "H")]);
        assert_eq!(s.shape(), vec![2, 1, 1, 0, 0, 2, 1, 0, 3]);
        let mut s = Statement::new();
        s.add("A", &[("a", "G"), ("b", "H")]);
        assert_eq!(s.shape(), vec![1, 1, 2, 0, 0, 1, 2]);
    }

    #[test]
    fn prove_and_verify() {
        let a = Scalar::from(7u64);
        let b = Scalar::from(11u64);
        let h = Sho::new(b"test H").point();
        let mut s = Statement::new();
        s.add("A", &[("a", "G"), ("b", "H")]);
        s.add("B", &[("a", "H")]);
        let pts = args(&[("A", a * basepoint() + b * h), ("B", a * h), ("H", h)]);
        let proof = s.prove(&args(&[("a", a), ("b", b)]), &pts, b"msg", &[1; 32]).unwrap();
        assert!(s.verify(&proof, &pts, b"msg"));
        assert!(!s.verify(&proof, &pts, b"other"));
        let wrong = args(&[("A", a * basepoint()), ("B", a * h), ("H", h)]);
        assert!(s.prove(&args(&[("a", a), ("b", b)]), &wrong, b"msg", &[1; 32]).is_err());
    }
}
