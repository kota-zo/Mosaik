//! Signal, as a linked device of the user's account (like Signal Desktop): linked by scanning
//! a QR code with the phone (signal/link.rs), then one chat connection to chat.signal.org
//! (signal/net.rs) that delivers the account's messages, end-to-end encrypted with the Signal
//! protocol (signal/session.rs, signal/sealed.rs). Written for Mosaik from Signal's public
//! documentation and observed behaviour; it uses no code from Signal's own (AGPL) libraries.

pub mod actions;
pub mod attach;
pub mod backup;
pub mod chats;
pub mod content;
pub mod crypto;
pub mod expire;
pub mod extras;
pub mod group_send;
pub mod groups;
pub mod history;
pub mod keys;
pub mod link;
pub mod net;
pub mod profile;
pub mod recv;
pub mod retry;
pub mod sealed;
pub mod send;
pub mod senderkey;
pub mod session;
pub mod spqr;
pub mod storage;
pub mod store;
pub mod sync;
pub mod zk;
pub mod poksho;
pub mod zkgroup;
pub mod zkcred;
#[cfg(test)]
mod interop_tests;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::inbox::Inbox;
use store::{Ident, Store, unb64};

pub const NET: &str = "signal";

/// What the app may offer for Signal chats (a group's chat narrows it by our role in the group,
/// groups.rs: group_caps).
pub fn capabilities() -> serde_json::Value {
    serde_json::json!({
        "mute": true, "mark_unread": true, "delete": true, "send_text": true, "send_media": true,
        "polls": true, "block": true, "message_requests": true, "disappear": true, "view_once": true,
    })
}

/// What a Signal chat offers. One-to-one chats: everything below; a group's chat then gets
/// what our role there allows (`groups.rs`, `group_caps`). Polls go to one-to-one chats only;
/// places go as a map link; no calls.
pub fn room_caps(is_dm: bool) -> serde_json::Value {
    serde_json::json!({
        "mute": true, "mark_unread": true, "delete": true, "block": true, "send_text": is_dm,
        "send_media": is_dm, "send_file": is_dm, "send_voice": is_dm, "send_sticker": is_dm, "location": is_dm,
        "reply": true, "edit": true, "react": true, "unsend": true,
        "disappear": is_dm, "polls": is_dm, "view_once": is_dm,
    })
}


#[derive(Default)]
struct State {
    conn: Option<net::Conn>,
    error: String,
    /// Bumped by every connect/disconnect: an older connection loop sees it and stops.
    generation: u64,
    /// The disappearing-messages loop runs (expire.rs): it outlives connections.
    expiring: bool,
}

/// A link in progress: its events, and a way to stop the wait for them.
struct Linking {
    rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<link::Event>>,
    cancel: tokio::sync::Notify,
    /// The user skips the history transfer.
    skip: Arc<tokio::sync::Notify>,
    /// The phone changed networks: a new provisioning socket.
    renew: Arc<tokio::sync::Notify>,
}

#[derive(Clone)]
pub struct Signal {
    inbox: Arc<Inbox>,
    /// The account's slot (several Signal accounts: see accounts.rs).
    slot: u32,
    store: Arc<Store>,
    state: Arc<Mutex<State>>,
    linking: Arc<Mutex<Option<Arc<Linking>>>>,
    /// Held while a session record is loaded, used and saved: a message sent while one is
    /// received (or two sent at once, typing and text) must not use the same keys.
    sessions: Arc<Mutex<()>>,
    /// Held while the storage service is read or written (chats.rs): one at a time.
    storage_lock: Arc<tokio::sync::Mutex<()>>,
    /// A storage read asked while one runs: one more runs after it (chats.rs).
    storage_queued: Arc<std::sync::atomic::AtomicBool>,
    /// Held through a group send with our sender key: its distribution ID and who has our
    /// key are read and written by one send at a time.
    group_sends: Arc<tokio::sync::Mutex<()>>,
}

impl Signal {
    /// The account in `slot`: its store is "signal.sqlite" for the first one (as before several
    /// accounts), "signal-2.sqlite" for slot 2. The stand-in for chats of an account no longer
    /// here (slot u32::MAX, see accounts.rs) keeps nothing on disk.
    pub fn new(inbox: Arc<Inbox>, dir: &Path, slot: u32) -> Self {
        let store = if slot == u32::MAX { Ok(Store::memory()) } else { Store::open(&dir.join(crate::accounts::slot_file("signal", "sqlite", slot))) };
        let store = store.unwrap_or_else(|e| {
            log::warn!("signal store: {e}");
            Store::memory()
        });
        Self {
            inbox,
            slot,
            store: Arc::new(store),
            state: Arc::default(),
            linking: Arc::default(),
            sessions: Arc::default(),
            storage_lock: Arc::default(),
            storage_queued: Arc::default(),
            group_sends: Arc::default(),
        }
    }

