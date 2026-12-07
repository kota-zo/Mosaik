//! Messages made by Signal's own library (libsignal 0.106, run outside this repository as a
//! test oracle; only its output bytes are kept here), opened by Mosaik's implementation:
//! PQXDH + Double Ratchet + SPQR headers, sealed sender v1 and v2, sender keys.

use serde_json::Value;

use super::session::{self, LocalKeys, Record};
use super::store::{Ident, Kind, Store};
use super::{crypto, sealed, senderkey};

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn vectors() -> Value {
    serde_json::from_str(include_str!("testdata/libsignal-0.106.json")).unwrap()
}

fn bob(v: &Value) -> (Store, wacore::libsignal::protocol::KeyPair) {
    let store = Store::memory();
    let x = |p: &str| unhex(v.pointer(p).unwrap().as_str().unwrap());
    store.put_prekey(Ident::Aci, Kind::Ec, 31, &x("/opk/private"), false).unwrap();
    store.put_prekey(Ident::Aci, Kind::Signed, 7, &x("/spk/private"), false).unwrap();
    store.put_prekey(Ident::Aci, Kind::Kyber, 9, &x("/kyber/secret"), true).unwrap();
    let id = session::identity_keypair(&x("/bob_identity_private")).unwrap();
    assert_eq!(id.public_key.serialize().to_vec(), x("/bob_identity_public"));
    (store, id)
}

#[test]
fn libsignal_messages_open() {
    let v = vectors();
    let (store, id) = bob(&v);
    let keys = LocalKeys { store: &store, ident: Ident::Aci, identity: &id, registration_id: 2222 };
    let mut rec = Record::default();
    // Two PreKeySignalMessages (Alice repeats the pre-key part until Bob answers).
    for (m, want) in [("m1", "first message"), ("m2", "second message")] {
        assert_eq!(v[m]["type"], 3);
        let (plain, used, identity) = session::decrypt_prekey(&mut rec, &keys, &unhex(v[m]["body"].as_str().unwrap())).unwrap();
        assert_eq!(String::from_utf8(plain).unwrap(), want);
        assert_eq!(identity, unhex(v["alice_identity"].as_str().unwrap()));
        if m == "m1" {
            assert_eq!((used.pre_key_id, used.kyber_pre_key_id), (Some(31), Some(9)));
        }
    }
    // Sealed sender v1, around the third message.
    let roots = [crypto::public_key(&unhex(v["trust_root"].as_str().unwrap())).unwrap()];
    let u = sealed::open(&id, &unhex(v["m3"].as_str().unwrap()), &roots, 1_700_000_000_000).unwrap();
    assert_eq!((u.sender.as_str(), u.device, u.kind), ("9d0652a3-dcc3-4d11-975f-74d61598733f", 1, sealed::TYPE_PREKEY));
    let (plain, _, _) = session::decrypt_prekey(&mut rec, &keys, &u.content).unwrap();
    assert_eq!(plain, b"third message, sealed");
    // Not with Signal's production roots: the test certificate isn't theirs.
    assert!(sealed::open(&id, &unhex(v["m3"].as_str().unwrap()), &sealed::trust_roots(), 1_700_000_000_000).is_err());
    // Sealed sender v2 around a sender-key group message.
    let u = sealed::open(&id, &unhex(v["m4"].as_str().unwrap()), &roots, 1_700_000_000_000).unwrap();
    assert_eq!((u.kind, u.group_id.as_slice()), (sealed::TYPE_SENDER_KEY, &b"group-id-bytes"[..]));
    senderkey::process_distribution(&store, &u.sender, u.device, &unhex(v["skdm"].as_str().unwrap())).unwrap();
    assert_eq!(senderkey::decrypt(&store, &u.sender, u.device, &u.content).unwrap(), b"group again");
    assert_eq!(senderkey::decrypt(&store, &u.sender, u.device, &unhex(v["g1"].as_str().unwrap())).unwrap(), b"group hello");

    // Our answer, for the oracle to check (SIGNAL_REPLY=<file> writes it).
    let addrs = session::addresses(("796abedb-ca4e-4f18-8803-1fde5b921f9f", 2), ("9d0652a3-dcc3-4d11-975f-74d61598733f", 1));
    let (t1, r1) = session::encrypt(&mut rec, b"reply from Mosaik", &addrs).unwrap();
    let (t2, r2) = session::encrypt(&mut rec, b"and another", &[]).unwrap();
    assert_eq!((t1, t2), (session::TYPE_CIPHERTEXT, session::TYPE_CIPHERTEXT));
    if let Ok(path) = std::env::var("SIGNAL_REPLY") {
        let h = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        std::fs::write(path, serde_json::json!({ "messages": [h(&r1), h(&r2)] }).to_string()).unwrap();
    }
}

