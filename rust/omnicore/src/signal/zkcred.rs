//! The anonymous credentials of Signal's group server, from the client's side: Mosaik's own
//! code, written from the scheme's description (Chase–Perrin–Zaverucha, "The Signal Private
//! Group System and Anonymous Credentials Supporting Efficient Verifiable Encryption", and
//! the later keyed-verification credentials it builds on) and the observed wire formats.
//!
//! - The server's public parameters (ServerPublic): its credential key (C_W, I) and its
//!   endorsement key, cut out of the 673-byte blob Signal's apps carry.
//! - The daily auth credential (AuthCredential): an algebraic MAC (t, U, V) over the account's
//!   ACI and PNI (each a pair of points, zkgroup.rs) and the day it is valid on, checked with
//!   its issuance proof; then shown to the group server without revealing who we are, as the
//!   group's encryptions of the two IDs and a proof that they are what the credential is about.
//! - Group send endorsements: one blinded point per member, combined into the 16-byte token
//!   that lets a sender reach the members' devices without saying who it is.
//!
//! All proofs go through poksho.rs (Schnorr-style, made non-interactive with the sponge).

use std::collections::HashMap;

use super::crypto::Res;
use super::poksho::Statement;
use super::zk::{Sho, ShoSha256};
use super::zkgroup::{GroupParams, Point, Scalar, ServiceId, point, scalar};

const SECONDS_PER_DAY: u64 = 86_400;
const AUTH_LABEL: &[u8] = b"20240222_Signal_AuthCredentialZkc";
const UID_KEY: &str = "Signal_ZKGroup_20230419_UidEncryption";
/// Hidden attribute slots of a credential, the public one included.
const SLOTS: usize = 7;

/// The fixed generators of the credential system.
pub struct System {
    pub g_w: Point,
    pub g_wprime: Point,
    pub g_x0: Point,
    pub g_x1: Point,
    pub g_v: Point,
    /// Unused by the auth credential; generated in its place so the next ones come out right.
    #[allow(dead_code)]
    pub g_z: Point,
    pub g_y: [Point; SLOTS],
}

pub fn system() -> &'static System {
    static S: std::sync::OnceLock<System> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let mut s = ShoSha256::new(b"Signal_ZKCredential_ConstantSystemParams_generate_20230410");
        let g_w = s.point();
        let g_wprime = s.point();
        let g_x0 = s.point();
        let g_x1 = s.point();
        let g_v = s.point();
        let g_z = s.point();
        let g_y = [(); SLOTS].map(|_| s.point());
        System { g_w, g_wprime, g_x0, g_x1, g_v, g_z, g_y }
    })
}

/// What a group-server client needs of the server's public parameters.
#[derive(Clone)]
pub struct ServerPublic {
    pub c_w: Point,
    /// I for 2..=7 attribute points.
    pub i: [Point; SLOTS - 1],
    /// The root key group send endorsements are derived from.
    pub endorsement: Point,
}

/// Signal's production group-server parameters (public; the same in every Signal app).
const PRODUCTION: &str = "AMhf5ywVwITZMsff/eCyudZx9JDmkkkbV6PInzG4p8x3VqVJSFiMvnvlEKWuRob/1eaIetR31IYeAbm0NdOuHH8Qi+Rexi1wLlpzIo1gstHWBfZzy1+qHRV5A4TqPp15YzBPm0WSggW6PbSn+F4lf57VCnHF7p8SvzAA2ZZJPYJURt8X7bbg+H3i+PEjH9DXItNEqs2sNcug37xZQDLm7X36nOoGPs54XsEGzPdEV+itQNGUFEjY6X9Uv+Acuks7NpyGvCoKxGwgKgE5XyJ+nNKlyHHOLb6N1NuHyBrZrgtY/JYJHRooo5CEqYKBqdFnmbTVGEkCvJKxLnjwKWf+fEPoWeQFj5ObDjcKMZf2Jm2Ae69x+ikU5gBXsRmoF94GXTLfN0/vLt98KDPnxwAQL9j5V1jGOY8jQl6MLxEs56cwXN0dqCnImzVH3TZT1cJ8SW1BRX6qIVxEzjsSGx3yxF3suAilPMqGRp4ffyopjMD1JXiKR2RwLKzizUe5e8XyGOy9fplzhw3jVzTRyUZTRSZKkMLWcQ/gv0E4aONNqs4P+NameAZYOD12qRkxosQQP5uux6B2nRyZ7sAV54DgFyLiRcq1FvwKw2EPQdk4HDoePrO/RNUbyNddnM/mMgj4FW65xCoT1LmjrIjsv/Ggdlx46ueczhMgtBunx1/w8k8V+l8LVZ8gAT6wkU5J+DPQalQguMg12Jzug3q4TbdHiGCmD9EunCwOmsLuLJkz6EcSYXtrlDEnAM+hicw7iergYLLlMXpfTdGxJCWJmP4zqUFeTTmsmhsjGBt7NiEB/9pFFEB3pSbf4iiUukw63Eo8Aqnf4iwob6X1QviCWuc8t0LUlT9vALgh/f2DPVOOmR0RW6bgRvc7DSF20V/omg+YBw==";