    fn session_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn paired(&self) -> bool {
        self.store.account().is_some()
    }

    /// The account's ACI (its Signal user ID).
    pub fn me(&self) -> Option<String> {
        self.store.account().map(|a| a.aci)
    }

    pub fn my_name(&self) -> String {
        match self.store.account() {
            Some(a) if !a.name.is_empty() => a.name,
            Some(a) if !a.number.is_empty() => a.number,
            _ => "Signal".into(),
        }
    }

    pub fn bridge_state(&self) -> &'static str {
        let s = self.lock();
        if s.conn.as_ref().is_some_and(|c| c.is_open()) {
            "CONNECTED"
        } else if !self.paired() {
            "LOGGED_OUT"
        } else if s.error == UNLINKED {
            // Unlinked from the phone: the reconnection loop stopped, the user logs in again.
            "BAD_CREDENTIALS"
        } else if !s.error.is_empty() {
            "TRANSIENT_DISCONNECT"
        } else {
            "CONNECTING"
        }
    }

    fn changed(&self) {
        self.inbox.emit("bridge_state", "", "", NET, None);
        self.inbox.emit("accounts", "", "", NET, None);
    }

    // ---- Linking ----

    /// Starts a link (stopping one still in progress): QR codes, then the registration, come
    /// out of next_link_event. Once linked, the chat connection starts by itself, and the
    /// phone's message history, when it sends one, is received (history.rs) before Done.
    pub fn start_link(&self, rt: &tokio::runtime::Handle) {
        self.cancel_link();
        let (tx, rx) = mpsc::unbounded_channel();
        let skip = Arc::new(tokio::sync::Notify::new());
        let renew = Arc::new(tokio::sync::Notify::new());
        let l = Linking { rx: tokio::sync::Mutex::new(rx), cancel: tokio::sync::Notify::new(), skip: skip.clone(), renew: renew.clone() };
        *self.linking.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(l));
        let (store, me, handle) = (self.store.clone(), self.clone(), rt.clone());
        rt.spawn(async move {
            let Some(key) = link::run(store, tx.clone(), renew).await else { return };
            if !me.paired() {
                log::warn!("signal: registered, but no account was saved");
                let _ = tx.send(link::Event::Failed("The link didn't complete.".into()));
                return;
            }
            me.connect(&handle);
            me.changed();
            let p = history::Progress::new(tx, skip);
            if !key.is_empty() {
                me.receive_history(&key, &p).await;
            }
            p.done();
        });
    }

    /// The phone changed networks: a link waiting for its scan shows a code from a new socket.
    pub fn renew_link(&self) {
        if let Some(l) = self.linking.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            l.renew.notify_one();
        }
    }

    /// Skips the history transfer of the link in progress: the link completes at once (an
    /// import already under way goes on in the background).
    pub fn skip_history(&self) {
        if let Some(l) = self.linking.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            l.skip.notify_one();
        }
    }

    /// The link's next event: a QR code to show (a new one replaces the last), the history
    /// transfer's progress, then Done or Failed.
    pub async fn next_link_event(&self) -> link::Event {
        let Some(l) = self.linking.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
            return link::Event::Failed("no Signal link in progress".into());
        };
        let e = {
            let mut rx = l.rx.lock().await;
            tokio::select! {
                r = tokio::time::timeout(Duration::from_secs(600), rx.recv()) => match r {
                    Ok(Some(e)) => e,
                    Ok(None) => link::Event::Failed("the link stopped".into()),
                    Err(_) => link::Event::Failed("The QR code was not scanned in time.".into()),
                },
                _ = l.cancel.notified() => link::Event::Failed("cancelled".into()),
            }
        };
        if !matches!(e, link::Event::Qr(_) | link::Event::Transfer(_)) {
            let mut cur = self.linking.lock().unwrap_or_else(|e| e.into_inner());
            if cur.as_ref().is_some_and(|c| Arc::ptr_eq(c, &l)) {
                *cur = None;
            }
        }
        e
    }

    /// Stops a link in progress: the wait for its events ends, and its provisioning socket
    /// closes once nothing holds the events any more.
    pub fn cancel_link(&self) {
        if let Some(l) = self.linking.lock().unwrap_or_else(|e| e.into_inner()).take() {
            l.cancel.notify_one();
        }
    }

    // ---- Connection ----

    /// Keeps the chat connection up until disconnect/logout (reconnecting with a back-off).
    pub fn connect(&self, rt: &tokio::runtime::Handle) {
        if !self.paired() {
            return;
        }
        let generation = {
            let mut s = self.lock();
            s.generation += 1;
            s.generation
        };
        // Disappearing messages go when their time is up, connected or not.
        self.keep_expiring(rt);
        let me = self.clone();
        rt.spawn(async move {
            // Waits grow after each failure (up to a minute, a minute after a rate limit),
            // never on a fixed beat.
            let mut backoff = crate::client_id::Backoff::new(Duration::from_secs(5), Duration::from_secs(60));
            // Connections refused with 403 in a row (see `signed_out`).
            let mut forbidden = 0u32;
            while me.lock().generation == generation && me.paired() {
                let wait = match me.run_once(generation).await {
                    Ok(()) => {
                        backoff.ok();
                        forbidden = 0;
                        crate::client_id::jitter(Duration::from_secs(5), 0.25)
                    }
                    Err(e) => {
                        log::warn!("signal: {e}");
                        let status = refused_status(&e);
                        forbidden = if status == Some(403) { forbidden + 1 } else { 0 };
                        if signed_out(status, forbidden) {
                            // The device was unlinked from the phone: signed out, no more tries.
                            me.lock().error = UNLINKED.into();
                            me.changed();
                            break;
                        }
                        me.lock().error = e.clone();
                        me.changed();
                        backoff.fail_for(&e)
                    }
                };
                {
                    // A newer connection (reconnect) keeps its own.
                    let mut s = me.lock();
                    if s.generation != generation {
                        break;
                    }
                    s.conn = None;
                }
                me.changed();
                tokio::time::sleep(wait).await;
            }
        });
    }

    async fn run_once(&self, generation: u64) -> Result<(), String> {
        let a = self.store.account().ok_or("not linked")?;
        let auth = net::basic_auth(&a.login(), &a.password);
        let (conn, mut reqs) = net::connect(net::CHAT_PATH, Some(&auth)).await?;
        {
            let mut s = self.lock();
            if s.generation != generation {
                conn.close();
                return Ok(());
            }
            s.conn = Some(conn.clone());
            s.error.clear();
        }
        self.changed();
        log::info!("signal: connected");
        // Keys first (the phone's first messages to this device use them), then, once after
        // linking, what the phone keeps for its devices: contacts, settings, our profile.
        let me = self.clone();
        let c2 = conn.clone();
        tokio::spawn(async move {
            if let Err(e) = me.refill_keys(&c2).await {
                log::warn!("signal pre-keys: {e}");
            }
            if let Some(a) = me.store.account() {
                me.learn_profile_key(&a.aci, &unb64(&a.profile_key));
            }
            // "synced2": asked again once by the version that lists the phone's chats (devices
            // linked before got the contacts without making their chats).
            if me.store.get("synced2").is_none() {
                match me.request_sync().await {
                    Ok(()) => me.store.put("synced2", b"1"),
                    Err(e) => log::warn!("signal sync request: {e}"),
                }
            }
            // The chat list's state (pinned, archived, muted…), as the storage service has it.
            me.queue_storage_sync();
        });
        loop {
            // Closed here (reconnect, disconnect): this loop stops at once instead of when the
            // dead socket's silence runs out.
            let r = tokio::select! {
                r = reqs.recv() => r,
                _ = conn.closed() => None,
            };
            let Some(r) = r else { break };
            if self.lock().generation != generation {
                break;
            }
            match (r.verb.as_str(), r.path.as_str()) {
                ("PUT", "/api/v1/message") => {
                    if self.handle_envelope(&r.body).await {
                        conn.respond(r.id, 200);
                    }
                }
                ("PUT", "/api/v1/queue/empty") => conn.respond(r.id, 200),
                _ => conn.respond(r.id, 200),
            }
        }
        conn.close();
        Ok(())
    }

    async fn refill_keys(&self, conn: &net::Conn) -> Result<(), String> {
        let a = self.store.account().ok_or("not linked")?;
        let aci = crypto::private_key(&unb64(&a.aci_private))?;
        keys::refill(conn, &self.store, Ident::Aci, &aci).await?;
        if !a.pni_private.is_empty() {
            let pni = crypto::private_key(&unb64(&a.pni_private))?;
            keys::refill(conn, &self.store, Ident::Pni, &pni).await?;
        }
        Ok(())
    }

    /// The phone changed networks: the socket opened on the old one may be dead without
    /// knowing it (it finds out after 90 s of silence). Closed, and a new one opened at once.
    pub fn reconnect(&self, rt: &tokio::runtime::Handle) {
        if !self.paired() {
            return;
        }
        if let Some(c) = self.lock().conn.take() {
            c.close();
        }
        self.connect(rt);
    }

    pub fn disconnect(&self) {
        let conn = {
            let mut s = self.lock();
            s.generation += 1;
            s.conn.take()
        };
        if let Some(c) = conn {
            c.close();
        }
        self.changed();
    }

    /// Logs out: Signal unlinks this device first, then its account and keys are forgotten
    /// here. When Signal can't be told (offline…), the account and its keys stay and the error
    /// says so, so the device never stays linked on the phone with no way left to unlink it
    /// from here. A device the phone unlinked already is only forgotten.
    pub async fn logout(&self) -> Result<(), String> {
        self.logout_with(|a| {
            let me = self.clone();
            async move { me.unlink(&a).await }
        })
        .await
    }

    async fn logout_with<F, Fut>(&self, unlink: F) -> Result<(), String>
    where
        F: FnOnce(store::Account) -> Fut,
        Fut: std::future::Future<Output = Result<(), String>>,
    {
        if let Some(a) = self.store.account()
            && let Err(e) = unlink(a).await
        {
            log::warn!("signal logout: {e}");
            return Err("Couldn't log out of Signal. Check the connection and try again.".into());
        }
        // Unlinked: what is kept here must go too, or the logout isn't done. The account stays
        // when the wipe fails, so a retry (the device already unlinked counts as done) wipes it.
        self.forget().map_err(|e| {
            log::warn!("signal logout: {e}");
            "Signal unlinked this device, but its data here couldn't be erased. Try again.".to_string()
        })
    }

    /// Forgets the account and its keys here, without telling Signal.
    pub fn forget_here(&self) {
        if let Err(e) = self.forget() {
            log::warn!("signal forget: {e}");
        }
    }

    fn forget(&self) -> Result<(), String> {
        self.disconnect();
        let r = self.store.wipe();
        self.changed();
        r
    }

    /// `DELETE /v1/devices/<ours>`, on the open connection or one opened for it; two tries.
    async fn unlink(&self, a: &store::Account) -> Result<(), String> {
        let path = format!("/v1/devices/{}", a.device_id);
        let mut last = String::new();
        for wait in [0u64, 2] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            let open = self.lock().conn.clone().filter(net::Conn::is_open);
            let (conn, own) = match open {
                Some(c) => (c, None),
                None => match net::connect(net::CHAT_PATH, Some(&net::basic_auth(&a.login(), &a.password))).await {
                    // The receiver is kept while the request runs (the server's own requests
                    // are left unanswered: this connection only unlinks).
                    Ok((c, reqs)) => (c.clone(), Some((c, reqs))),
                    Err(e) if unlinked_already(&e) => return Ok(()),
                    Err(e) => {
                        last = e;
                        continue;
                    }
                },
            };
            let r = tokio::time::timeout(Duration::from_secs(15), conn.request("DELETE", &path, None, &[])).await;
            if let Some((c, _)) = own {
                c.close();
            }
            match r {
                Ok(Ok(resp)) if unlink_done(resp.status) => return Ok(()),
                Ok(Ok(resp)) => last = format!("HTTP {} {}", resp.status, resp.message),
                Ok(Err(e)) => last = e,
                Err(_) => last = "timed out".into(),
            }
        }
        Err(last)
    }
}

