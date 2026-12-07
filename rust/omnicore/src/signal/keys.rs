//! Our pre-keys: made, kept (store.rs) and uploaded the way Signal's key server takes them
//! ({ keyId, publicKey, signature } in base64; signatures are XEdDSA by the identity key over
//! the serialized public key, 0x05 ‖ X25519 or 0x08 ‖ Kyber-1024).

use serde_json::{Value, json};
use wacore::libsignal::protocol::PrivateKey;

use super::crypto::{self, Res};
use super::net::Conn;
use super::store::{Ident, Kind, Store, b64};

/// One-time pre-keys uploaded at a time, and the count below which more are uploaded.
pub const BATCH: u32 = 100;
pub const LOW: u64 = 20;

/// A signed EC pre-key, kept, as the server takes it.
pub fn signed_prekey(store: &Store, ident: Ident, identity: &PrivateKey, id: u32) -> Res<Value> {
    let kp = crypto::new_keypair();
    let public = kp.public_key.serialize();
    let sig = crypto::sign(identity, &public)?;
    store.put_prekey(ident, Kind::Signed, id, kp.private_key.serialize(), false)?;
    Ok(json!({ "keyId": id, "publicKey": b64(&public), "signature": b64(&sig) }))
}

/// A Kyber pre-key (the last-resort one stays usable after use), kept, as the server takes it.
pub fn kyber_prekey(store: &Store, ident: Ident, identity: &PrivateKey, id: u32, last_resort: bool) -> Res<Value> {
    let k = crypto::kyber_generate();
    let sig = crypto::sign(identity, &k.public)?;
    store.put_prekey(ident, Kind::Kyber, id, &k.secret, last_resort)?;
    Ok(json!({ "keyId": id, "publicKey": b64(&k.public), "signature": b64(&sig) }))
}

/// A batch of one-time EC and Kyber pre-keys, kept, as PUT /v2/keys takes them.
pub fn one_time_batch(store: &Store, ident: Ident, identity: &PrivateKey) -> Res<Value> {
    let (ec0, ky0) = (store.next_id(ident, Kind::Ec), store.next_id(ident, Kind::Kyber));
    let mut ec = Vec::new();
    let mut ky = Vec::new();
    for i in 0..BATCH {
        let id = (ec0 + i - 1) % 0xFF_FFFF + 1;
        let kp = crypto::new_keypair();
        store.put_prekey(ident, Kind::Ec, id, kp.private_key.serialize(), false)?;
        ec.push(json!({ "keyId": id, "publicKey": b64(&kp.public_key.serialize()) }));
        let kid = (ky0 + i - 1) % 0xFF_FFFF + 1;
        ky.push(kyber_prekey(store, ident, identity, kid, false)?);
    }
    store.set_next_id(ident, Kind::Ec, ec0 + BATCH)?;
    store.set_next_id(ident, Kind::Kyber, ky0 + BATCH)?;
    Ok(json!({ "preKeys": ec, "pqPreKeys": ky }))
}

/// Tops up the server's one-time pre-keys of an identity when it holds few.
pub async fn refill(conn: &Conn, store: &Store, ident: Ident, identity: &PrivateKey) -> Res<bool> {
    let path = format!("/v2/keys?identity={}", ident.as_str());
    let counts = conn.request("GET", &path, None, &[]).await?.check("pre-key count")?.json();
    let (ec, pq) = (counts["count"].as_u64().unwrap_or(0), counts["pqCount"].as_u64().unwrap_or(0));
    if ec >= LOW && pq >= LOW {
        return Ok(false);
    }
    let body = one_time_batch(store, ident, identity)?;
    conn.request("PUT", &path, Some(&body), &[]).await?.check("pre-key upload")?;
    log::info!("signal: uploaded {BATCH} {} pre-keys (server had {ec} EC, {pq} Kyber)", ident.as_str());
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::store::unb64;

    #[test]
    fn uploaded_keys_are_signed_and_kept() {
        let store = Store::memory();
        let id = crypto::new_keypair();
        let spk = signed_prekey(&store, Ident::Aci, &id.private_key, 1).unwrap();
        let pk = unb64(spk["publicKey"].as_str().unwrap());
        assert_eq!(pk.len(), 33);
        assert!(id.public_key.verify_signature(&pk, &unb64(spk["signature"].as_str().unwrap())));
        let ky = kyber_prekey(&store, Ident::Aci, &id.private_key, 1, true).unwrap();
        let kpk = unb64(ky["publicKey"].as_str().unwrap());
        assert_eq!(kpk[0], crypto::KYBER1024);
        assert!(id.public_key.verify_signature(&kpk, &unb64(ky["signature"].as_str().unwrap())));
        assert!(store.prekey(Ident::Aci, Kind::Kyber, 1).unwrap().1);
        let priv_spk = crypto::private_key(&store.prekey(Ident::Aci, Kind::Signed, 1).unwrap().0).unwrap();
        assert_eq!(priv_spk.public_key().unwrap().serialize().to_vec(), pk);
    }
}