impl ServerPublic {
    /// From the serialized parameters: a reserved byte, seven older keys (no longer used: six
    /// of two points, one of one), the credential key (C_W and six I), the endorsement key.
    pub fn parse(b: &[u8]) -> Res<ServerPublic> {
        const START: usize = 1 + 64 * 2 + 32 + 64 * 4;
        if b.len() != START + 32 * 8 || b[0] != 0 {
            return Err("bad group server parameters".into());
        }
        let p = |k: usize| point(&b[START + 32 * k..START + 32 * (k + 1)]);
        let mut i = [Point::default(); SLOTS - 1];
        for (k, x) in i.iter_mut().enumerate() {
            *x = p(1 + k)?;
        }
        Ok(ServerPublic { c_w: p(0)?, i, endorsement: p(7)? })
    }

    pub fn production() -> &'static ServerPublic {
        static P: std::sync::OnceLock<ServerPublic> = std::sync::OnceLock::new();
        P.get_or_init(|| ServerPublic::parse(&super::store::unb64(PRODUCTION)).expect("production group parameters"))
    }

    fn i_for(&self, points: usize) -> Point {
        self.i[points - 2]
    }
}

/// A keyed-verification MAC on some points.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Mac {
    pub t: Scalar,
    pub u: Point,
    pub v: Point,
}

/// A little-endian cursor over the server's serialized structures.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Res<&'a [u8]> {
        if self.0.len() < n {
            return Err("group credential cut short".into());
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn byte(&mut self) -> Res<u8> {
        Ok(self.take(1)?[0])
    }
    fn u64(&mut self) -> Res<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn point(&mut self) -> Res<Point> {
        point(self.take(32)?)
    }
    fn scalar(&mut self) -> Res<Scalar> {
        scalar(self.take(32)?)
    }
    /// A length-prefixed byte string.
    fn vec(&mut self) -> Res<&'a [u8]> {
        let n = self.u64()? as usize;
        self.take(n)
    }
    fn done(&self) -> Res<()> {
        if self.0.is_empty() { Ok(()) } else { Err("group credential: trailing bytes".into()) }
    }
}

fn put_vec(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u64).to_le_bytes());
    out.extend_from_slice(b);
}

/// The point that stands for a credential's public attributes (the day, for auth).
fn public_point(label: &[u8], attrs: &[&[u8]]) -> Point {
    let mut s = Sho::new(label);
    for a in attrs {
        s.absorb_and_ratchet(a);
    }
    s.point()
}

const Y: [&str; SLOTS] = ["y0", "y1", "y2", "y3", "y4", "y5", "y6"];
const GY: [&str; SLOTS] = ["G_y0", "G_y1", "G_y2", "G_y3", "G_y4", "G_y5", "G_y6"];
const M: [&str; SLOTS] = ["M0", "M1", "M2", "M3", "M4", "M5", "M6"];

/// The issuance proof's statement: the MAC was made with the key behind (C_W, I).
fn issuance_statement(n: usize) -> Statement {
    let mut st = Statement::new();
    st.add("C_W", &[("w", "G_w"), ("wprime", "G_wprime")]);
    let mut gv: Vec<(&str, &str)> = vec![("x0", "G_x0"), ("x1", "G_x1")];
    gv.extend((0..n).map(|k| (Y[k], GY[k])));
    st.add("G_V-I", &gv);
    let mut v: Vec<(&str, &str)> = vec![("w", "G_w"), ("x0", "U"), ("x1", "tU")];
    v.extend((0..n).map(|k| (Y[k], M[k])));
    st.add("V", &v);
    st
}

