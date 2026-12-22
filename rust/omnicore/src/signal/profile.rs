//! Profiles: a person's name and picture, encrypted with their profile key (which their
//! messages carry). GET /v1/profile/{aci}/{profile key version} gives the encrypted name and
//! the picture's CDN path; both open with the profile key (AES-256-GCM).

use serde_json::json;

use super::content::uuid_bytes;
use super::crypto::Res;
use super::store::{b64, unb64};
use super::{Signal, zk};

/// How often one person's profile is fetched at most.
const REFETCH_MS: i64 = 12 * 3600 * 1000;

impl Signal {
    /// A person's profile key, from one of their messages: kept, and their profile read when new.
    pub(super) fn learn_profile_key(&self, aci: &str, key: &[u8]) {
        if key.len() != 32 {
            return;
        }
        let mut c = self.store.contact(aci);
        if c.is_null() {
            c = json!({});
        }
        if c["pk"].as_str() == Some(b64(key).as_str()) {
            return;
        }
        c["pk"] = json!(b64(key));
        c["pf"] = json!(0);
        self.store.set_contact(aci, &c);
        self.want_profile(aci);
    }

    /// A profile key from a group's state: taken only when none is known for the person. The
    /// group server keeps the key a member last gave the group, which can be older than the one
    /// their own messages carry, and the older key no longer opens their profile.
    pub(super) fn learn_profile_key_if_missing(&self, aci: &str, key: &[u8]) {
        if self.store.contact(aci)["pk"].as_str().is_some_and(|k| !k.is_empty()) {
            return;
        }
        self.learn_profile_key(aci, key);
    }

    /// Reads a person's profile in the background (when their profile key is known).
    pub(super) fn want_profile(&self, aci: &str) {
        let c = self.store.contact(aci);
        if c["pk"].as_str().is_none_or(str::is_empty) || crate::inbox::now_ms() - c["pf"].as_i64().unwrap_or(0) < REFETCH_MS {
            return;
        }
        let me = self.clone();
        let aci = aci.to_string();
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                if let Err(e) = me.fetch_profile(&aci).await {
                    log::info!("signal profile: {e}");
                }
            });
        }
    }

    pub(super) async fn fetch_profile(&self, aci: &str) -> Res<()> {
        let mut c = self.store.contact(aci);
        let key = unb64(c["pk"].as_str().unwrap_or_default());
        if key.len() != 32 {
            return Ok(());
        }
        let conn = self.lock().conn.clone().ok_or("not connected")?;
        c["pf"] = json!(crate::inbox::now_ms());
        self.store.set_contact(aci, &c);
        let version = zk::profile_key_version(&key, &uuid_bytes(aci));
        let r = conn.request("GET", &format!("/v1/profile/{aci}/{version}"), None, &[]).await?.check("profile")?.json();
        // Only the profile's own fields are written, over the contact as it is by then: the
        // address book or a block may have changed it during the requests.
        let mut got = serde_json::Map::new();
        if let Some(name) = r["name"].as_str().filter(|n| !n.is_empty()) {
            let n = zk::profile_name(&zk::decrypt_profile_field(&key, &unb64(name))?);
            if !n.is_empty() {
                got.insert("profile".into(), json!(n));
            }
        }
        if let Some(path) = r["avatar"].as_str().filter(|p| !p.is_empty())
            && c["avatar_path"].as_str() != Some(path) {
                match self.download_avatar(&key, path).await {
                    Ok(img) => {
                        if let Ok((uri, _)) = self.inbox.save_media("", &img, "image/jpeg", "avatar.jpg") {
                            got.insert("avatar".into(), json!(uri));
                            got.insert("avatar_path".into(), json!(path));
                        }
                    }
                    Err(e) => log::info!("signal avatar: {e}"),
                }
            }
        let mut c = self.store.contact(aci);
        if unb64(c["pk"].as_str().unwrap_or_default()) != key {
            return Ok(()); // another profile key since: read again with it
        }
        for (k, v) in got {
            c[k] = v;
        }
        self.store.set_contact(aci, &c);
        if self.me().as_deref() == Some(aci)
            && let Some(mut a) = self.store.account()
            && let Some(n) = c["profile"].as_str() {
                a.name = n.to_string();
                self.store.set_account(&a);
                self.changed();
            }
        self.person_changed(aci);
        Ok(())
    }

    async fn download_avatar(&self, key: &[u8], path: &str) -> Res<Vec<u8>> {
        use aes_gcm::aead::Aead;
        let resp = super::net::shared_http().get(format!("https://cdn.signal.org/{path}")).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        let data = resp.bytes().await.map_err(|e| e.to_string())?;
        if data.len() < 12 + 16 {
            return Err("picture cut short".into());
        }
        let cipher = <aes_gcm::Aes256Gcm as aes_gcm::KeyInit>::new_from_slice(key).map_err(|_| "bad profile key")?;
        let nonce: [u8; 12] = data[..12].try_into().unwrap();
        cipher.decrypt((&nonce).into(), &data[12..]).map_err(|_| "picture: bad ciphertext".to_string())
    }
}