/// Mosaik as the sender (Alice) to Signal's own library as the receiver (Bob): the PQXDH
/// pre-key messages, Bob's answer, a ratcheted message after it, and sealed sender v1.
/// Needs the oracle harness kept outside the repository (a C program linked to libsignal):
/// `SIGNAL_ORACLE=<dir with the harness "h"> cargo test --lib oracle_alice -- --ignored`
#[test]
#[ignore]
fn oracle_alice() {
    use std::collections::HashMap;
    use std::process::Command;
    let dir = std::path::PathBuf::from(std::env::var("SIGNAL_ORACLE").expect("SIGNAL_ORACLE"));
    let work = std::env::temp_dir().join(format!("sg-oracle-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let h = |args: &[&str]| {
        let out = Command::new(dir.join("h")).args(args).current_dir(&work).output().unwrap();
        assert!(out.status.success(), "oracle {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    let read = |path: &std::path::Path| -> HashMap<String, Vec<u8>> {
        std::fs::read_to_string(path).unwrap_or_default().lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), unhex(v))).collect()
    };
    let write = |name: &str, kv: &[(&str, &[u8])]| {
        let h = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        std::fs::write(work.join(name), kv.iter().map(|(k, v)| format!("{k}={}\n", h(v))).collect::<String>()).unwrap();
    };
    let u32of = |b: &[u8]| b.iter().fold(0u32, |a, x| a << 8 | u32::from(*x));
    const BOB: &str = "9d0652a3-dcc3-4d11-975f-74d61598733f";
    const ALICE: &str = "e6b3bbc6-8a2c-47b2-b6b8-1e0e5e6a1e11";

    h(&["bob", "bob.txt", "bob.state"]);
    let b = read(&work.join("bob.txt"));
    let bundle = session::Bundle {
        registration_id: u32of(&b["reg"]),
        device_id: 1,
        identity: b["identity"].clone(),
        pre_key: Some((u32of(&b["opk_id"]), b["opk_pub"].clone())),
        signed_pre_key: (u32of(&b["spk_id"]), b["spk_pub"].clone(), b["spk_sig"].clone()),
        kyber_pre_key: (u32of(&b["kyber_id"]), b["kyber_pub"].clone(), b["kyber_sig"].clone()),
    };
    let alice = crypto::new_keypair();
    let mut rec = Record::default();
    session::start(&mut rec, &alice, 1234, &bundle).unwrap();
    let addrs = session::addresses((ALICE, 2), (BOB, 1));
    let (t1, a1) = session::encrypt(&mut rec, b"hello from Mosaik", &addrs).unwrap();
    let (t2, a2) = session::encrypt(&mut rec, b"second from Mosaik", &addrs).unwrap();
    assert_eq!((t1, t2), (session::TYPE_PREKEY, session::TYPE_PREKEY));
    write("a.txt", &[("a1", &a1), ("a2", &a2)]);
    h(&["bob2", "bob.state", "bob.txt", "a.txt", "b.txt"]);
    let r = read(&work.join("b.txt"));
    assert_eq!(r["a1_plain"], b"hello from Mosaik");
    assert_eq!(r["a2_plain"], b"second from Mosaik");
    // libsignal's own numbering: 2 = SignalMessage (the envelope calls it type 1).
    assert_eq!(u32of(&r["b1_type"]), 2);
    assert_eq!(session::decrypt(&mut rec, &r["b1"]).unwrap(), b"bob answers");
    // After the answer: no more pre-key part, and a new ratchet step.
    let (t3, a3) = session::encrypt(&mut rec, b"third, ratcheted", &addrs).unwrap();
    assert_eq!(t3, session::TYPE_CIPHERTEXT);
    write("a3.txt", &[("a3", &a3)]);
    h(&["bob3", "bob.state", "a3.txt", "c.txt"]);
    assert_eq!(read(&work.join("c.txt"))["a3_plain"], b"third, ratcheted");
    // Sealed sender v1 from Mosaik, opened by libsignal (with a sender certificate the
    // harness made earlier for its own Alice identity, when there is one).
    let mut earlier = read(&dir.join("lalice.txt"));
    if let (Some(cert), Some(private)) = (earlier.remove("sender_cert"), earlier.remove("alice_identity_priv")) {
        let alice = session::identity_keypair(&private).unwrap();
        let bob_id = crypto::public_key(&b["identity"]).unwrap();
        let sealed = sealed::seal_v1(&alice, &bob_id, &cert, sealed::TYPE_MESSAGE, b"inner bytes", 0, &[]).unwrap();
        write("s.txt", &[("sealed", &sealed)]);
        h(&["unseal", "bob.state", "s.txt", "u.txt"]);
        assert_eq!(read(&work.join("u.txt"))["inner"], b"inner bytes");
    }
    let _ = std::fs::remove_dir_all(&work);
}