fn issuance_points(key: &ServerPublic, mac: &Mac, attrs: &[Point]) -> HashMap<String, Point> {
    let s = system();
    let mut p: HashMap<String, Point> = HashMap::new();
    p.insert("C_W".into(), key.c_w);
    p.insert("G_w".into(), s.g_w);
    p.insert("G_wprime".into(), s.g_wprime);
    p.insert("G_V-I".into(), s.g_v - key.i_for(attrs.len()));
    p.insert("G_x0".into(), s.g_x0);
    p.insert("G_x1".into(), s.g_x1);
    for (k, a) in attrs.iter().enumerate() {
        p.insert(GY[k].into(), s.g_y[k]);
        p.insert(M[k].into(), *a);
    }
    p.insert("V".into(), mac.v);
    p.insert("U".into(), mac.u);
    p.insert("tU".into(), mac.t * mac.u);
    p
}

/// The account's auth credential for one day.
#[derive(Clone, Debug, PartialEq)]
pub struct AuthCredential {
    pub mac: Mac,
    pub aci: ServiceId,
    pub pni: ServiceId,
    /// The day it is valid on (seconds, a multiple of 86400).
    pub redemption: u64,
}

fn auth_points(aci: &ServiceId, pni: &ServiceId, redemption: u64) -> Vec<Point> {
    let [a1, a2] = aci.points();
    let [p1, p2] = pni.points();
    vec![public_point(AUTH_LABEL, &[&redemption.to_be_bytes()]), a1, a2, p1, p2]
}

impl AuthCredential {
    /// From the server's answer for one day (GET /v1/certificate/auth/group), checked.
    pub fn receive(response: &[u8], aci: ServiceId, pni: ServiceId, redemption: u64, key: &ServerPublic) -> Res<AuthCredential> {
        if redemption % SECONDS_PER_DAY != 0 {
            return Err("group credential: not a day".into());
        }
        let mut r = Reader(response);
        if r.byte()? != 3 {
            return Err("group credential: unknown version".into());
        }
        let mac = Mac { t: r.scalar()?, u: r.point()?, v: r.point()? };
        let proof = r.vec()?;
        r.done()?;
        let attrs = auth_points(&aci, &pni, redemption);
        if !issuance_statement(attrs.len()).verify(proof, &issuance_points(key, &mac, &attrs), b"") {
            return Err("group credential: the server's proof doesn't hold".into());
        }
        Ok(AuthCredential { mac, aci, pni, redemption })
    }

    /// What we keep of it.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = vec![1u8];
        v.extend_from_slice(self.mac.t.as_bytes());
        v.extend_from_slice(self.mac.u.compress().as_bytes());
        v.extend_from_slice(self.mac.v.compress().as_bytes());
        v.extend_from_slice(&self.aci.uuid);
        v.extend_from_slice(&self.pni.uuid);
        v.extend_from_slice(&self.redemption.to_le_bytes());
        v
    }

    pub fn from_bytes(b: &[u8]) -> Res<AuthCredential> {
        let mut r = Reader(b);
        if r.byte()? != 1 {
            return Err("stored group credential: unknown version".into());
        }
        let mac = Mac { t: r.scalar()?, u: r.point()?, v: r.point()? };
        let aci = ServiceId::aci(r.take(16)?.try_into().unwrap());
        let pni = ServiceId { uuid: r.take(16)?.try_into().unwrap(), pni: true };
        let redemption = r.u64()?;
        r.done()?;
        Ok(AuthCredential { mac, aci, pni, redemption })
    }

    /// The presentation the group server takes as our proof of membership (in the
    /// "Authorization: Basic hex(group public params):hex(presentation)" header).
    pub fn present(&self, key: &ServerPublic, group: &GroupParams, randomness: &[u8; 32]) -> Res<Vec<u8>> {
        let s = system();
        let mac = &self.mac;
        let mut attrs = auth_points(&self.aci, &self.pni, self.redemption);
        // The public attribute is the server's to add back: its slot stays empty here.
        attrs[0] = Point::default();
        let mut sho = Sho::new(b"Signal_ZKCredential_Presentation_20230410");
        sho.absorb_and_ratchet(randomness);
        let z = sho.scalar();
        let c_y: Vec<Point> = attrs.iter().enumerate().map(|(k, m)| z * s.g_y[k] + m).collect();
        let c_x0 = z * s.g_x0 + mac.u;
        let c_v = z * s.g_v + mac.v;
        let c_x1 = z * s.g_x1 + mac.t * mac.u;
        let i = key.i_for(attrs.len());
        let k = &group.uid;

        let st = presentation_statement();
        let mut sc: HashMap<String, Scalar> = HashMap::new();
        sc.insert("z".into(), z);
        sc.insert("t".into(), mac.t);
        sc.insert("z0".into(), -z * mac.t);
        sc.insert(format!("a1_{UID_KEY}"), k.a1);
        sc.insert(format!("a2_{UID_KEY}"), k.a2);
        sc.insert(format!("z1_{UID_KEY}"), -z * k.a1);
        let mut p = presentation_common_points(i, c_x0, c_x1, c_y[0], k.public, k.g);
        p.insert("Z".into(), z * i);
        let mut ciphertexts = vec![];
        for first in [1usize, 3] {
            let e1 = k.a1 * attrs[first];
            let e2 = k.a2 * e1 + attrs[first + 1];
            add_attribute_points(&mut p, first, c_y[first], c_y[first + 1], e1, e2);
            ciphertexts.push([e1, e2]);
        }
        let nonce: [u8; 32] = sho.squeeze(32).try_into().unwrap();
        let proof = st.prove(&sc, &p, b"", &nonce)?;

        let mut out = vec![3u8];
        for q in [c_x0, c_x1, c_v] {
            out.extend_from_slice(q.compress().as_bytes());
        }
        out.extend_from_slice(&(c_y.len() as u64).to_le_bytes());
        for q in &c_y {
            out.extend_from_slice(q.compress().as_bytes());
        }
        put_vec(&mut out, &proof);
        for [e1, e2] in ciphertexts {
            out.extend_from_slice(e1.compress().as_bytes());
            out.extend_from_slice(e2.compress().as_bytes());
        }
        out.extend_from_slice(&self.redemption.to_le_bytes());
        Ok(out)
    }
}

