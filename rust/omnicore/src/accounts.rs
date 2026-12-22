//! Several accounts on one network: one instance of the network's module per account, each
//! in its own slot. Slot 0 keeps the keys and files the single account always had ("ig.cookies",
//! "whatsapp.db"), so an existing login carries on as it was; slot n uses "ig#n.cookies",
//! "whatsapp-n.db". The slots in use are kept in the setting "slots.<network>"; the account the
//! user made the default one (used when no account is named) in "default.<network>".

use std::sync::{Arc, RwLock};

use crate::inbox::Inbox;

/// What the engine needs of a network module to keep several of them.
pub(crate) trait Account: Clone + Send + Sync + 'static {
    fn slot(&self) -> u32;
    /// The account's ID on the network (rooms are filed under it), once logged in.
    fn login_id(&self) -> Option<String>;
    fn is_paired(&self) -> bool;
}

/// A setting key of one account: "wa.me" for slot 0, "wa#2.me" for slot 2.
pub(crate) fn slot_key(prefix: &str, slot: u32, name: &str) -> String {
    if slot == 0 { format!("{prefix}.{name}") } else { format!("{prefix}#{slot}.{name}") }
}

/// Forgets an account's own settings when it logs out, so a later login in its slot starts
/// clean. Another slot's keys all go (`prefix#n.…`); the first slot shares `prefix.` with
/// settings of the whole network ("msgr.calls", "ig.older.<room>"…), so only its `names` and
/// its `families` (`prefix.<family>.…`) go.
pub(crate) fn forget_settings(inbox: &Inbox, prefix: &str, slot: u32, names: &[&str], families: &[&str]) {
    const STARTS: &str = "DELETE FROM setting WHERE substr(key, 1, length(?1)) = ?1";
    let db = inbox.db();
    if slot != 0 {
        let _ = db.execute(STARTS, [format!("{prefix}#{slot}.")]);
        return;
    }
    for n in names {
        let _ = db.execute("DELETE FROM setting WHERE key = ?1", [format!("{prefix}.{n}")]);
    }
    for f in families {
        let _ = db.execute(STARTS, [format!("{prefix}.{f}.")]);
    }
}