/// An answer to unlinking that means this device is no longer linked: done, or unlinked
/// already (the phone removed it: the server no longer knows our password, or the device).
fn unlink_done(status: u32) -> bool {
    (200..300).contains(&status) || matches!(status, 401 | 403 | 404)
}

/// A connection refused because this device is no longer linked.
fn unlinked_already(err: &str) -> bool {
    matches!(refused_status(err), Some(401 | 403))
}

/// The account's error once the phone unlinked this device.
const UNLINKED: &str = "unlinked";
/// 403s in a row that mean the device is gone (one alone may be passing).
const FORBIDDEN_IN_A_ROW: u32 = 3;

/// The HTTP status a refused connection came with ("… got status code 403"), if it says one.
fn refused_status(err: &str) -> Option<u16> {
    let at = err.find("status code").or_else(|| err.find("HTTP"))?;
    err[at..].split(|c: char| !c.is_ascii_digit()).find(|t| t.len() == 3).and_then(|t| t.parse().ok())
}

/// Whether a refused connection means the device was unlinked: a 401 (Signal no longer knows
/// its password), or 403 again and again (the device was removed). Anything else is retried.
fn signed_out(status: Option<u16>, forbidden_in_a_row: u32) -> bool {
    match status {
        Some(401) => true,
        Some(403) => forbidden_in_a_row >= FORBIDDEN_IN_A_ROW,
        _ => false,
    }
}