/// The presentation proof's statement for two user IDs under the group's key: the
/// commitments hide a valid MAC, and the ciphertexts encrypt the attributes it covers.
fn presentation_statement() -> Statement {
    let a1 = format!("a1_{UID_KEY}");
    let a2 = format!("a2_{UID_KEY}");
    let z1 = format!("z1_{UID_KEY}");
    let mut st = Statement::new();
    st.add("Z", &[("z", "I")]);
    st.add("C_x1", &[("t", "C_x0"), ("z0", "G_x0"), ("z", "G_x1")]);
    st.add("0", &[(&z1, "I"), (&a1, "Z")]);
    st.add(&format!("A_{UID_KEY}"), &[(&a1, &format!("G_a1_{UID_KEY}")), (&a2, &format!("G_a2_{UID_KEY}"))]);
    for first in [1usize, 3] {
        let second = first + 1;
        st.add(&format!("E_A{first}"), &[(&a1, &format!("C_y{first}")), (&z1, &format!("G_y{first}"))]);
        st.add(&format!("C_y{second}-E_A{second}"), &[("z", &format!("G_y{second}")), (&a2, &format!("-E_A{first}"))]);
    }
    st.add("C_y0", &[("z", "G_y0")]);
    st
}

fn presentation_common_points(i: Point, c_x0: Point, c_x1: Point, c_y0: Point, a: Point, g: [Point; 2]) -> HashMap<String, Point> {
    let s = system();
    let mut p: HashMap<String, Point> = HashMap::new();
    p.insert("I".into(), i);
    p.insert("C_x0".into(), c_x0);
    p.insert("C_x1".into(), c_x1);
    p.insert("G_x0".into(), s.g_x0);
    p.insert("G_x1".into(), s.g_x1);
    p.insert("0".into(), Point::default());
    p.insert(format!("G_a1_{UID_KEY}"), g[0]);
    p.insert(format!("G_a2_{UID_KEY}"), g[1]);
    p.insert(format!("A_{UID_KEY}"), a);
    for k in 0..5 {
        p.insert(GY[k].into(), s.g_y[k]);
    }
    p.insert("C_y0".into(), c_y0);
    p
}

fn add_attribute_points(p: &mut HashMap<String, Point>, first: usize, c_first: Point, c_second: Point, e1: Point, e2: Point) {
    let second = first + 1;
    p.insert(format!("C_y{first}"), c_first);
    p.insert(format!("E_A{first}"), e1);
    p.insert(format!("-E_A{first}"), -e1);
    p.insert(format!("C_y{second}-E_A{second}"), c_second - e2);
}

// ---- Group send endorsements ----

/// The members' endorsements from a group-server answer, and when they expire (seconds).
#[derive(Clone, Debug)]
pub struct Endorsements {
    pub expiration: u64,
    /// One per member, in the order the members were given.
    pub points: Vec<Point>,
}

fn endorsement_tag(expiration: u64) -> Scalar {
    let mut s = Sho::new(b"20240215_Signal_GroupSendEndorsement");
    s.absorb_and_ratchet(&expiration.to_be_bytes());
    s.scalar()
}