/// Removes a file and the unreadable copies of it kept aside ("<stem>.bad-<ms>"), if any.
pub(crate) fn remove_file_and_kept(path: &std::path::Path) {
    let _ = std::fs::remove_file(path);
    let (Some(dir), Some(stem)) = (path.parent(), path.file_stem().and_then(|n| n.to_str())) else { return };
    let kept = format!("{stem}.bad-");
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_str().is_some_and(|n| n.starts_with(&kept)) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// A file of one account: "whatsapp.db" for slot 0, "whatsapp-2.db" for slot 2.
pub(crate) fn slot_file(stem: &str, ext: &str, slot: u32) -> String {
    if slot == 0 { format!("{stem}.{ext}") } else { format!("{stem}-{slot}.{ext}") }
}

pub(crate) struct Slots<T: Account> {
    net: &'static str,
    inbox: Arc<Inbox>,
    list: RwLock<Vec<T>>,
    make: Box<dyn Fn(u32) -> T + Send + Sync>,
    /// An account without a session, for chats of accounts no longer here (made once).
    gone: std::sync::OnceLock<T>,
    /// The login ID of the account chosen as the default one ("" for none chosen).
    default: RwLock<String>,
}

impl<T: Account> Slots<T> {
    pub fn open(net: &'static str, inbox: Arc<Inbox>, make: impl Fn(u32) -> T + Send + Sync + 'static) -> Self {
        let mut nums: Vec<u32> = inbox
            .setting(&format!("slots.{net}"))
            .map(|s| s.split(',').filter_map(|n| n.trim().parse().ok()).collect())
            .unwrap_or_default();
        if !nums.contains(&0) {
            nums.insert(0, 0);
        }
        nums.sort_unstable();
        nums.dedup();
        let list = nums.into_iter().map(&make).collect();
        let default = RwLock::new(inbox.setting(&format!("default.{net}")).unwrap_or_default());
        Self { net, inbox, list: RwLock::new(list), make: Box::new(make), gone: std::sync::OnceLock::new(), default }
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Vec<T>> {
        self.list.read().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, list: &[T]) {
        let s: Vec<String> = list.iter().map(|a| a.slot().to_string()).collect();
        self.inbox.set_setting(&format!("slots.{}", self.net), &s.join(","));
    }

    /// Every slot, logged in or not.
    pub fn all(&self) -> Vec<T> {
        self.read().clone()
    }

    /// The accounts logged in.
    pub fn paired(&self) -> Vec<T> {
        self.read().iter().filter(|a| a.is_paired()).cloned().collect()
    }

    /// The account used when none is named: the default one the user chose while it is logged
    /// in, else the first logged in, else slot 0.
    pub fn main(&self) -> T {
        let want = self.default.read().unwrap_or_else(|e| e.into_inner()).clone();
        let l = self.read();
        let visible = |a: &T| !self.inbox.private.account_hidden(self.net, &a.login_id().unwrap_or_default());
        if !want.is_empty()
            && let Some(a) = l.iter().find(|a| a.is_paired() && visible(a) && a.login_id().as_deref() == Some(want.as_str())) {
                return a.clone();
            }
        if let Some(a) = l.iter().find(|a| a.is_paired() && visible(a)) {
            return a.clone();
        }
        if !l[0].is_paired() {
            return l[0].clone();
        }
        drop(l);
        self.gone()
    }

    /// The first account logged in, else slot 0: the one chats of older versions (filed under
    /// no account) belong to, whichever is the default.
    fn first(&self) -> T {
        let l = self.read();
        l.iter().find(|a| a.is_paired()).unwrap_or(&l[0]).clone()
    }

    /// The login ID of the account used when none is named (None: no account logged in).
    pub fn default_login(&self) -> Option<String> {
        let a = self.main();
        if a.is_paired() { a.login_id() } else { None }
    }

    /// Makes an account the default one ("" goes back to the first logged in). Kept while the
    /// account is logged out: the first one stands in meanwhile.
    pub fn set_default(&self, login: &str) {
        *self.default.write().unwrap_or_else(|e| e.into_inner()) = login.to_string();
        self.inbox.set_setting(&format!("default.{}", self.net), login);
    }

    /// The account with this ID on the network ("": the main one). An ID no longer here gets
    /// an account without a session, so the call fails instead of acting on another account.
    pub fn of(&self, login: &str) -> T {
        self.known(login).unwrap_or_else(|| self.gone())
    }

    /// The account with this ID ("": the main one), None for an account no longer here.
    pub fn known(&self, login: &str) -> Option<T> {
        if login.is_empty() {
            return Some(self.main());
        }
        self.read().iter().find(|a| a.login_id().as_deref() == Some(login)).cloned()
    }

    fn gone(&self) -> T {
        self.gone.get_or_init(|| (self.make)(u32::MAX)).clone()
    }

    /// The account a chat is filed under. A chat of an account no longer here (logged out
    /// from the phone, or from another device) gets an account without a session, so what
    /// is sent there fails instead of leaving from another account.
    pub fn of_room(&self, login: &str) -> T {
        if login.is_empty() {
            return self.first();
        }
        if let Some(a) = self.read().iter().find(|a| a.login_id().as_deref() == Some(login)) {
            return a.clone();
        }
        self.gone()
    }

    pub fn slot(&self, n: u32) -> Option<T> {
        self.read().iter().find(|a| a.slot() == n).cloned()
    }

    /// A slot for a new login: one left without an account, or a new one.
    pub fn free(&self) -> T {
        if let Some(a) = self.read().iter().find(|a| !a.is_paired()) {
            return a.clone();
        }
        let mut l = self.list.write().unwrap_or_else(|e| e.into_inner());
        let n = l.iter().map(|a| a.slot()).max().unwrap_or(0) + 1;
        let a = (self.make)(n);
        l.push(a.clone());
        self.save(&l);
        a
    }

    /// Makes a slot's account again from its settings, just written from another device: what it
    /// keeps from its making (its browser's connection, its saved session) is then the copy's.
    pub fn remake(&self, n: u32) -> Option<T> {
        let mut l = self.list.write().unwrap_or_else(|e| e.into_inner());
        let a = l.iter_mut().find(|a| a.slot() == n)?;
        *a = (self.make)(n);
        Some(a.clone())
    }

    /// Forgets a slot left without an account (slot 0 always stays).
    pub fn drop_unpaired(&self, n: u32) {
        if n == 0 {
            return;
        }
        let mut l = self.list.write().unwrap_or_else(|e| e.into_inner());
        if l.iter().any(|a| a.slot() == n && !a.is_paired()) {
            l.retain(|a| a.slot() != n);
            self.save(&l);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_files() {
        assert_eq!(slot_key("wa", 0, "me"), "wa.me");
        assert_eq!(slot_key("wa", 2, "me"), "wa#2.me");
        assert_eq!(slot_file("whatsapp", "db", 0), "whatsapp.db");
        assert_eq!(slot_file("whatsapp", "db", 3), "whatsapp-3.db");
    }

    struct Quiet;
    impl crate::inbox::ChangeListener for Quiet {
        fn on_change(&self, _: String) {}
    }

    /// A logout takes its own account's settings only: another slot's, or the network's own.
    #[test]
    fn a_logout_forgets_only_its_own_settings() {
        let inbox = Inbox::in_memory(Arc::new(Quiet)).unwrap();
        for k in ["msgr.cookies", "msgr.peer.1", "msgr.calls", "msgr.older.!r:x", "msgr#2.cookies", "msgr#2.peer.1", "msgr#12.cookies", "msgrx.cookies"] {
            inbox.set_setting(k, "v");
        }
        forget_settings(&inbox, "msgr", 2, &[], &[]);
        assert!(inbox.setting("msgr#2.cookies").is_none() && inbox.setting("msgr#2.peer.1").is_none());
        assert!(inbox.setting("msgr#12.cookies").is_some(), "slot 12 is not slot 2");
        forget_settings(&inbox, "msgr", 0, &["cookies"], &["peer"]);
        assert!(inbox.setting("msgr.cookies").is_none() && inbox.setting("msgr.peer.1").is_none());
        for k in ["msgr.calls", "msgr.older.!r:x", "msgr#12.cookies", "msgrx.cookies"] {
            assert!(inbox.setting(k).is_some(), "{k}");
        }
    }

    #[derive(Clone)]
    struct Fake(u32, bool);
    impl Account for Fake {
        fn slot(&self) -> u32 {
            self.0
        }
        fn login_id(&self) -> Option<String> {
            (self.1 && self.0 != u32::MAX).then(|| format!("acct{}", self.0))
        }
        fn is_paired(&self) -> bool {
            self.1 && self.0 != u32::MAX
        }
    }

    /// Two accounts, the second the default one: an account call naming none ("") reads and
    /// acts as the same one, the default; only a chat of an older version (filed under none)
    /// goes to the first.
    #[test]
    fn no_account_named_is_the_default_one_for_reads_and_actions() {
        let inbox = Arc::new(Inbox::in_memory(Arc::new(Quiet)).unwrap());
        inbox.set_setting("slots.fake", "0,1");
        let slots = Slots::open("fake", inbox, |n| Fake(n, true));
        slots.set_default("acct1");
        assert_eq!(slots.of("").login_id().as_deref(), Some("acct1"));
        assert_eq!(slots.known("").and_then(|a| a.login_id()).as_deref(), Some("acct1"));
        assert_eq!(slots.of_room("").login_id().as_deref(), Some("acct0"));
        // An account named but no longer here is never another one.
        assert!(!slots.of("acct9").is_paired());
    }

    /// Instagram's account calls (likes, comments, follows, stories, notes, requests) resolve
    /// their account as the reads beside them do: `of`, never `of_room` (which takes "" for
    /// the first account, not the default one).
    #[test]
    fn instagram_account_calls_resolve_like_their_reads() {
        for (name, src) in [
            ("engine_ig.rs", include_str!("engine_ig.rs")),
            ("engine_ig_social.rs", include_str!("engine_ig_social.rs")),
            ("engine_ig_follow.rs", include_str!("engine_ig_follow.rs")),
            ("engine_ig_unfollow.rs", include_str!("engine_ig_unfollow.rs")),
        ] {
            assert!(!src.contains(concat!("ig.of_", "room(")), "{name} resolves an account call as a chat's");
        }
    }

    #[test]
    fn a_file_goes_with_the_copies_kept_aside() {
        let dir = std::env::temp_dir().join(format!("omni-accounts-{}-{}", std::process::id(), crate::inbox::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["snapchat-fidelius.json", "snapchat-fidelius.bad-1", "snapchat-fidelius-2.json", "snapchat-fidelius-2.bad-1"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        remove_file_and_kept(&dir.join("snapchat-fidelius-2.json"));
        let left: std::collections::BTreeSet<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, ["snapchat-fidelius.bad-1", "snapchat-fidelius.json"].map(String::from).into());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ---- Which account acts for a chat ----

/// The TikTok account the social side reads with (feed, comments, profiles): the last one
/// logged in through the app's login page, whose session the app's web view keeps (its hidden
/// TikTok page writes likes, comments and follows with it). Several TikTok accounts share
/// that one web view, so the social side is one account's at a time.
pub(crate) const TT_SOCIAL: &str = "tiktok.social_slot";

use crate::engine::Engine;

impl Engine {
    /// The account a chat is filed under ("" for chats of older versions: the first account).
    pub(crate) fn login_of(&self, room: &str) -> String {
        self.inbox.portal(room).map(|(_, login, _)| login).unwrap_or_default()
    }

    pub(crate) fn wa_of(&self, room: &str) -> crate::wa::Wa {
        self.wa.of_room(&self.login_of(room))
    }

    pub(crate) fn ig_of(&self, room: &str) -> crate::ig::Ig {
        self.ig.of_room(&self.login_of(room))
    }

    pub(crate) fn tg_of(&self, room: &str) -> crate::tg::Tg {
        self.tg.of_room(&self.login_of(room))
    }

    pub(crate) fn dc_of(&self, room: &str) -> crate::dc::Dc {
        self.dc.of_room(&self.login_of(room))
    }

    pub(crate) fn msgr_of(&self, room: &str) -> crate::messenger::Msgr {
        self.msgr.of_room(&self.login_of(room))
    }

    /// The Messenger account a call rang on (calls are kept by the account that got them).
    pub(crate) fn msgr_of_call(&self, id: &str) -> crate::messenger::Msgr {
        self.msgr.paired().into_iter().find(|a| a.has_call(id)).unwrap_or_else(|| self.msgr.main())
    }

    pub(crate) fn tt_of(&self, room: &str) -> crate::tt::Tt {
        self.tt.of_room(&self.login_of(room))
    }

    /// The TikTok account of the feed and the other social reads (see TT_SOCIAL), else the
    /// first one logged in.
    pub(crate) fn tt_social(&self) -> crate::tt::Tt {
        self.inbox
            .setting(TT_SOCIAL)
            .and_then(|n| n.parse().ok())
            .and_then(|n| self.tt.slot(n))
            .filter(|a| a.paired() && !self.hidden_account("tiktok", &a.login_id().unwrap_or_default()))
            .unwrap_or_else(|| self.tt.main())
    }

    pub(crate) fn sg_of(&self, room: &str) -> crate::signal::Signal {
        self.sg.of_room(&self.login_of(room))
    }

    pub(crate) fn snap_of(&self, room: &str) -> std::sync::Arc<crate::snap::Snap> {
        self.snap.of_room(&self.login_of(room))
    }

    /// The WhatsApp account a call is on.
    pub(crate) fn wa_of_call(&self, id: &str) -> crate::wa::Wa {
        crate::wa::call_account(id).and_then(|n| self.wa.slot(n)).unwrap_or_else(|| self.wa.main())
    }

    /// The Telegram account a call is on.
    pub(crate) fn ig_of_call(&self, id: &str) -> crate::ig::Ig {
        crate::ig::call::call_account(id).and_then(|n| self.ig.slot(n)).unwrap_or_else(|| self.ig.main())
    }

    pub(crate) fn dc_of_call(&self, id: &str) -> crate::dc::Dc {
        crate::dc::call::call_account(id).and_then(|n| self.dc.slot(n)).unwrap_or_else(|| self.dc.main())
    }

    pub(crate) fn tg_of_call(&self, id: &str) -> crate::tg::Tg {
        crate::tg::call_account(id).and_then(|n| self.tg.slot(n)).unwrap_or_else(|| self.tg.main())
    }

    /// How many accounts per network the plan allows (0: no limit).
    pub(crate) fn account_limit(&self) -> usize {
        let st = crate::premium::state(&self.dir);
        if st.dev || matches!(st.tier.as_str(), "premium" | "privacy") {
            0
        } else if st.tier == "plus" {
            3
        } else {
            1
        }
    }
}