impl crate::accounts::Account for Signal {
    fn slot(&self) -> u32 {
        self.slot
    }
    fn login_id(&self) -> Option<String> {
        self.me()
    }
    fn is_paired(&self) -> bool {
        self.paired()
    }
}

#[cfg(test)]
mod logout_tests {
    use super::*;
    use crate::inbox::now_ms;

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    fn linked() -> (Signal, std::path::PathBuf) {
        // Numbered: two tests starting in the same millisecond would share one database.
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("omni-sg-logout-{}-{}-{n}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let inbox = Arc::new(Inbox::open(&dir, Arc::new(Quiet)).unwrap());
        let sg = Signal::new(inbox, &dir, 0);
        sg.store.set_account(&store::Account { aci: "aci-me".into(), device_id: 3, password: "pw".into(), ..Default::default() });
        (sg, dir)
    }

    /// Offline: the account and its keys stay until Signal has unlinked the device.
    #[test]
    fn logout_keeps_the_account_until_signal_unlinked_it() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let (sg, dir) = linked();
        sg.store.put("probe", b"key");
        let r = rt.block_on(sg.logout_with(|_| async { Err::<(), _>("Signal connection: timed out".to_string()) }));
        assert!(r.unwrap_err().contains("Couldn't log out of Signal"));
        assert_eq!(sg.store.account().map(|a| a.device_id), Some(3), "still linked here");
        assert_eq!(sg.store.get("probe").as_deref(), Some(&b"key"[..]));
        // Signal answered: forgotten here.
        let asked = std::sync::atomic::AtomicU32::new(0);
        rt.block_on(sg.logout_with(|a| {
            asked.store(a.device_id, std::sync::atomic::Ordering::Relaxed);
            async { Ok(()) }
        }))
        .unwrap();
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 3);
        assert!(sg.store.account().is_none() && sg.store.get("probe").is_none());
        // Nothing linked: nothing to ask.
        rt.block_on(sg.logout_with(|_| async { Err::<(), _>("not called".to_string()) })).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unlinked_device_counts_as_unlinked() {
        assert!(unlink_done(200) && unlink_done(204) && unlink_done(401) && unlink_done(403) && unlink_done(404));
        assert!(!unlink_done(500) && !unlink_done(429) && !unlink_done(0));
        assert!(unlinked_already("Signal connection: HTTP error: 403 Forbidden"));
        assert!(unlinked_already("Signal connection: expected HTTP 101 Switching Protocols, got status code 401"));
        assert!(!unlinked_already("Signal: connection timed out"));
        assert!(!unlinked_already("Signal connection: io error: os error 4013 at 10.0.4.403"));
    }

    #[test]
    fn only_a_lasting_refusal_signs_out() {
        let e = |code: u16| format!("Signal connection: expected HTTP 101 Switching Protocols, got status code {code}");
        assert_eq!(refused_status(&e(403)), Some(403));
        assert_eq!(refused_status(&e(502)), Some(502));
        assert_eq!(refused_status("Signal: connection timed out"), None);
        assert!(signed_out(refused_status(&e(401)), 0));
        // One 403 is retried; the same refusal again and again is an unlinked device.
        assert!(!signed_out(Some(403), 1) && !signed_out(Some(403), 2));
        assert!(signed_out(Some(403), FORBIDDEN_IN_A_ROW));
        assert!(!signed_out(Some(429), 9) && !signed_out(Some(500), 9) && !signed_out(None, 9));
    }

    #[test]
    fn an_unlinked_device_shows_signed_out() {
        let (sg, dir) = linked();
        sg.lock().error = "Signal: connection timed out".into();
        assert_eq!(sg.bridge_state(), "TRANSIENT_DISCONNECT");
        sg.lock().error = UNLINKED.into();
        assert_eq!(sg.bridge_state(), "BAD_CREDENTIALS");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