/// The server's derived public key for endorsements that expire then.
fn endorsement_key(root: &Point, expiration: u64) -> Point {
    root + Point::mul_base(&endorsement_tag(expiration))
}

/// The order the server signs points in: by the encoding of twice the point.
fn sorted(points: &[Point]) -> Vec<usize> {
    let keys: Vec<[u8; 32]> = points.iter().map(|p| (p + p).compress().to_bytes()).collect();
    let mut order: Vec<usize> = (0..points.len()).collect();
    order.sort_by(|a, b| keys[*a].cmp(&keys[*b]));
    order
}

fn proof_weights(pk: &Point, e: &[Point], r: &[[u8; 32]]) -> Vec<Scalar> {
    let mut s = Sho::new(b"Signal_ZKCredential_Endorsements_EndorsementResponse_ProofWeights_20240207");
    s.absorb(pk.compress().as_bytes());
    for x in e {
        s.absorb((x + x).compress().as_bytes());
    }
    for x in r {
        s.absorb(x);
    }
    s.ratchet();
    let bytes = s.squeeze((e.len().saturating_sub(1)) * 16);
    bytes
        .chunks(16)
        .map(|c| {
            let mut b = [0u8; 32];
            b[..16].copy_from_slice(c);
            b[15] &= 0x7f;
            Scalar::from_bytes_mod_order(b)
        })
        .collect()
}

fn endorsement_statement() -> Statement {
    let mut st = Statement::new();
    st.add("weighted_sum(R)", &[("sk_prime", "weighted_sum(E)")]);
    st.add("G", &[("sk_prime", "PK_prime")]);
    st
}

fn weighted(points: &[Point], w: &[Scalar]) -> Point {
    let mut acc = points[0];
    for (p, k) in points[1..].iter().zip(w) {
        acc += k * p;
    }
    acc
}

impl Endorsements {
    /// Checks the server's endorsements of the group's members (their service IDs, in the
    /// order of the group's member list) at `now` (seconds).
    pub fn receive(response: &[u8], members: &[ServiceId], now: u64, group: &GroupParams, key: &ServerPublic) -> Res<Endorsements> {
        let mut r = Reader(response);
        if r.byte()? != 0 {
            return Err("group endorsements: unknown version".into());
        }
        let n = r.u64()? as usize;
        if n != members.len() {
            return Err("group endorsements: not one per member".into());
        }
        let mut compressed = vec![];
        for _ in 0..n {
            compressed.push(<[u8; 32]>::try_from(r.take(32)?).unwrap());
        }
        let proof = r.vec()?.to_vec();
        let expiration = r.u64()?;
        r.done()?;
        if expiration % SECONDS_PER_DAY != 0 || expiration < now + 2 * 3600 || expiration > now + 7 * SECONDS_PER_DAY {
            return Err("group endorsements: expired or out of range".into());
        }
        if n == 0 {
            return Ok(Endorsements { expiration, points: vec![] });
        }
        let pk = endorsement_key(&key.endorsement, expiration);
        let blinded: Vec<Point> = members.iter().map(|m| group.uid.a1 * m.m1()).collect();
        let order = sorted(&blinded);
        let e: Vec<Point> = order.iter().map(|k| blinded[*k]).collect();
        let w = proof_weights(&pk, &e, &compressed);
        let rp: Vec<Point> = compressed.iter().map(|c| point(c).unwrap_or_default()).collect();
        let mut p: HashMap<String, Point> = HashMap::new();
        p.insert("weighted_sum(E)".into(), weighted(&e, &w));
        p.insert("weighted_sum(R)".into(), weighted(&rp, &w));
        p.insert("PK_prime".into(), pk);
        if !endorsement_statement().verify(&proof, &p, b"") {
            return Err("group endorsements: the server's proof doesn't hold".into());
        }
        let mut points = vec![Point::default(); n];
        for (sorted_at, member) in order.iter().enumerate() {
            points[*member] = rp[sorted_at];
        }
        Ok(Endorsements { expiration, points })
    }

