//! Lab: which bytes the x-dtls-auth signature of messenger.com covers (tries candidates).
use base64::Engine as _;
use omnicore::msgr::thrift::{Struct, Value};
use wacore::libsignal::protocol::PublicKey;
fn main() {
    let auth = std::env::args().nth(1).unwrap();
    let fp = std::env::args().nth(2).unwrap(); // "10:06:...:C6"
    let b = base64::engine::general_purpose::STANDARD.decode(auth).unwrap();
    let (s, _) = Struct::decode(&b).unwrap();
    let inner = s.sub(2).unwrap().clone();
    let key = PublicKey::deserialize(inner.bytes(3)).unwrap();
    let sig = s.bytes(3).to_vec();
    let raw: Vec<u8> = fp.split(':').map(|h| u8::from_str_radix(h, 16).unwrap()).collect();
    let inner_t = inner.encode();
    let outer_wo_sig = Struct::new().set(1, s.get(1).unwrap().clone()).set(2, Value::Struct(inner.clone())).encode();
    let mut c: Vec<(&str, Vec<u8>)> = vec![
        ("hex", fp.as_bytes().to_vec()),
        ("hex lower", fp.to_lowercase().into_bytes()),
        ("sha-256 hex", format!("sha-256 {fp}").into_bytes()),
        ("raw", raw.clone()),
        ("inner", inner_t.clone()),
        ("outer", outer_wo_sig.clone()),
    ];
    for (n, a) in [("inner", &inner_t), ("outer", &outer_wo_sig)] {
        c.push((Box::leak(format!("{n}+raw").into_boxed_str()), [a.as_slice(), &raw].concat()));
        c.push((Box::leak(format!("raw+{n}").into_boxed_str()), [raw.as_slice(), a].concat()));
        c.push((Box::leak(format!("{n}+hex").into_boxed_str()), [a.as_slice(), fp.as_bytes()].concat()));
        c.push((Box::leak(format!("hex+{n}").into_boxed_str()), [fp.as_bytes(), a.as_slice()].concat()));
    }
    // With the WASM's context string, in front or behind, with each piece and pair.
    let ctx = b"dtls_authentication_context".to_vec();
    let pieces: Vec<(&str, Vec<u8>)> = vec![
        ("raw", raw.clone()), ("hex", fp.as_bytes().to_vec()), ("hexl", fp.to_lowercase().into_bytes()),
        ("hexnc", fp.replace(':', "").into_bytes()), ("hexncl", fp.replace(':', "").to_lowercase().into_bytes()),
        ("algo+hex", format!("sha-256{fp}").into_bytes()), ("algo sp hex", format!("sha-256 {fp}").into_bytes()),
        ("algo+raw", [b"sha-256".as_slice(), &raw].concat()), ("inner", inner_t.clone()), ("outer", outer_wo_sig.clone()),
        ("key", inner.bytes(3).to_vec()), ("key32", inner.bytes(3)[1..].to_vec()),
    ];
    let mut extra: Vec<(String, Vec<u8>)> = vec![];
    for (n1, p1) in &pieces {
        extra.push((format!("ctx+{n1}"), [ctx.as_slice(), p1].concat()));
        extra.push((format!("{n1}+ctx"), [p1.as_slice(), &ctx].concat()));
        for (n2, p2) in &pieces {
            if n1 != n2 {
                extra.push((format!("ctx+{n1}+{n2}"), [ctx.as_slice(), p1, p2].concat()));
                extra.push((format!("{n1}+{n2}"), [p1.as_slice(), p2].concat()));
            }
        }
    }
    for (n, m) in &extra {
        if key.verify_signature(m, &sig) {
            println!("MATCH {n}");
        }
    }
    for (n, m) in c {
        println!("{n}: {}", key.verify_signature(&m, &sig));
    }
}