    /// The Group-Send-Token for these members (indexes into the member list): the sum of
    /// their endorsements, unblinded, hashed; with the expiration (33 bytes in all).
    pub fn token(&self, members: &[usize], group: &GroupParams) -> Vec<u8> {
        let sum: Point = members.iter().filter_map(|k| self.points.get(*k)).sum();
        let unblinded = group.uid.a1.invert() * sum;
        let raw = sha2::Digest::finalize(<sha2::Sha256 as sha2::Digest>::new_with_prefix(unblinded.compress().as_bytes()));
        let mut out = vec![0u8];
        put_vec(&mut out, &raw[..16]);
        out.extend_from_slice(&self.expiration.to_le_bytes());
        out
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = self.expiration.to_le_bytes().to_vec();
        for p in &self.points {
            v.extend_from_slice(p.compress().as_bytes());
        }
        v
    }

    pub fn from_bytes(b: &[u8]) -> Res<Endorsements> {
        if b.len() < 8 || (b.len() - 8) % 32 != 0 {
            return Err("stored endorsements: bad length".into());
        }
        let expiration = u64::from_le_bytes(b[..8].try_into().unwrap());
        let points = b[8..].chunks(32).map(point).collect::<Res<Vec<_>>>()?;
        Ok(Endorsements { expiration, points })
    }
}

/// The server's side, for tests: keys, issuance and verification as the group server does
/// them, so that what the client makes can be checked end to end.
#[cfg(test)]
pub mod server {
    use super::*;

    pub struct CredentialKey {
        pub w: Scalar,
        pub wprime: Scalar,
        pub x0: Scalar,
        pub x1: Scalar,
        pub y: [Scalar; SLOTS],
    }

    impl CredentialKey {
        pub fn generate(randomness: &[u8; 32]) -> CredentialKey {
            let mut s = Sho::new(b"Signal_ZKCredential_CredentialPrivateKey_generate_20230410");
            s.absorb_and_ratchet(randomness);
            let w = s.scalar();
            let wprime = s.scalar();
            let x0 = s.scalar();
            let x1 = s.scalar();
            let y = [(); SLOTS].map(|_| s.scalar());
            CredentialKey { w, wprime, x0, x1, y }
        }

        pub fn big_w(&self) -> Point {
            self.w * system().g_w
        }

        pub fn public(&self, endorsement: Point) -> ServerPublic {
            let s = system();
            let c_w = self.big_w() + self.wprime * s.g_wprime;
            let mut partial = s.g_v - self.x0 * s.g_x0 - self.x1 * s.g_x1;
            let mut i = [Point::default(); SLOTS - 1];
            for (k, x) in i.iter_mut().enumerate() {
                partial -= self.y[k + 1] * s.g_y[k + 1];
                *x = partial - self.y[0] * s.g_y[0];
            }
            ServerPublic { c_w, i, endorsement }
        }

        /// The issuance response for an account and day.
        pub fn issue_auth(&self, aci: &ServiceId, pni: &ServiceId, redemption: u64, randomness: &[u8; 32]) -> Vec<u8> {
            let attrs = auth_points(aci, pni, redemption);
            let mut sho = Sho::new(b"Signal_ZKCredential_Issuance_20230410");
            sho.absorb_and_ratchet(randomness);
            let t = sho.scalar();
            let u = sho.point();
            let mut v = self.big_w() + (self.x0 + self.x1 * t) * u;
            for (k, m) in attrs.iter().enumerate() {
                v += self.y[k] * m;
            }
            let mac = Mac { t, u, v };
            let mut sc: HashMap<String, Scalar> = HashMap::new();
            for (n, x) in [("w", self.w), ("wprime", self.wprime), ("x0", self.x0), ("x1", self.x1)] {
                sc.insert(n.into(), x);
            }
            for k in 0..attrs.len() {
                sc.insert(Y[k].into(), self.y[k]);
            }
            let key = self.public(Point::default());
            let nonce: [u8; 32] = sho.squeeze(32).try_into().unwrap();
            let proof = issuance_statement(attrs.len()).prove(&sc, &issuance_points(&key, &mac, &attrs), b"", &nonce).unwrap();
            let mut out = vec![3u8];
            out.extend_from_slice(t.as_bytes());
            out.extend_from_slice(u.compress().as_bytes());
            out.extend_from_slice(v.compress().as_bytes());
            put_vec(&mut out, &proof);
            out
        }

        /// Checks a presentation as the group server does (`group_public`: the 97 bytes).
        pub fn verify_auth(&self, presentation: &[u8], group_public: &[u8]) -> bool {
            let s = system();
            let check = || -> Res<bool> {
                let mut r = Reader(presentation);
                if r.byte()? != 3 {
                    return Ok(false);
                }
                let (c_x0, c_x1, c_v) = (r.point()?, r.point()?, r.point()?);
                let n = r.u64()? as usize;
                if n != 5 {
                    return Ok(false);
                }
                let c_y = (0..n).map(|_| r.point()).collect::<Res<Vec<_>>>()?;
                let proof = r.vec()?.to_vec();
                let ct = [[r.point()?, r.point()?], [r.point()?, r.point()?]];
                let redemption = r.u64()?;
                r.done()?;
                let public = public_point(AUTH_LABEL, &[&redemption.to_be_bytes()]);
                let mut z = c_v - self.big_w() - self.x0 * c_x0 - self.x1 * c_x1;
                for (k, c) in c_y.iter().enumerate() {
                    z -= self.y[k] * c;
                }
                z -= self.y[0] * public;
                let key = self.public(Point::default());
                let a = point(&group_public[33..65])?;
                let mut p = presentation_common_points(key.i_for(5), c_x0, c_x1, c_y[0], a, super::super::zkgroup::uid_generators());
                for (first, [e1, e2]) in [1usize, 3].into_iter().zip(ct) {
                    add_attribute_points(&mut p, first, c_y[first], c_y[first + 1], e1, e2);
                }
                p.insert("Z".into(), z);
                let _ = s;
                Ok(presentation_statement().verify(&proof, &p, b""))
            };
            check().unwrap_or(false)
        }
    }

    pub fn endorsement_root(randomness: &[u8; 32]) -> Scalar {
        let mut s = Sho::new(b"Signal_ZKCredential_Endorsements_ServerRootKeyPair_generate_20240207");
        s.absorb_and_ratchet(randomness);
        s.scalar()
    }

    /// The endorsements of a group's members (their encrypted IDs, 65 bytes each).
    pub fn issue_endorsements(root: &Scalar, expiration: u64, member_ciphertexts: &[Vec<u8>], randomness: &[u8; 32]) -> Vec<u8> {
        let sk = (root + endorsement_tag(expiration)).invert();
        let pk = endorsement_key(&Point::mul_base(root), expiration);
        let points: Vec<Point> = member_ciphertexts.iter().map(|c| point(&c[1..33]).unwrap()).collect();
        let order = sorted(&points);
        let e: Vec<Point> = order.iter().map(|k| points[*k]).collect();
        let r: Vec<[u8; 32]> = e.iter().map(|x| (sk * x).compress().to_bytes()).collect();
        let w = proof_weights(&pk, &e, &r);
        let sum_e = weighted(&e, &w);
        let mut p: HashMap<String, Point> = HashMap::new();
        p.insert("weighted_sum(E)".into(), sum_e);
        p.insert("weighted_sum(R)".into(), sk * sum_e);
        p.insert("PK_prime".into(), pk);
        let mut sc = HashMap::new();
        sc.insert("sk_prime".to_string(), sk);
        let proof = endorsement_statement().prove(&sc, &p, b"", randomness).unwrap();
        let mut out = vec![0u8];
        out.extend_from_slice(&(r.len() as u64).to_le_bytes());
        for x in &r {
            out.extend_from_slice(x);
        }
        put_vec(&mut out, &proof);
        out.extend_from_slice(&expiration.to_le_bytes());
        out
    }

    /// The server's check of a Group-Send-Token for these recipients.
    pub fn verify_token(root: &Scalar, token: &[u8], recipients: &[ServiceId], now: u64) -> bool {
        if token.len() != 33 || token[0] != 0 || u64::from_le_bytes(token[1..9].try_into().unwrap()) != 16 {
            return false;
        }
        let expiration = u64::from_le_bytes(token[25..33].try_into().unwrap());
        if now > expiration {
            return false;
        }
        let sk = (root + endorsement_tag(expiration)).invert();
        let sum: Point = recipients.iter().map(|m| m.m1()).sum();
        let raw = sha2::Digest::finalize(<sha2::Sha256 as sha2::Digest>::new_with_prefix((sk * sum).compress().as_bytes()));
        raw[..16] == token[9..25]
    }
}

#[cfg(test)]
mod tests {
    use super::server::*;
    use super::*;

    fn seq(start: u8) -> [u8; 32] {
        std::array::from_fn(|k| start.wrapping_add(k as u8))
    }

    #[test]
    fn production_parameters_parse() {
        let p = ServerPublic::production();
        assert_ne!(p.c_w, Point::default());
        assert_ne!(p.endorsement, Point::default());
    }

    #[test]
    fn auth_credential_issue_receive_present_verify() {
        let key = CredentialKey::generate(&seq(0));
        let public = key.public(Point::default());
        let aci = ServiceId::aci(std::array::from_fn(|k| k as u8));
        let pni = ServiceId { uuid: std::array::from_fn(|k| 100 + k as u8), pni: true };
        let day = 123_456 * SECONDS_PER_DAY;
        let response = key.issue_auth(&aci, &pni, day, &seq(200));
        let cred = AuthCredential::receive(&response, aci, pni, day, &public).unwrap();
        assert_eq!(AuthCredential::from_bytes(&cred.to_bytes()).unwrap(), cred);
        // A credential for someone else, or another day, isn't accepted.
        assert!(AuthCredential::receive(&response, pni, aci, day, &public).is_err());
        assert!(AuthCredential::receive(&response, aci, pni, day + SECONDS_PER_DAY, &public).is_err());
        let group = GroupParams::derive(&seq(100)).unwrap();
        let p = cred.present(&public, &group, &seq(3)).unwrap();
        assert_eq!(p.len(), 633);
        assert!(key.verify_auth(&p, &group.public_params()));
        // The ciphertexts in it are the group's encryptions of the two IDs.
        assert_eq!(&p[497..561], &group.encrypt_uid(&aci)[1..]);
        assert_eq!(&p[561..625], &group.encrypt_uid(&pni)[1..]);
        // Shown for another group, it doesn't hold.
        let other = GroupParams::derive(&seq(7)).unwrap();
        assert!(!key.verify_auth(&p, &other.public_params()));
        let mut bad = p.clone();
        bad[100] ^= 1;
        assert!(!key.verify_auth(&bad, &group.public_params()));
    }

    /// The presentation made for the reference implementation's own test inputs (server key from
    /// 0..32, ACI 0..16, PNI 100..116, day 123456, group master key 100..132, randomness
    /// 200..232 then 3..35) is byte for byte the one it publishes: its SHA-256 is checked.
    #[test]
    fn auth_presentation_matches_reference() {
        use sha2::Digest;
        let key = CredentialKey::generate(&seq(0));
        let public = key.public(Point::default());
        let aci = ServiceId::aci(std::array::from_fn(|k| k as u8));
        let pni = ServiceId { uuid: std::array::from_fn(|k| 100 + k as u8), pni: true };
        let day = 123_456 * SECONDS_PER_DAY;
        let cred = AuthCredential::receive(&key.issue_auth(&aci, &pni, day, &seq(200)), aci, pni, day, &public).unwrap();
        let group = GroupParams::derive(&seq(100)).unwrap();
        let p = cred.present(&public, &group, &seq(3)).unwrap();
        let got: String = sha2::Sha256::digest(&p).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(got, "0c252d32db642d850842713aeea69dfed160b971e004391902beabf70fda368d");
    }

    #[test]
    fn endorsements_and_token() {
        let root = endorsement_root(&seq(0));
        let key = ServerPublic { c_w: Point::default(), i: [Point::default(); SLOTS - 1], endorsement: Point::mul_base(&root) };
        let group = GroupParams::derive(&seq(100)).unwrap();
        let members: Vec<ServiceId> = (0..5u8).map(|k| ServiceId::aci([k * 3 + 1; 16])).collect();
        let cts: Vec<Vec<u8>> = members.iter().map(|m| group.encrypt_uid(m)).collect();
        let now = 1_700_000_000u64;
        let expiration = (now / SECONDS_PER_DAY + 2) * SECONDS_PER_DAY;
        let response = issue_endorsements(&root, expiration, &cts, &seq(9));
        let e = Endorsements::receive(&response, &members, now, &group, &key).unwrap();
        assert_eq!(e.points.len(), 5);
        let e = Endorsements::from_bytes(&e.to_bytes()).unwrap();
        // Everyone but member 2.
        let to = [0usize, 1, 3, 4];
        let token = e.token(&to, &group);
        assert_eq!(token.len(), 33);
        let recipients: Vec<ServiceId> = to.iter().map(|k| members[*k]).collect();
        assert!(verify_token(&root, &token, &recipients, now));
        assert!(!verify_token(&root, &token, &members, now));
        assert!(!verify_token(&root, &token, &recipients, expiration + 1));
        // Members given in another order: each still gets their own endorsement.
        let mut swapped = members.clone();
        swapped.swap(0, 1);
        let e2 = Endorsements::receive(&response, &swapped, now, &group, &key).unwrap();
        assert_eq!(e2.points[0], e.points[1]);
        assert!(Endorsements::receive(&response, &members[..4], now, &group, &key).is_err());
        assert!(Endorsements::receive(&response, &members, expiration, &group, &key).is_err());
    }
}
